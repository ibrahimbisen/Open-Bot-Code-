//! The provider stderr classifiers of `src/backend/agent/provider-diagnostics.ts` that the provider runtime reads in
//! `#bindClient` (which records are logged only, which report an MCP server or a usage limit, which reach the user).
//!
//! The patterns are the TypeScript ones, compiled with JavaScript semantics (`codebot_runtime::js_text`): a pattern
//! without the `u` flag sees UTF-16 units, and with `i` it sees the ASCII-folded text (the pattern is in lower case).
use codebot_runtime::js_text::{ascii_fold_view, is_match, js_regex, unit_view};
use serde_json::Value;
use std::sync::OnceLock;

type Test = Box<dyn Fn(&str) -> bool + Send + Sync>;
type Capture = Box<dyn Fn(&str) -> Option<(usize, Option<String>)> + Send + Sync>;

/// How a pattern reads its text: the JavaScript flags `u` and `i`.
#[derive(Clone, Copy)]
enum Flags {
    /// No flag.
    Plain,
    /// `i`.
    Fold,
    /// `u`.
    Unicode,
    /// `iu`.
    UnicodeFold,
}

fn view(flags: Flags, text: &str) -> String {
    match flags {
        Flags::Plain => unit_view(text),
        Flags::Fold => ascii_fold_view(text),
        Flags::Unicode | Flags::UnicodeFold => text.to_string(),
    }
}

fn compile(pattern: &str, flags: Flags) -> Test {
    let re = js_regex(pattern, matches!(flags, Flags::Unicode | Flags::UnicodeFold), matches!(flags, Flags::UnicodeFold));
    Box::new(move |text| is_match(&re, &view(flags, text)))
}

fn compile_capture(pattern: &str, flags: Flags) -> Capture {
    let re = js_regex(pattern, matches!(flags, Flags::Unicode | Flags::UnicodeFold), matches!(flags, Flags::UnicodeFold));
    Box::new(move |text| {
        let text = view(flags, text);
        let found = re.captures(&text).ok().flatten()?;
        let whole = found.get(0)?;
        Some((whole.end(), found.get(1).map(|group| group.as_str().to_string())))
    })
}

macro_rules! test {
    ($pattern:expr, $flags:expr) => {{
        static CELL: OnceLock<Test> = OnceLock::new();
        CELL.get_or_init(|| compile($pattern, $flags))
    }};
}

macro_rules! capture {
    ($pattern:expr, $flags:expr) => {{
        static CELL: OnceLock<Capture> = OnceLock::new();
        CELL.get_or_init(|| compile_capture($pattern, $flags))
    }};
}

fn names_codebot(message: &str) -> bool {
    test!("codebot", Flags::Fold)(message)
}

/// `isMcpSubsystemDiagnostic(message)`.
pub fn is_mcp_subsystem_diagnostic(message: &str) -> bool {
    !names_codebot(message)
        && test!(r"\b(mcp|rmcp)\b|\bworker quit with (?:fatal|join error|reason):", Flags::Fold)(message)
}

/// `isMcpSignInDiagnostic(message)`.
pub fn is_mcp_sign_in_diagnostic(message: &str) -> bool {
    test!(
        r"\bauth ?required\b|\bunauthori[sz]ed\b|\bnot (?:authenticated|logged in)\b|\b(?:http|status(?:\s+code)?)[^a-z0-9_]{0,3}401\b",
        Flags::Fold
    )(message)
}

/// `isMcpSessionClosingDiagnostic(message)`.
pub fn is_mcp_session_closing_diagnostic(message: &str) -> bool {
    test!(r"\bsession is closing \(process scope already reclaimed\)", Flags::Unicode)(message)
}

