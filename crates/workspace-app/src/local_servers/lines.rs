//! The pure parts of `src/main/local-servers/local-servers.ts`: the READY and WORKING lines of a child, the account
//! reads a child may ask for (`allowedMarketplaceRead`), the child's environment (`childEnvironment`) and
//! `sandboxArguments`.
use codebot_local_server::protocol::{MarketplaceRequest, READY_PREFIX, Ready, WORKING_PREFIX};
use serde_json::{Map, Value, json};

/// `isLocalDevelopmentApi(value)` (`remote-server-urls.ts`): `http:` on `localhost` or `127.0.0.1`.
pub fn is_local_development_api(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else { return false };
    url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
}

fn string_field(object: &Map<String, Value>, name: &str) -> Option<String> {
    object.get(name)?.as_str().map(str::to_owned)
}

/// `parseReadyLine(line)`: the READY line of a child, when its API is on this computer.
pub fn parse_ready_line(line: &str) -> Option<Ready> {
    let rest = line.strip_prefix(READY_PREFIX)?;
    let value: Value = serde_json::from_str(rest).ok()?;
    let object = value.as_object()?;
    let ready = Ready {
        server_id: string_field(object, "serverId")?,
        server_name: string_field(object, "serverName")?,
        api_url: string_field(object, "apiUrl")?,
        fingerprint: string_field(object, "fingerprint")?,
        public_key: string_field(object, "publicKey")?,
        owner_member_id: string_field(object, "ownerMemberId")?,
    };
    is_local_development_api(&ready.api_url).then_some(ready)
}

/// `parseWorkingLine(line)`: the agents at work in a child (`AgentSummary`s, without their avatar URL). `None` for a
/// line that is no WORKING line or whose JSON is no array.
pub fn parse_working_line(line: &str) -> Option<Vec<Value>> {
    let rest = line.strip_prefix(WORKING_PREFIX)?;
    let value: Value = serde_json::from_str(rest).ok()?;
    let agents = value.as_array()?;
    Some(
        agents
            .iter()
            .filter(|agent| codebot_team::ipc::is_agent_summary(Some(agent)))
            .map(|agent| {
                let mut agent = agent.clone();
                if let Some(object) = agent.as_object_mut() {
                    object.insert("avatarUrl".to_owned(), Value::Null);
                }
                agent
            })
            .collect(),
    )
}

/// One allowed account read: the path (with its query) and the request (`RequestInit`: `method`, `headers`, `body`).
#[derive(Debug, Clone, PartialEq)]
pub struct AllowedRead {
    pub path: String,
    pub init: Value,
}

/// A path test on the segments of a path.
type PathTest = fn(&[&str]) -> bool;

/// `MARKETPLACE_READS`: method, download, and the path test.
const MARKETPLACE_READS: [(&str, bool, PathTest); 10] = [
    ("GET", false, |s| matches!(s, ["v1", "marketplace", "agents", _, "listing"])),
    ("GET", true, |s| matches!(s, ["v1", "marketplace", "agents", _, "avatar"])),
    ("GET", false, |s| matches!(s, ["v1", "skills", id] if *id != "mine")),
    ("GET", true, |s| matches!(s, ["v1", "skills", _, "content"])),
    ("GET", false, |s| matches!(s, ["v1", "skills", _, "versions", _])),
    ("GET", true, |s| matches!(s, ["v1", "skills", _, "versions", _, "content"])),
    ("GET", false, |s| matches!(s, ["v1", "agent-templates", id] if *id != "mine")),
    ("GET", true, |s| matches!(s, ["v1", "agent-templates", _, "avatar"])),
    ("POST", false, |s| matches!(s, ["v1", "marketplace", "agents", _, "install"])),
    ("POST", false, |s| matches!(s, ["v1", "skills", _, "install"])),
];

/// `CONNECT_STARTS`.
const CONNECT_STARTS: [&str; 2] = ["/v2/slack/authorize", "/v2/discord/authorize"];

/// The segments of a path for the `[^/]+` tests: `None` when a segment is empty (`[^/]+` needs one character).
fn segments(pathname: &str) -> Option<Vec<&str>> {
    let rest = pathname.strip_prefix('/')?;
    let parts: Vec<&str> = rest.split('/').collect();
    parts.iter().all(|part| !part.is_empty()).then_some(parts)
}

/// `Schema.decodeUnknownSync(Schema.fromJsonString(Schema.Struct(fields)))` for string fields: the body is JSON text of
/// an object whose fields are strings (other keys are dropped).
fn decode_string_fields<'a>(body: Option<&str>, fields: &[&'a str]) -> Option<Vec<(&'a str, String)>> {
    let value: Value = serde_json::from_str(body?).ok()?;
    let object = value.as_object()?;
    fields.iter().map(|field| Some((*field, object.get(*field)?.as_str()?.to_owned()))).collect()
}

fn post_json(path: String, body: Value) -> AllowedRead {
    let text = codebot_team::js::stringify(&body);
    AllowedRead {
        path,
        init: json!({ "method": "POST", "headers": { "Content-Type": "application/json" }, "body": text }),
    }
}

/// `allowedConnectStart`.
fn allowed_connect_start(request: &MarketplaceRequest, path: &str, host_id: Option<&str>) -> Option<AllowedRead> {
    let host_id = host_id?;
    if request.method != "POST" || request.download {
        return None;
    }
    let fields = decode_string_fields(request.body.as_deref(), &["hostId", "hostNonce", "hostPublicKey"])?;
    if fields[0].1.to_lowercase() != host_id.to_lowercase() {
        return None;
    }
    let mut body = Map::new();
    for (name, value) in fields {
        body.insert(name.to_owned(), Value::String(value));
    }
    Some(post_json(path.to_owned(), Value::Object(body)))
}

