//! `createRedaction` of `instance-transfer-service.ts`: the export leaves secrets out of the MCP servers, custom
//! providers and custom agents (secret-looking arguments, the user, password, query and fragment of a link, the path
//! of an MCP server link), and lists the names of the settings it changed (`cleared`).
use std::sync::OnceLock;

use regex::Regex;
use url::Url;

fn secret_name() -> &'static Regex {
    static SECRET: OnceLock<Regex> = OnceLock::new();
    SECRET.get_or_init(|| {
        Regex::new(r"(?i)token|secret|password|passwd|api[-_]?key|apikey|auth|credential|private[-_]?key|access[-_]?key")
            .expect("secret name pattern")
    })
}

/// The redaction of one export: the names it cleared, in the order they were first cleared.
#[derive(Default)]
pub struct Redaction {
    names: Vec<String>,
}

impl Redaction {
    pub fn new() -> Self {
        Self::default()
    }

    fn add(&mut self, owner: &str) {
        if !self.names.iter().any(|name| name == owner) {
            self.names.push(owner.to_owned());
        }
    }

    /// `url(owner, value)`: a link without its user, password, query and fragment.
    pub fn url(&mut self, owner: &str, value: &str) -> String {
        if value.is_empty() {
            return value.to_owned();
        }
        let Ok(mut parsed) = Url::parse(value) else { return value.to_owned() };
        if parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none_or(str::is_empty)
            && parsed.fragment().is_none_or(str::is_empty)
        {
            return value.to_owned();
        }
        self.add(owner);
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        parsed.set_query(None);
        parsed.set_fragment(None);
        parsed.to_string()
    }

    /// `args(owner, args)`: `NAME=value` and `--name value` with a secret-looking name lose the value; the other
    /// arguments lose the secret parts of a link (after `=` when there is one).
    pub fn args(&mut self, owner: &str, args: &[String]) -> Vec<String> {
        args.iter()
            .enumerate()
            .map(|(index, arg)| {
                if let Some(separator) = arg.find(['=', ':'])
                    && separator > 0
                    && secret_name().is_match(&arg[..separator])
                {
                    self.add(owner);
                    return arg[..=separator].to_owned();
                }
                let flag = index.checked_sub(1).and_then(|previous| args.get(previous));
                if !arg.starts_with('-')
                    && flag.is_some_and(|flag| flag.starts_with('-') && !flag.contains(['=', ':']) && secret_name().is_match(flag))
                {
                    self.add(owner);
                    return String::new();
                }
                match arg.find('=') {
                    Some(equals) if equals > 0 => format!("{}{}", &arg[..=equals], self.url(owner, &arg[equals + 1..])),
                    _ => self.url(owner, arg),
                }
            })
            .collect()
    }

    /// `origin(owner, value)`: a link reduced to its origin when it has more than that.
    pub fn origin(&mut self, owner: &str, value: &str) -> String {
        if value.is_empty() {
            return value.to_owned();
        }
        let Ok(parsed) = Url::parse(value) else { return value.to_owned() };
        let origin = parsed.origin().ascii_serialization();
        let href = parsed.as_str();
        if format!("{origin}/") == href || origin == href {
            return value.to_owned();
        }
        self.add(owner);
        origin
    }

    /// `cleared()`.
    pub fn cleared(&self) -> Vec<String> {
        self.names.clone()
    }
}