/// `mcpProviderFailureKind(message)`.
pub fn mcp_provider_failure_kind(message: &str) -> &'static str {
    if is_mcp_sign_in_diagnostic(message) {
        return "sign_in";
    }
    if test!(r"\btimed out\b|\bdeadline has elapsed\b", Flags::Fold)(message) {
        return "timeout";
    }
    if test!(r"\bHTTP[^A-Za-z0-9_]{0,3}5\d\d\b", Flags::Plain)(message)
        || test!(
            r"\bstatus(?:\s+code)?[^a-z0-9_]{0,3}5\d\d\b|\bservice unavailable\b|\bbad gateway\b|\bgateway time-?out\b",
            Flags::Fold
        )(message)
    {
        return "unavailable";
    }
    if test!(
        r"\berror sending request\b|\bconnection (?:refused|reset)\b|\beconnrefused\b|\beconnreset\b|\benotfound\b|\beai_again\b|\behostunreach\b|\benetunreach\b|\bdns error\b|\bfailed to lookup address\b|\bno route to host\b|\bnetwork is unreachable\b",
        Flags::Fold
    )(message)
    {
        return "unreachable";
    }
    "failed"
}

/// `MCP_PROVIDER_FAILURE_TEXT[kind]`.
pub fn mcp_provider_failure_text(kind: &str) -> &'static str {
    match kind {
        "sign_in" => "error.backend.mcpServerSignInForProvider",
        "timeout" => "error.backend.mcpServerTimedOutInProvider",
        "unavailable" => "error.backend.mcpServerUnavailableInProvider",
        "unreachable" => "error.backend.mcpServerUnreachableInProvider",
        _ => "error.backend.mcpServerFailedInProvider",
    }
}

/// `isTelemetryExportDiagnostic(message)`.
pub fn is_telemetry_export_diagnostic(message: &str) -> bool {
    !names_codebot(message)
        && test!(
            r"\b(?:batch(?:span|log|logrecord)processor|(?:span|log|logrecord|metric)exporter|opentelemetry|otlp|otel)\b",
            Flags::Fold
        )(message)
}

/// The reply that an ACP agent also logged (`AcpRequestEcho`).
#[derive(Debug, Clone, PartialEq)]
pub struct AcpRequestEcho {
    pub method: Option<String>,
    pub error: Option<String>,
}

/// What the echo reader says of one record (`AcpRequestEcho | null | undefined`).
#[derive(Debug, Clone, PartialEq)]
pub enum EchoRead {
    /// `undefined`: not part of an echo.
    Other,
    /// `null`: inside an echo that goes on.
    Inside,
    /// The end of an echo.
    Done(AcpRequestEcho),
}

/// `createAcpRequestEchoReader()`.
#[derive(Default)]
pub struct AcpRequestEchoReader {
    open: bool,
    depth: i64,
    method: Option<String>,
    error: Option<String>,
}

fn bracket_balance(line: &str) -> i64 {
    let (mut balance, mut in_string, mut escaped) = (0, false, false);
    for char in line.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if char == '\\' {
                escaped = true;
            } else if char == '"' {
                in_string = false;
            }
        } else if char == '"' {
            in_string = true;
        } else if char == '{' || char == '[' {
            balance += 1;
        } else if char == '}' || char == ']' {
            balance -= 1;
        }
    }
    balance
}

