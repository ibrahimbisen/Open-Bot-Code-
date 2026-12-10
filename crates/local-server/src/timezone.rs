//! `applyServerTimezone` of `src/main/server-timezone-preference-store.ts`: a server (and so the local server child)
//! runs in the time zone its owner chose in Server Settings (`codebot-server-timezone-v1.json` of its data folder), set
//! as `TZ` before anything reads the time. `CODEBOT_SYSTEM_TZ` keeps the `TZ` the process had before (`=<value>`, or
//! `unset`), so a restarted process puts it back first and compares the choice with the real system zone.
use serde_json::Value;
use std::path::Path;

/// `SERVER_TIMEZONE_PREFERENCE_FILE`.
pub const SERVER_TIMEZONE_FILE: &str = "codebot-server-timezone-v1.json";
/// `SYSTEM_TZ`.
pub const SYSTEM_TZ: &str = "CODEBOT_SYSTEM_TZ";

/// The environment that `applyServerTimezone` reads and changes.
pub trait Environment {
    fn get(&self, name: &str) -> Option<String>;
    fn set(&mut self, name: &str, value: &str);
    fn remove(&mut self, name: &str);
}

/// `decodeServerTimezone(JSON.parse(text))`: `{ version: 1, timezone }` with a zone that `validTimezone` accepts.
pub fn decode_server_timezone(bytes: &[u8], valid: impl Fn(&str) -> bool) -> Option<String> {
    let parsed = codebot_line_json::parse_value(bytes).ok()?;
    let record = parsed.as_object()?;
    if record.get("version").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let timezone = record.get("timezone")?.as_str()?;
    valid(timezone).then(|| timezone.to_owned())
}

/// `applyServerTimezone(path, environment)`: gives the system time zone. `file` is the preference file's bytes (`None`
/// when it cannot be read), `local_timezone` is `localTimezone()` (it reads `TZ` of the environment at that moment).
pub fn apply(
    environment: &mut impl Environment,
    file: Option<Vec<u8>>,
    valid: impl Fn(&str) -> bool,
    local_timezone: impl Fn(&dyn Environment) -> String,
) -> String {
    if let Some(before) = environment.get(SYSTEM_TZ) {
        match before.strip_prefix('=') {
            Some(value) => environment.set("TZ", value),
            None => environment.remove("TZ"),
        }
        environment.remove(SYSTEM_TZ);
    }
    let system_timezone = local_timezone(environment);
    let chosen = file.and_then(|bytes| decode_server_timezone(&bytes, &valid));
    let Some(chosen) = chosen.filter(|zone| *zone != system_timezone) else { return system_timezone };
    let saved = environment.get("TZ").map_or_else(|| "unset".to_owned(), |value| format!("={value}"));
    environment.set(SYSTEM_TZ, &saved);
    environment.set("TZ", &chosen);
    system_timezone
}

/// The process environment. Changing it is only sound while the process has one thread.
struct Process;

#[allow(unsafe_code)]
impl Environment for Process {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
    }
    fn set(&mut self, name: &str, value: &str) {
        // SAFETY: only `take_child` calls this, first in `main`, while the process has one thread.
        unsafe { std::env::set_var(name, value) };
    }
    fn remove(&mut self, name: &str) {
        // SAFETY: as above.
        unsafe { std::env::remove_var(name) };
    }
}

/// [`apply`] on the process environment with the preference file of `user_data`. Call it while the process has one
/// thread. Gives the system time zone.
pub fn apply_to_process(user_data: &Path) -> String {
    let file = std::fs::read(user_data.join(SERVER_TIMEZONE_FILE)).ok();
    apply(&mut Process, file, codebot_host_admin::settings::valid_timezone, |_| {
        codebot_host_admin::settings::local_timezone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Map(BTreeMap<String, String>);

    impl Environment for Map {
        fn get(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
        fn set(&mut self, name: &str, value: &str) {
            self.0.insert(name.to_owned(), value.to_owned());
        }
        fn remove(&mut self, name: &str) {
            self.0.remove(name);
        }
    }

    fn valid(zone: &str) -> bool {
        matches!(zone, "Europe/Berlin" | "Asia/Tokyo" | "UTC")
    }

    /// `localTimezone()` reads `TZ` (the system is Asia/Tokyo here).
    fn local(environment: &dyn Environment) -> String {
        environment.get("TZ").unwrap_or_else(|| "Asia/Tokyo".to_owned())
    }

    fn file(zone: &str) -> Option<Vec<u8>> {
        Some(format!(r#"{{"version":1,"timezone":"{zone}"}}"#).into_bytes())
    }

    #[test]
    fn the_chosen_zone_becomes_tz_and_the_old_one_is_kept() {
        let mut environment = Map::default();
        assert_eq!(apply(&mut environment, file("Europe/Berlin"), valid, local), "Asia/Tokyo");
        assert_eq!(environment.get("TZ").as_deref(), Some("Europe/Berlin"));
        assert_eq!(environment.get(SYSTEM_TZ).as_deref(), Some("unset"));
        // A restart with the same environment: the system zone comes back first.
        assert_eq!(apply(&mut environment, file("Europe/Berlin"), valid, local), "Asia/Tokyo");
        assert_eq!(environment.get("TZ").as_deref(), Some("Europe/Berlin"));

        let mut environment = Map::default();
        environment.set("TZ", "UTC");
        assert_eq!(apply(&mut environment, file("Europe/Berlin"), valid, local), "UTC");
        assert_eq!(environment.get(SYSTEM_TZ).as_deref(), Some("=UTC"));
        assert_eq!(apply(&mut environment, None, valid, local), "UTC");
        assert_eq!((environment.get("TZ").as_deref(), environment.get(SYSTEM_TZ)), (Some("UTC"), None));
    }

    #[test]
    fn no_change_without_a_valid_other_choice() {
        for content in [
            None,
            file("Asia/Tokyo"),
            file("Mars/Base"),
            Some(br#"{"version":2,"timezone":"Europe/Berlin"}"#.to_vec()),
            Some(br#"{"version":1,"timezone":null}"#.to_vec()),
            Some(b"\xef\xbb\xbf{\"version\":1,\"timezone\":\"Europe/Berlin\"}".to_vec()),
            Some(br#"["Europe/Berlin"]"#.to_vec()),
            Some(b"not json".to_vec()),
        ] {
            let mut environment = Map::default();
            assert_eq!(apply(&mut environment, content, valid, local), "Asia/Tokyo");
            assert!(environment.0.is_empty());
        }
        assert_eq!(decode_server_timezone(br#"{"version":1.0,"timezone":"UTC"}"#, valid).as_deref(), Some("UTC"));
    }
}