/// `allowedMarketplaceRead(request, apiOrigin, hostId)`: the account read a child may ask for, or `None`.
pub fn allowed_marketplace_read(
    request: &MarketplaceRequest,
    api_origin: &str,
    host_id: Option<&str>,
) -> Option<AllowedRead> {
    let base = url::Url::parse(api_origin).ok()?;
    let url = base.join(&request.path).ok()?;
    let pathname = url.path();
    if url.origin().ascii_serialization() != api_origin || pathname.contains('%') {
        return None;
    }
    let search = url.query().filter(|query| !query.is_empty()).map(|query| format!("?{query}")).unwrap_or_default();
    if CONNECT_STARTS.contains(&pathname) {
        return if search.is_empty() { allowed_connect_start(request, pathname, host_id) } else { None };
    }
    let parts = segments(pathname)?;
    let allowed = MARKETPLACE_READS
        .iter()
        .any(|(method, download, test)| *method == request.method && *download == request.download && test(&parts));
    if !allowed {
        return None;
    }
    let path = format!("{pathname}{search}");
    if request.method == "GET" {
        return request.body.is_none().then(|| AllowedRead { path, init: json!({ "method": "GET" }) });
    }
    let fields = decode_string_fields(request.body.as_deref(), &["receiptId"])?;
    Some(post_json(path, json!({ "receiptId": fields[0].1 })))
}

/// `sandboxArguments(argv)`: `["--no-sandbox"]` when the app's own switches (before `--`) have it.
pub fn sandbox_arguments(argv: &[String]) -> Vec<String> {
    let end = argv.iter().position(|arg| arg == "--").unwrap_or(argv.len());
    if argv[..end].iter().any(|arg| arg == "--no-sandbox") { vec!["--no-sandbox".to_owned()] } else { Vec::new() }
}

/// `PROVIDER_HOME_VARIABLES`: the folder under `provider-homes` and its variable.
pub const PROVIDER_HOME_VARIABLES: [(&str, &str); 3] =
    [("claude", "CLAUDE_CONFIG_DIR"), ("codex", "CODEX_HOME"), ("grok", "GROK_HOME")];

/// What `childEnvironment` puts in a child's environment besides the parent's.
pub struct ChildSettings<'a> {
    pub name: &'a str,
    pub agent_root: &'a str,
    pub runtime_root: &'a str,
    pub secret: &'a str,
    pub provider_homes: &'a [(String, String)],
}

/// `childEnvironment(entry, agentRoot, runtimeRoot, secret, providerHomes)`: the parent's variables without
/// `ELECTRON_RUN_AS_NODE` and `CODEBOT_DEV_*`, then the provider homes and the five child variables (a later value of
/// the same name replaces an earlier one, in its first place, as in a JS object).
pub fn child_environment(
    parent: impl IntoIterator<Item = (String, String)>,
    settings: &ChildSettings,
) -> Vec<(String, String)> {
    use codebot_local_server::protocol::env;
    let mut environment: Vec<(String, String)> = Vec::new();
    let mut set = |name: &str, value: &str| match environment.iter_mut().find(|(known, _)| known == name) {
        Some(entry) => entry.1 = value.to_owned(),
        None => environment.push((name.to_owned(), value.to_owned())),
    };
    for (name, value) in parent {
        if name == "ELECTRON_RUN_AS_NODE" || name.starts_with("CODEBOT_DEV_") {
            continue;
        }
        set(&name, &value);
    }
    for (name, value) in settings.provider_homes {
        set(name, value);
    }
    set(env::CHILD, "1");
    set(env::AGENT_ROOT, settings.agent_root);
    set(env::RUNTIME_ROOT, settings.runtime_root);
    set(env::NAME, settings.name);
    set(env::SECRET, settings.secret);
    environment
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str, path: &str, download: bool, body: Option<&str>) -> MarketplaceRequest {
        MarketplaceRequest {
            id: "r1".to_owned(),
            method: method.to_owned(),
            path: path.to_owned(),
            download,
            body: body.map(str::to_owned),
        }
    }

    #[test]
    fn mine_is_no_skill_or_template_id() {
        let origin = "https://api.example.test";
        assert!(allowed_marketplace_read(&request("GET", "/v1/skills/abc", false, None), origin, None).is_some());
        assert!(allowed_marketplace_read(&request("GET", "/v1/skills/mine", false, None), origin, None).is_none());
        assert!(allowed_marketplace_read(&request("GET", "/v1/skills/mine2", false, None), origin, None).is_some());
        assert!(
            allowed_marketplace_read(&request("GET", "/v1/agent-templates/mine", false, None), origin, None).is_none()
        );
        assert!(allowed_marketplace_read(&request("GET", "/v1/skills//content", true, None), origin, None).is_none());
    }

    #[test]
    fn the_sandbox_switch_counts_before_the_end_of_switches_only() {
        let argv = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect::<Vec<_>>();
        assert_eq!(sandbox_arguments(&argv(&["app", "--no-sandbox"])), ["--no-sandbox"]);
        assert!(sandbox_arguments(&argv(&["app", "--", "--no-sandbox"])).is_empty());
    }
}
