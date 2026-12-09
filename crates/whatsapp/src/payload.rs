//! The login and registration payloads (`Utils/validate-connection.ts` of Baileys).
use crate::binary::jid::jid_decode;
use crate::creds::Creds;
use crate::proto::{self, client_payload, device_props};

/// `WAVersion`.
pub type WaVersion = [u32; 3];

/// `DEFAULT_CONNECTION_CONFIG.version` of the vendored Baileys.
pub const DEFAULT_VERSION: WaVersion = [2, 3000, 1043857760];

/// `WABrowserDescription`: `[os, browser, os version]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    pub os: String,
    pub name: String,
    pub version: String,
}

impl Browser {
    /// `Browsers.macOS(name)`.
    pub fn mac_os(name: &str) -> Self {
        Browser {
            os: "Mac OS".into(),
            name: name.into(),
            version: "14.4.1".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadConfig {
    pub version: WaVersion,
    pub browser: Browser,
    pub sync_full_history: bool,
    pub country_code: String,
    pub push_name: Option<String>,
}

fn is_android(browser: &Browser) -> bool {
    browser.name.to_lowercase().contains("android")
}

fn user_agent(config: &PayloadConfig) -> client_payload::UserAgent {
    use client_payload::user_agent::{AppVersion, Platform, ReleaseChannel};
    client_payload::UserAgent {
        app_version: Some(AppVersion {
            primary: Some(config.version[0]),
            secondary: Some(config.version[1]),
            tertiary: Some(config.version[2]),
            ..Default::default()
        }),
        platform: Some(if is_android(&config.browser) {
            Platform::Android as i32
        } else {
            Platform::Web as i32
        }),
        release_channel: Some(ReleaseChannel::Release as i32),
        os_version: Some("0.1".into()),
        device: Some("Desktop".into()),
        os_build_number: Some("0.1".into()),
        locale_language_iso6391: Some("en".into()),
        mnc: Some("000".into()),
        mcc: Some("000".into()),
        locale_country_iso31661_alpha2: Some(config.country_code.clone()),
        ..Default::default()
    }
}

fn web_info(config: &PayloadConfig) -> client_payload::WebInfo {
    use client_payload::web_info::WebSubPlatform;
    let mut sub = WebSubPlatform::WebBrowser;
    if config.sync_full_history && config.browser.name == "Desktop" {
        match config.browser.os.as_str() {
            "Mac OS" => sub = WebSubPlatform::Darwin,
            "Windows" => sub = WebSubPlatform::Win32,
            _ => {}
        }
    }
    client_payload::WebInfo {
        web_sub_platform: Some(sub as i32),
        ..Default::default()
    }
}

fn base_payload(config: &PayloadConfig) -> proto::ClientPayload {
    proto::ClientPayload {
        connect_type: Some(client_payload::ConnectType::WifiUnknown as i32),
        connect_reason: Some(client_payload::ConnectReason::UserActivated as i32),
        user_agent: Some(user_agent(config)),
        web_info: (!is_android(&config.browser)).then(|| web_info(config)),
        push_name: config.push_name.clone(),
        ..Default::default()
    }
}

/// `generateLoginNode`.
pub fn login_payload(user_jid: &str, config: &PayloadConfig) -> proto::ClientPayload {
    let decoded = jid_decode(user_jid);
    let username = decoded
        .as_ref()
        .and_then(|d| d.user.parse::<u64>().ok());
    let device = decoded.and_then(|d| d.device.flatten());
    proto::ClientPayload {
        passive: Some(true),
        pull: Some(true),
        username,
        device,
        lid_db_migrated: Some(false),
        ..base_payload(config)
    }
}

/// `getPlatformType`.
fn platform_type(name: &str) -> device_props::PlatformType {
    let upper = name.to_uppercase();
    if upper == "ANDROID" {
        return device_props::PlatformType::AndroidPhone;
    }
    device_props::PlatformType::from_str_name(&upper)
        .filter(|p| *p != device_props::PlatformType::Unknown)
        .unwrap_or(device_props::PlatformType::Chrome)
}

/// `encodeBigEndian`.
pub fn encode_big_endian(value: u32, length: usize) -> Vec<u8> {
    let mut out = vec![0u8; length];
    let mut rest = value as u64;
    for i in (0..length).rev() {
        out[i] = (rest & 0xff) as u8;
        rest >>= 8;
    }
    out
}

/// `generateRegistrationNode`.
pub fn registration_payload(creds: &Creds, config: &PayloadConfig) -> proto::ClientPayload {
    use prost::Message;
    let version = config.version.map(|p| p.to_string()).join(".");
    let companion = proto::DeviceProps {
        os: Some(config.browser.os.clone()),
        platform_type: Some(platform_type(&config.browser.name) as i32),
        require_full_sync: Some(config.sync_full_history),
        history_sync_config: Some(device_props::HistorySyncConfig {
            storage_quota_mb: Some(10240),
            inline_initial_payload_in_e2_ee_msg: Some(true),
            support_call_log_history: Some(false),
            support_bot_user_agent_chat_history: Some(true),
            support_cag_reactions_and_polls: Some(true),
            support_biz_hosted_msg: Some(true),
            support_recent_sync_chunk_message_count_tuning: Some(true),
            support_hosted_group_msg: Some(true),
            support_fbid_bot_chat_history: Some(true),
            support_message_association: Some(true),
            support_group_history: Some(false),
            ..Default::default()
        }),
        version: Some(device_props::AppVersion {
            primary: Some(10),
            secondary: Some(15),
            tertiary: Some(7),
            ..Default::default()
        }),
    };
    proto::ClientPayload {
        passive: Some(false),
        pull: Some(false),
        device_pairing_data: Some(client_payload::DevicePairingRegistrationData {
            build_hash: Some(md5(version.as_bytes()).to_vec()),
            device_props: Some(companion.encode_to_vec()),
            e_regid: Some(encode_big_endian(creds.registration_id, 4)),
            e_keytype: Some(vec![5]),
            e_ident: Some(creds.signed_identity_key.public.to_vec()),
            e_skey_id: Some(encode_big_endian(creds.signed_pre_key.key_id, 3)),
            e_skey_val: Some(creds.signed_pre_key.key_pair.public.to_vec()),
            e_skey_sig: Some(creds.signed_pre_key.signature.clone()),
        }),
        ..base_payload(config)
    }
}

fn md5(data: &[u8]) -> [u8; 16] {
    use md5::Digest;
    md5::Md5::digest(data).into()
}