impl AcpRequestEchoReader {
    pub fn read(&mut self, record: &str) -> EchoRead {
        let start = test!(r"^Error handling request\b", Flags::Plain)(record);
        if !self.open && !start {
            return EchoRead::Other;
        }
        if start {
            self.open = true;
            self.depth = 0;
            self.method = None;
            self.error = None;
        }
        let field = capture!(r#"^(method|message):\s*"(.*)",?$"#, Flags::Plain);
        if let Some((_, Some(name))) = field(record) {
            let value = capture!(r#"^(?:method|message):\s*"(.*)",?$"#, Flags::Plain)(record).and_then(|(_, value)| value);
            if name == "method" && self.method.is_none() {
                self.method = value;
            } else if name == "message" && self.method.is_some() {
                self.error = value;
            }
        }
        self.depth += bracket_balance(record);
        if self.depth > 0 {
            return EchoRead::Inside;
        }
        self.open = false;
        EchoRead::Done(AcpRequestEcho { method: self.method.clone(), error: self.error.clone() })
    }
}

/// `isToolCallDiagnostic(message)`.
pub fn is_tool_call_diagnostic(message: &str) -> bool {
    test!(r"\btool_error:\s*(?:tool_output_error|execution_failure|parse_failure)\b", Flags::Plain)(message)
        || test!(
            r#"\berror executing cascade step:\s*CORTEX_STEP_TYPE_MCP_TOOL:\s*(?:calling "tools/call":\s*)?Error:"#,
            Flags::Plain
        )(message)
        || test!(
            r#"\berror executing cascade step:\s*CORTEX_STEP_TYPE_MCP_TOOL:\s*MCP tool call to server "[^"]+" timed out\b"#,
            Flags::Plain
        )(message)
}

/// `isUsageReadDiagnostic(message)`.
pub fn is_usage_read_diagnostic(message: &str) -> bool {
    test!(r"\bERROR\s+billing:\s+(?:upstream request failed|upstream error|failed to parse response)\b", Flags::Plain)(
        message,
    )
}

/// `isAcpHandlerDiagnostic(message)`.
pub fn is_acp_handler_diagnostic(message: &str) -> bool {
    test!(r"^Error handling (?:request|notification)\b", Flags::Plain)(message)
}

/// `isIgnoredConfigDiagnostic(message)`.
pub fn is_ignored_config_diagnostic(message: &str) -> bool {
    test!(r"\bCodex is ignoring \d+ unrecognized configuration settings?\b", Flags::Plain)(message)
}

/// `isGlogBelowErrorDiagnostic(message)`.
pub fn is_glog_below_error_diagnostic(message: &str) -> bool {
    let record = capture!(
        r"(?s)^(?:.*\bharness stderr:\s*|(?!.*\bharness stderr:))(?:ERROR: logging before (?:google\.Init|flag\.Parse):\s*)?([IWEF])\d{4} \d{2}:\d{2}:\d{2}\.\d+\s+\d+\s+[^\s\]]+:\d+\]",
        Flags::Unicode
    );
    matches!(record(message).and_then(|(_, severity)| severity).as_deref(), Some("I" | "W"))
}

/// `isRustLogBelowErrorDiagnostic(message)`.
pub fn is_rust_log_below_error_diagnostic(message: &str) -> bool {
    test!(
        r"^\[?(?:\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\s+)?(?:TRACE|DEBUG|INFO|WARN)\s",
        Flags::Unicode
    )(message)
}

/// `isStructuredLogBelowErrorDiagnostic(message)`.
pub fn is_structured_log_below_error_diagnostic(message: &str) -> bool {
    let text = codebot_runtime::js_text::js_trim(message);
    if !text.starts_with('{') || !text.ends_with('}') {
        return false;
    }
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(text) else { return false };
    match record.get("level") {
        Some(Value::String(level)) => {
            matches!(level.to_lowercase().as_str(), "trace" | "debug" | "info" | "notice" | "warn" | "warning")
        }
        Some(Value::Number(level)) => level.as_f64().is_some_and(|level| level < 50.0),
        _ => false,
    }
}

/// `isPiWarningDiagnostic(message)`.
pub fn is_pi_warning_diagnostic(message: &str) -> bool {
    message.starts_with("Warning: ")
}

/// `message.replace(LOG_TIMESTAMP_PREFIX, "")`.
pub fn without_log_timestamp(message: &str) -> String {
    let prefix = capture!(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\s+", Flags::Plain);
    match prefix(message) {
        // The prefix has only characters of one UTF-16 unit, so its length in units is its length in characters.
        Some((end, _)) => message.chars().skip(unit_view(message)[..end].chars().count()).collect(),
        None => message.to_string(),
    }
}

/// `isBalanceDiagnostic(message)`.
pub fn is_balance_diagnostic(message: &str) -> bool {
    test!(r"\b(?:credits?|balance|quota|billing)\b", Flags::UnicodeFold)(message)
}

/// `isPlanLimitDiagnostic(message)`.
pub fn is_plan_limit_diagnostic(message: &str) -> bool {
    if is_balance_diagnostic(message) && !test!(r"\b(?:try again at|limit · resets)\b", Flags::UnicodeFold)(message) {
        return false;
    }
    test!(r"\bhit your (?:(?:session|weekly|usage|plan|opus|sonnet|fable|\d+-hour) )*limit\b", Flags::UnicodeFold)(message)
        || test!(
            r"\b(?:hit|reached) your (?:session|weekly|\d+-hour) (?!(?:spend|rate|context|tokens?|requests?)\b)[\w-]+ limit\b",
            Flags::UnicodeFold
        )(message)
        || test!(r"\b(?:session|weekly) (?:usage )?limit\b.{0,80}\b(?:reached|resets?)\b", Flags::UnicodeFold)(message)
        || test!(r"\b(?:GoUsageLimitError|Go usage limit exceeded)\b", Flags::Unicode)(message)
        || test!(r"\busage limit reached for \d+ ?hours?\b", Flags::UnicodeFold)(message)
        || test!(r"\b(?:daily|weekly|monthly) limit exhausted\b", Flags::UnicodeFold)(message)
        || test!(r"\bsubscription:free-usage-exhausted\b", Flags::Unicode)(message)
}

/// `isUsageLimitDiagnostic(message)`.
pub fn is_usage_limit_diagnostic(message: &str) -> bool {
    test!(r"\binsufficient[_ -]?(?:quota|credits?)\b", Flags::UnicodeFold)(message)
        || test!(
            r"\b(?:quota|credits?|credit balance|usage balance|usage limits?)\b.{0,80}\b(?:exhausted|depleted|exceeded|insufficient|reached|too low)\b",
            Flags::UnicodeFold
        )(message)
        || test!(
            r"\b(?:exhausted|depleted|exceeded|insufficient|reached)\b.{0,80}\b(?:quota|credits?|credit balance|usage balance|usage limits?)\b",
            Flags::UnicodeFold
        )(message)
        || test!(r"\bbilling hard limit (?:has been )?reached\b", Flags::UnicodeFold)(message)
        || is_plan_limit_diagnostic(message)
}

/// A crash pattern of `#withExitDetail` (`provider-runtime.ts`, `agent-client.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitPattern {
    /// `OPENCODE_NEWER_DATABASE`.
    OpencodeNewerDatabase,
    /// `CODEX_STATE_BUSY`.
    CodexStateBusy,
    /// `KILLED_BY_SYSTEM`.
    KilledBySystem,
    /// `ILLEGAL_INSTRUCTION`.
    IllegalInstruction,
    /// `GROK_DEFAULT_MODEL_NOT_ALLOWED`.
    GrokDefaultModel,
    /// `PROCESSOR_FEATURE_MISSING`.
    ProcessorFeature,
    /// `BUN_PROCESSOR_FEATURE_MISSING`.
    BunProcessorFeature,
    /// `LARGE_MEMORY_PAGES`.
    LargeMemoryPages,
    /// `IPV6_MISSING`.
    Ipv6Missing,
}

/// `<pattern>.test(text)` for a crash pattern.
pub fn exit_pattern(pattern: ExitPattern, text: &str) -> bool {
    match pattern {
        ExitPattern::OpencodeNewerDatabase => {
            test!(r"\bDatabase is not empty and has no session table\b", Flags::Unicode)(text)
        }
        ExitPattern::CodexStateBusy => test!(r"\btimed out waiting for state db backfill\b", Flags::Unicode)(text),
        ExitPattern::KilledBySystem => test!(r"\(signal SIGKILL\)", Flags::Unicode)(text),
        ExitPattern::IllegalInstruction => test!(r"\(signal SIGILL\)", Flags::Unicode)(text),
        ExitPattern::GrokDefaultModel => test!(
            r"\(your default\) isn't allowed by allowed_models\b|\bNone of your models are allowed by allowed_models\b",
            Flags::Unicode
        )(text),
        ExitPattern::ProcessorFeature => {
            test!(r"\bcompiled with \S+ enabled, but this feature is not available\b", Flags::UnicodeFold)(text)
        }
        ExitPattern::BunProcessorFeature => {
            test!(r"\bthis CPU is missing \S+ support,? (?:which|that) Bun requires\b", Flags::UnicodeFold)(text)
        }
        ExitPattern::LargeMemoryPages => {
            test!(r"\bpage-size\.cc\b|\bCompile-time page size does not match\b", Flags::Unicode)(text)
        }
        ExitPattern::Ipv6Missing => test!(r"\b(?:AF_INET6|enforce_kernel_ipv6_support)\b", Flags::Unicode)(text),
    }
}

/// `classifyUserError(error) === "auth"` (`packages/user-errors/src/index.ts`) for an `Error` with this message.
pub fn is_auth_user_error(message: &str) -> bool {
    use crate::error::{errno_code, normalize_message};
    let message = normalize_message(message);
    let message = message.as_str();
    let code = errno_code(message);
    let code = code.as_deref().unwrap_or_default();
    let network = test!(
        r"^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
        Flags::UnicodeFold
    );
    if network(message)
        || ["ECONNREFUSED", "ECONNRESET", "ENOTFOUND", "EAI_AGAIN", "ERR_NETWORK", "ERR_INTERNET_DISCONNECTED"].contains(&code)
        || ["ETIMEDOUT", "ERR_CONNECTION_TIMED_OUT", "ENOSPC", "EACCES", "EPERM", "ENOENT", "EROFS", "EEXIST"].contains(&code)
    {
        return false;
    }
    if test!(r"^(?:HTTP )?401(?:\b|:)", Flags::Unicode)(message) {
        return true;
    }
    if test!(r"^(?:HTTP )?(?:403|429|5\d\d)(?:\b|:)", Flags::Unicode)(message)
        || test!(r#"\b429\s+too many requests\b|\blast status:\s*429\b|"status"\s*:\s*429\b"#, Flags::UnicodeFold)(message)
        || test!(r"\bCERT_NOT_YET_VALID\b|\bcertificate is not yet valid\b", Flags::UnicodeFold)(message)
    {
        return false;
    }
    test!(
        r#"\b401\s+unauthorized\b|\bunauthorized\s*\(\s*401\s*\)|\bhttp\s*401\b|"status"\s*:\s*401\b|\bunauthorized_unknown\b|could not parse your authentication token|please try signing in again|please log out and sign in again|\binvalid_api_key\b|\bnot authenticated\b"#,
        Flags::UnicodeFold
    )(message)
}

/// `/error|failed|warning/i.test(raw)`: the records that the runtime reads at all.
pub fn reports_a_problem(raw: &str) -> bool {
    test!("error|failed|warning", Flags::Fold)(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_classifiers_follow_the_typescript_patterns() {
        assert!(is_mcp_subsystem_diagnostic("rmcp::service: worker quit with fatal: x"));
        assert!(!is_mcp_subsystem_diagnostic("codebot mcp failed"));
        assert_eq!(mcp_provider_failure_kind("HTTP 503 from server"), "unavailable");
        assert_eq!(mcp_provider_failure_kind("status code: 401"), "sign_in");
        assert!(is_glog_below_error_diagnostic("W0101 12:00:00.123 77 main.go:10] slow"));
        assert!(!is_glog_below_error_diagnostic("E0101 12:00:00.123 77 main.go:10] broke"));
        assert!(is_glog_below_error_diagnostic("x harness stderr: I0101 12:00:00.1 7 a.go:1] ok"));
        assert!(is_rust_log_below_error_diagnostic("2026-01-01T00:00:00Z WARN codex: slow"));
        assert!(is_structured_log_below_error_diagnostic(r#"{"level":30,"msg":"x"}"#));
        assert!(!is_structured_log_below_error_diagnostic(r#"{"level":"error"}"#));
        assert!(is_usage_limit_diagnostic("You've hit your weekly limit"));
        assert!(!is_plan_limit_diagnostic("You've reached your weekly spend limit"));
        assert_eq!(without_log_timestamp("2026-01-01T00:00:00.5Z  boom"), "boom");
        let mut reader = AcpRequestEchoReader::default();
        assert_eq!(reader.read("Error handling request {"), EchoRead::Inside);
        assert_eq!(reader.read(r#"method: "session/prompt","#), EchoRead::Inside);
        assert_eq!(reader.read(r#"message: "bad","#), EchoRead::Inside);
        assert_eq!(
            reader.read("}"),
            EchoRead::Done(AcpRequestEcho { method: Some("session/prompt".into()), error: Some("bad".into()) })
        );
        assert_eq!(reader.read("other"), EchoRead::Other);
    }
}
