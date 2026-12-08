//! Port of `src/backend/agent/plan-continuation.ts` (heuristics and chain state machine) plus the five
//! continuation prompts of `delivery-content.ts`. Pure: no clock, no I/O.
//!
//! Regexes keep the JS meaning through `js_text` (see there). Patterns are written in lower case:
//! JS `/i` without `u` folds ASCII only, so the haystack goes through `ascii_fold_view` and the pattern is case-sensitive.

use crate::js_text::{ascii_fold_view, is_js_space, is_match, js_regex, js_trim, js_trim_end, utf16_len, utf16_tail};
use fancy_regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

pub const FINISH_CHECK_LIMIT: i64 = 3;
pub const NEXT_STEP_LIMIT: i64 = 2;
pub const NEXT_STEP_ANSWER_MAX: usize = 400;
/// `continuationLimit` used by agent-service.ts.
pub const AGENT_SERVICE_CONTINUATION_LIMIT: i64 = 5;

/// Fill `@NAME@` placeholders (keeps `{n,m}` quantifiers readable).
fn sub(pattern: &str, values: &[(&str, &str)]) -> String {
    let mut out = pattern.to_string();
    for (name, value) in values {
        out = out.replace(&format!("@{name}@"), value);
    }
    out
}

const CONTINUE_VERB: &str = "(?:continue|keep going|go on|carry on|move on)";
const WORK_PARTS: &str = "(?:steps|work|items|parts|ones|tasks|files|tests|changes|fixes|edits|checks|pages|sections|list|plan)";
const SENTENCE_CHAR: &str = r"(?:[^.!?\n]|\.(?=\S))";
const SENTENCE_START: &str = r"(?:^|[.!:…–—]\s+|\s-\s+|\n\s*)";
const WORK_VERB: &str = r"(?:run|re-?run|check|test|fix|update|edit|write|create|add|build|install|open|read|look|search|inspect|review|verify|start|try|apply|implement|rename|move|refactor|debug|finish|continue|configure|set\s+up|generate|download|compile|patch|query|consult(?!\s+with\b)|fetch|retrieve|pull)";
const WORK_GERUND: &str = r"(?:(?:re-?)?running(?!\s+(?:late|low|out|behind|into)\b)|checking(?!\s+with\b)|testing|fixing|updating|editing|writing(?!\s+to\b)|creating|adding|building|installing|opening|reading|looking\s+(?:at|into|up|through|for(?!\s+your\b))|searching|inspecting|reviewing|verifying|trying(?!\s+(?:my|our)\b)|applying|implementing|refactoring|debugging|configuring|generating|downloading|compiling|patching|querying|consulting(?!\s+with\b)|fetching|retrieving|pulling)";

struct JsRe {
    re: Regex,
    /// true: JS `/i` without `u`, the haystack must go through `ascii_fold_view`.
    ascii_fold: bool,
}

impl JsRe {
    fn non_unicode(pattern: &str) -> Self {
        JsRe { re: js_regex(pattern, false, false), ascii_fold: true }
    }
    fn unicode_fold(pattern: &str) -> Self {
        JsRe { re: js_regex(pattern, true, true), ascii_fold: false }
    }
    fn test(&self, text: &str) -> bool {
        if self.ascii_fold {
            is_match(&self.re, &ascii_fold_view(text))
        } else {
            is_match(&self.re, text)
        }
    }
}

static NOT_WAITING: LazyLock<String> = LazyLock::new(|| {
    sub(
        r"(?!@SC@*\b(?:(?:if|when|once|after|unless|until|as\s+soon\s+as)\s+(?:you|your)|get\s+back|once\s+approved|(?:your|the\s+user['’]s)\s+(?:approval|confirmation|permission)|later|tomorrow|next\s+(?:week|month|time)|back\s+in)\b)",
        &[("SC", SENTENCE_CHAR)],
    )
});

static ASKS_TO_CONTINUE: LazyLock<JsRe> = LazyLock::new(|| {
    let rest = sub(
        r"(?:\s+(?:with|to|on)\s+(?:the\s+)?(?:next(?:\s+(?:steps?|ones?|parts?|phases?|items?))?|rest(?:\s+of\s+(?:it|them|the\s+@WP@))?|remaining(?:\s+@WP@)?|steps?\s+\d+))?",
        &[("WP", WORK_PARTS)],
    );
    JsRe::non_unicode(&sub(
        r"^(?:[^?？]*[.!]\s+)?(?:(?:(?:shall|should|can|may)\s+i|(?:do\s+you\s+)?want\s+me\s+to|would\s+you\s+like\s+me\s+to|ok(?:ay)?\s+(?:if\s+i|to))\s+)?@CV@@REST@\s*\?+$",
        &[("CV", CONTINUE_VERB), ("REST", &rest)],
    ))
});

static NAMES_NEXT_STEP: LazyLock<JsRe> = LazyLock::new(|| {
    JsRe::non_unicode(&sub(
        r"(?:\blet me now\b|\bnow let me\b|\bi['’]ll now\b|\bi will now\b|\bnow i(?:['’]ll| will)\b|\bnext,?\s+i(?:['’]ll| will)\b)(?!\s+(?:wait|hold|pause|stop)\b)@NW@[^.!?\n]{0,100}[.:…]?\s*$",
        &[("NW", &NOT_WAITING)],
    ))
});

static ANNOUNCES_WORK: LazyLock<JsRe> = LazyLock::new(|| {
    JsRe::non_unicode(&sub(
        r"@SS@(?:(?:ok(?:ay)?|now|next|first|then|so)[,:]?\s+)*(?:let\s+me|i['’]ll|i\s+will|i['’]m\s+going\s+to|i\s+am\s+going\s+to)\s+(?:(?:now|first|next|then|also|quickly)\s+)?@WV@\b(?!\s+you\b)@NW@@SC@{0,120}[.:…]?\s*$",
        &[("SS", SENTENCE_START), ("WV", WORK_VERB), ("NW", &NOT_WAITING), ("SC", SENTENCE_CHAR)],
    ))
});

static STATES_WORK: LazyLock<JsRe> = LazyLock::new(|| {
    JsRe::non_unicode(&sub(
        r"@SS@(?:(?:ok(?:ay)?|now|so)[,:]?\s+)*(?:(?:i['’]m|i\s+am)\s+(?:now\s+)?@WG@\b(?!\s+you\b)@NW@@SC@{0,120}[.:…]?|@WG@\b@NW@@SC@{0,120}(?:…|\.{3}))\s*$",
        &[("SS", SENTENCE_START), ("WG", WORK_GERUND), ("NW", &NOT_WAITING), ("SC", SENTENCE_CHAR)],
    ))
});

const PT_WORK_VERBS: [&str; 49] = [
    "ver", "olhar", "dar uma olhada", "rodar", "executar", "verificar", "checar", "conferir", "testar", "corrigir",
    "consertar", "atualizar", "editar", "escrever", "criar", "adicionar", "compilar", "instalar", "abrir", "ler",
    "procurar", "buscar", "pesquisar", "inspecionar", "revisar", "analisar", "investigar", "consultar", "acessar",
    "baixar", "carregar", "listar", "obter", "puxar", "aplicar", "implementar", "renomear", "mover", "refatorar",
    "depurar", "validar", "tentar", "iniciar", "começar", "continuar", "terminar", "finalizar", "configurar", "gerar",
];

fn pt_pattern(verbs: &[String]) -> String {
    let joined: Vec<String> = verbs.iter().map(|verb| verb.replace(' ', r"\s+")).collect();
    format!(r"(?:{})(?!\p{{L}})", joined.join("|"))
}

/// JS `verb.replace(/r(?=\s|$)/, "ndo")`: the first `r` followed by whitespace or the end.
fn to_gerund(verb: &str) -> String {
    let chars: Vec<char> = verb.chars().collect();
    for i in 0..chars.len() {
        let next_ok = match chars.get(i + 1) {
            None => true,
            Some(c) => matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0B}' | '\u{0C}') || is_js_space(*c),
        };
        if chars[i] == 'r' && next_ok {
            let mut out: String = chars[..i].iter().collect();
            out.push_str("ndo");
            out.extend(chars[i + 1..].iter());
            return out;
        }
    }
    verb.to_string()
}

static PT_ANNOUNCES_WORK: LazyLock<JsRe> = LazyLock::new(|| {
    let verbs: Vec<String> = PT_WORK_VERBS.iter().map(|v| v.to_string()).collect();
    let gerunds: Vec<String> = PT_WORK_VERBS.iter().filter(|v| **v != "ver").map(|v| to_gerund(v)).collect();
    let pt_verb = pt_pattern(&verbs);
    let pt_gerund = pt_pattern(&gerunds);
    let not_waiting = sub(
        r"(?!@SC@*(?:\b(?:se|quando|assim\s+que|depois\s+que|logo\s+que|caso)\s+(?:você|voce|vc|o\s+senhor|a\s+senhora)|\b(?:se|caso|quando)\s+(?:quiser|queira|preferir|prefira|desejar|deseje|puder|possa|achar|ache|precisar|precise)(?!\p{L})|\b(?:sua|tua)\s+(?:aprovação|aprovacao|confirmação|confirmacao|autorização|autorizacao|permissão|permissao|resposta)|\bmais\s+tarde|\bem\s+breve|\bdaqui\s+a\s+pouco|\bdepois(?=\s*[.!…]*\s*$)|\bamanh|\bpróxima\s+(?:semana|vez)|\bdepois\s+(?:te|lhe)\s+(?:aviso|falo)|\b(?:te|lhe)\s+(?:retorno|dou\s+(?:um\s+)?retorno)|\b(?:retorno|volto)\s+(?:em|mais|depois)))",
        &[("SC", SENTENCE_CHAR)],
    );
    JsRe::unicode_fold(&sub(
        r"@SS@(?:(?:ok(?:ay)?|certo|beleza|agora|então|primeiro|em\s+seguida)[,:]?\s+)*(?:(?:(?:eu\s+)?(?:vou|irei)\s+(?:agora\s+|já\s+|primeiro\s+)?|deix[ae](?:-me|\s+eu)\s+)@PV@@NW@@SC@{0,120}[.:…]?|(?:eu\s+)?(?:estou|tô)\s+(?:agora\s+)?@PG@@NW@@SC@{0,120}[.:…]?|@PG@@NW@@SC@{0,120}(?:…|\.{3}))\s*$",
        &[("SS", SENTENCE_START), ("PV", &pt_verb), ("PG", &pt_gerund), ("NW", &not_waiting), ("SC", SENTENCE_CHAR)],
    ))
});

static NOTHING_FROM_USER: LazyLock<JsRe> = LazyLock::new(|| {
    JsRe::unicode_fold(
        r"(?:(?<=[.!…])\s+|\s*\n\s*)(?:nothing\s+(?:else\s+)?(?:(?:needed|required)\s+)?(?:from\s+you|for\s+you\s+to\s+do)|no\s+action\s+(?:needed|required)\s+from\s+you|(?:de\s+(?:você|voce|vc)|da\s+sua\s+parte)[,:]?\s+nada|nada\s+(?:de\s+(?:você|voce|vc)|da\s+sua\s+parte|para\s+(?:você|voce|vc)\s+fazer)|(?:você|voce|vc)\s+não\s+precisa\s+fazer\s+nada)[.!]?\s*$",
    )
});

static WAITS_FOR_USER: LazyLock<JsRe> = LazyLock::new(|| {
    JsRe::non_unicode(
        r"\b(?:i['’]ll|i will|i['’]m going to|let me)\s+(?:now\s+)?(?:wait|hold|pause|stop)\b|\bwaiting\s+(?:for|on)\s+(?:you|your)\b",
    )
});

/// `PROMISES_WORK` without its variable-width lookbehind. The lookbehind is done by hand in `promises_work_text`.
static PROMISES_REST: LazyLock<Regex> = LazyLock::new(|| {
    js_regex(
        r"^(?:i['’]ll|i\s+will|let\s+me|i['’]m\s+going\s+to|i\s+am\s+going\s+to|(?:eu\s+)?vou|(?:eu\s+)?irei|deix[ae](?:-me|\s+eu))\s+(?!(?:not|never|know|wait|hold|pause|stop|be\s+here|aguardar|esperar|ficar\s+(?:aguardando|esperando|no\s+aguardo))(?!\p{L}))\p{L}",
        true,
        true,
    )
});
static PROMISES_NEGATED: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r"(?:^|[^\p{L}])(?:não|nao|nunca)\s+$", true, true));
static SENTENCE_SPLIT: LazyLock<Regex> = LazyLock::new(|| js_regex(r"(?<=[.!…])\s+|\n+", true, false));

/// JS `replace(/[*_`>#]/g, "")`.
fn strip_markup(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '*' | '_' | '`' | '>' | '#')).collect()
}

fn last_line(answer: Option<&str>) -> String {
    let trimmed = js_trim_end(answer.unwrap_or(""));
    let line = trimmed.rsplit('\n').next().unwrap_or("");
    js_trim(&strip_markup(line)).to_string()
}

fn asks_to_continue(answer: Option<&str>) -> bool {
    ASKS_TO_CONTINUE.test(&last_line(answer))
}

pub fn waits_for_user(answer: Option<&str>) -> bool {
    let line = last_line(answer);
    ((line.contains('?') || line.contains('\u{ff1f}')) && !ASKS_TO_CONTINUE.test(&line)) || WAITS_FOR_USER.test(&line)
}

/// `text.replace(NOTHING_FROM_USER, "")` after markup removal and `trimEnd`.
fn plain_text(text: &str) -> String {
    let stripped = strip_markup(text);
    let trimmed = js_trim_end(&stripped);
    match NOTHING_FROM_USER.re.find(trimmed) {
        Ok(Some(found)) => format!("{}{}", &trimmed[..found.start()], &trimmed[found.end()..]),
        _ => trimmed.to_string(),
    }
}

pub fn stopped_before_next_step(answer: Option<&str>) -> bool {
    if asks_to_continue(answer) {
        return true;
    }
    let text = js_trim(answer.unwrap_or(""));
    let length = utf16_len(text);
    if length == 0 || length > NEXT_STEP_ANSWER_MAX {
        return false;
    }
    if NAMES_NEXT_STEP.test(&utf16_tail(text, 160)) {
        return true;
    }
    let plain = plain_text(text);
    ANNOUNCES_WORK.test(&plain) || STATES_WORK.test(&plain) || PT_ANNOUNCES_WORK.test(&plain)
}

fn promises_work_text(sentence: &str) -> bool {
    // Candidate positions: after an optional boundary char (or at 0 with the empty `^` branch).
    let mut candidates: Vec<usize> = vec![0];
    for (index, c) in sentence.char_indices() {
        let allowed = !(c.is_alphabetic() || c == '\'' || c == '\u{2019}');
        if allowed {
            candidates.push(index + c.len_utf8());
        }
    }
    candidates.into_iter().any(|p| {
        let negated = PROMISES_NEGATED.is_match(&sentence[..p]).unwrap_or(false);
        !negated && PROMISES_REST.is_match(&sentence[p..]).unwrap_or(false)
    })
}

pub fn promises_work(answer: Option<&str>) -> bool {
    let text = js_trim(answer.unwrap_or(""));
    let length = utf16_len(text);
    if length == 0 || length > NEXT_STEP_ANSWER_MAX || waits_for_user(answer) {
        return false;
    }
    let plain = plain_text(text);
    let mut start = 0;
    for found in SENTENCE_SPLIT.find_iter(&plain).flatten() {
        start = found.end();
    }
    promises_work_text(&plain[start..])
}

// ---- prompts (delivery-content.ts) ---------------------------------------------------------------------------------

pub(crate) const USER_LANGUAGE_LINE: &str =
    "Write each line for the user in the language of the user's chat messages, not in the language of CodeBot notes or other agents.";

fn continuation_count_lines(count: i64, limit: i64) -> Vec<String> {
    let mut lines = vec![format!("Automatic continuation {count} of {limit}.")];
    if count >= limit {
        lines.push("This can be the last automatic continuation of this request. If work is still left when you end this turn, end your answer with what is done, what is left, and what the user can send to continue.".to_string());
    }
    lines
}

pub fn plan_continuation_prompt(steps: &[&Step], count: i64, limit: i64) -> String {
    let mut lines = vec!["CodeBot note, not a message from the user. Your last turn ended while your plan still had open steps:".to_string()];
    for step in steps {
        let label = if step.status == StepStatus::InProgress { "in progress" } else { "pending" };
        lines.push(format!("- [{label}] {}", step.text));
    }
    lines.push("Continue the work now, from where you stopped. Do not repeat finished work or restate the plan. Keep the plan current and mark each step done when you finish it. If a step is already done, mark it done; if it no longer applies, remove it. Do not ask whether to continue. This note does not approve a risky action. If you must wait, need the user's input or approval, or are blocked, say so in one short line and end your turn.".to_string());
    lines.push(USER_LANGUAGE_LINE.to_string());
    lines.extend(continuation_count_lines(count, limit));
    lines.join("\n")
}

pub fn next_step_continuation_prompt(count: i64, limit: i64) -> String {
    let mut lines = vec![
        "CodeBot note, not a message from the user. Your last turn ended before the next step: you named the step or asked whether to continue, but you did not do it.".to_string(),
        "Do the next step now, and continue until the request is done. Do not repeat finished work or restate earlier answers. Do not ask whether to continue. This note does not approve a risky action. If the request is already done, say so in one short line and end your turn. If you must wait, need the user's input or approval, or are blocked, say so in one short line and end your turn.".to_string(),
        USER_LANGUAGE_LINE.to_string(),
    ];
    lines.extend(continuation_count_lines(count, limit));
    lines.join("\n")
}

pub fn finish_check_continuation_prompt(gap: &str, count: i64, limit: i64) -> String {
    let mut lines = vec![
        "CodeBot note, not a message from the user. A check of your last turn found that the request is not finished yet:".to_string(),
        gap.to_string(),
        "Do this work now, and continue until the request is done. Do not repeat finished work. Do not ask whether to continue. Before you say that the request is done, check the result. This note does not approve a risky action.".to_string(),
        "The user already sees your last answer. Do not write it again, also not in different words. At the end, write only what this work found or changed. The user does not see this note or the check: do not mention them, and do not say that a check or a verification is right or wrong. If this work confirms your last answer, or the request is already done, tell the user in one short line that you checked again and your last answer stays correct, and end your turn. If you must wait, need the user's input or approval, or are blocked, say so in one short line and end your turn.".to_string(),
        USER_LANGUAGE_LINE.to_string(),
    ];
    lines.extend(continuation_count_lines(count, limit));
    lines.join("\n")
}

pub fn compaction_continuation_prompt() -> String {
    [
        "CodeBot note, not a message from the user. Your last turn stopped because the connection failed while your context was compacted.",
        "Continue the work now, from where you stopped. Do not repeat finished work or restate earlier answers. Check the result of an action that was interrupted before you do it again. This note does not approve a risky action. If the request is already done, say so in one short line and end your turn. If you must wait, need the user's input or approval, or are blocked, say so in one short line and end your turn.",
        USER_LANGUAGE_LINE,
    ]
    .join("\n")
}

pub fn provider_exit_continuation_prompt() -> String {
    [
        "CodeBot note, not a message from the user. Your last turn stopped because your provider process exited while you wrote your answer, so the user got only its first part.",
        "Continue now: give the complete answer to the user's last message. Do not repeat finished work. An action that you started before the stop possibly finished or possibly still runs: check its result before you do it again, and if you cannot tell, say so instead of doing it again. This note does not approve a risky action. If you must wait, need the user's input or approval, or are blocked, say so in one short line and end your turn.",
        USER_LANGUAGE_LINE,
    ]
    .join("\n")
}

// ---- state machine -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum StepStatus {
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "inProgress")]
    InProgress,
    #[serde(rename = "completed")]
    Completed,
}

impl StepStatus {
    fn as_str(self) -> &'static str {
        match self {
            StepStatus::Pending => "pending",
            StepStatus::InProgress => "inProgress",
            StepStatus::Completed => "completed",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Step {
    pub text: String,
    pub status: StepStatus,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Plan {
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ContinuationKind {
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "nextStep")]
    NextStep,
    #[serde(rename = "finishCheck")]
    FinishCheck,
    #[serde(rename = "compaction")]
    Compaction,
    #[serde(rename = "providerExit")]
    ProviderExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum FinishCheckMode {
    #[serde(rename = "no")]
    No,
    #[serde(rename = "allowed")]
    Allowed,
    #[serde(rename = "only")]
    Only,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub current: i64,
    pub limit: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Consider {
    Continue { kind: ContinuationKind, current: i64, limit: i64 },
    Stopped { kind: &'static str },
    Check { kind: &'static str, continuations: i64, #[serde(rename = "earlierGaps")] earlier_gaps: Vec<String> },
}

impl Consider {
    fn go(kind: ContinuationKind, shown: Shown) -> Self {
        Consider::Continue { kind, current: shown.current, limit: shown.limit }
    }
    fn stopped() -> Self {
        Consider::Stopped { kind: "stopped" }
    }
    fn check(continuations: i64, earlier_gaps: Vec<String>) -> Self {
        Consider::Check { kind: "check", continuations, earlier_gaps }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum AfterFinishCheck {
    Continue { kind: ContinuationKind, current: i64, limit: i64 },
    LimitReached { kind: &'static str },
}

pub struct ConsiderInput<'a> {
    pub agent_id: &'a str,
    pub task_id: Option<&'a str>,
    pub delivery_ids: &'a [String],
    pub plan: Option<&'a Plan>,
    pub earlier_plan: Option<&'a Plan>,
    pub answer: Option<&'a str>,
    pub finish_check: Option<FinishCheckMode>,
    /// `nextStep` option: `Some(false)` turns next-step continuation off.
    pub next_step: Option<bool>,
}

pub struct FailureInput<'a> {
    pub agent_id: &'a str,
    pub task_id: Option<&'a str>,
    pub delivery_ids: &'a [String],
    pub plan: Option<&'a Plan>,
    pub earlier_plan: Option<&'a Plan>,
}

#[derive(Debug, Clone)]
struct Chain {
    delivery_ids: HashSet<String>,
    count: i64,
    kind: ContinuationKind,
    shown: Shown,
    next_steps: i64,
    checks: i64,
    gap: Option<String>,
    earlier_gaps: Vec<String>,
    is_final: bool,
    failure_continued: bool,
    plan: Option<Plan>,
    open_steps: String,
    earlier_steps: BTreeSet<String>,
}

fn lane_key(agent_id: &str, task_id: Option<&str>) -> String {
    match task_id {
        None => agent_id.to_string(),
        Some(task) => format!("{agent_id}\u{0}{task}"),
    }
}

fn step_key(step: &Step) -> String {
    serde_json::to_string(&(&step.text, step.status.as_str())).unwrap_or_default()
}

fn open_steps<'a>(plan: &'a Plan, earlier: &BTreeSet<String>) -> Vec<&'a Step> {
    plan.steps.iter().filter(|s| s.status != StepStatus::Completed && !earlier.contains(&step_key(s))).collect()
}

fn signature(open: &[&Step]) -> String {
    serde_json::to_string(&open.iter().map(|s| step_key(s)).collect::<Vec<_>>()).unwrap_or_default()
}

fn earlier_set(plan: Option<&Plan>) -> BTreeSet<String> {
    plan.map(|p| p.steps.iter().filter(|s| s.status != StepStatus::Completed).map(step_key).collect()).unwrap_or_default()
}

pub struct PlanContinuation {
    limit: i64,
    chains: HashMap<String, Chain>,
}

impl PlanContinuation {
    pub fn new(limit: i64) -> Self {
        PlanContinuation { limit, chains: HashMap::new() }
    }

    pub fn limit(&self) -> i64 {
        self.limit
    }

    pub fn consider(&mut self, input: &ConsiderInput) -> Option<Consider> {
        let key = lane_key(input.agent_id, input.task_id);
        let previous = self.chains.remove(&key);
        let chained = previous
            .as_ref()
            .is_some_and(|p| !input.delivery_ids.is_empty() && input.delivery_ids.iter().any(|d| p.delivery_ids.contains(d)));
        let prev = if chained { previous.as_ref() } else { None };
        let plan: Option<Plan> = input.plan.cloned().or_else(|| prev.and_then(|p| p.plan.clone()));
        let earlier_steps = match prev {
            Some(p) => p.earlier_steps.clone(),
            None => earlier_set(input.earlier_plan),
        };
        let count = prev.map_or(0, |p| p.count);
        let open = plan.as_ref().map(|p| open_steps(p, &earlier_steps)).unwrap_or_default();
        let open_sig = signature(&open);
        let open_empty = open.is_empty();
        let next_steps = prev.map_or(0, |p| p.next_steps);
        let checks = prev.map_or(0, |p| p.checks);
        let earlier_gaps: Vec<String> = prev.map(|p| p.earlier_gaps.clone()).unwrap_or_default();
        let mode = input.finish_check.unwrap_or(FinishCheckMode::No);
        let delivery_ids: HashSet<String> = input.delivery_ids.iter().cloned().collect();

        // checkAtLimit
        let check_at_limit = |chains: &mut HashMap<String, Chain>| -> Option<Consider> {
            let p = prev?;
            if mode == FinishCheckMode::No {
                return None;
            }
            chains.insert(
                key.clone(),
                Chain {
                    delivery_ids: delivery_ids.clone(),
                    count,
                    kind: ContinuationKind::FinishCheck,
                    shown: p.shown,
                    next_steps,
                    checks,
                    gap: None,
                    earlier_gaps: earlier_gaps.clone(),
                    is_final: true,
                    failure_continued: p.failure_continued,
                    plan: plan.clone(),
                    open_steps: open_sig.clone(),
                    earlier_steps: earlier_steps.clone(),
                },
            );
            Some(Consider::check(count, earlier_gaps.clone()))
        };

        if count >= self.limit {
            return if chained && !open_empty { Some(Consider::stopped()) } else { check_at_limit(&mut self.chains) };
        }
        let kind;
        if !open_empty && mode != FinishCheckMode::Only {
            if let Some(p) = prev
                && p.kind != ContinuationKind::NextStep
                && p.kind != ContinuationKind::FinishCheck
                && p.open_steps == open_sig
            {
                return Some(Consider::stopped());
            }
            kind = ContinuationKind::Plan;
        } else if mode != FinishCheckMode::Only
            && input.next_step != Some(false)
            && next_steps < NEXT_STEP_LIMIT
            && stopped_before_next_step(input.answer)
        {
            kind = ContinuationKind::NextStep;
        } else if mode != FinishCheckMode::No && checks < FINISH_CHECK_LIMIT {
            self.chains.insert(
                key,
                Chain {
                    delivery_ids,
                    count,
                    kind: ContinuationKind::FinishCheck,
                    shown: Shown { current: checks, limit: FINISH_CHECK_LIMIT },
                    next_steps,
                    checks,
                    gap: None,
                    earlier_gaps: earlier_gaps.clone(),
                    is_final: false,
                    failure_continued: prev.is_some_and(|p| p.failure_continued),
                    plan,
                    open_steps: open_sig,
                    earlier_steps,
                },
            );
            return Some(Consider::check(count, earlier_gaps));
        } else {
            return check_at_limit(&mut self.chains);
        }
        let shown = if kind == ContinuationKind::Plan {
            Shown { current: count + 1, limit: self.limit }
        } else {
            Shown { current: next_steps + 1, limit: next_steps + (NEXT_STEP_LIMIT - next_steps).min(self.limit - count) }
        };
        self.chains.insert(
            key,
            Chain {
                delivery_ids,
                count: count + 1,
                kind,
                shown,
                next_steps: if kind == ContinuationKind::NextStep { next_steps + 1 } else { next_steps },
                checks,
                gap: None,
                earlier_gaps,
                is_final: false,
                failure_continued: prev.is_some_and(|p| p.failure_continued),
                plan,
                open_steps: open_sig,
                earlier_steps,
            },
        );
        Some(Consider::go(kind, shown))
    }

    pub fn after_finish_check(&mut self, agent_id: &str, task_id: Option<&str>, gap: &str) -> Option<AfterFinishCheck> {
        let key = lane_key(agent_id, task_id);
        let chain = self.chains.get(&key).cloned();
        match chain {
            Some(c) if c.kind == ContinuationKind::FinishCheck && c.gap.is_none() && !c.is_final => {
                let shown = Shown {
                    current: c.checks + 1,
                    limit: c.checks + (FINISH_CHECK_LIMIT - c.checks).min(self.limit - c.count),
                };
                let mut next = c;
                next.count += 1;
                next.checks += 1;
                next.gap = Some(gap.to_string());
                next.earlier_gaps.push(gap.to_string());
                next.shown = shown;
                self.chains.insert(key, next);
                Some(AfterFinishCheck::Continue { kind: ContinuationKind::FinishCheck, current: shown.current, limit: shown.limit })
            }
            other => {
                self.chains.remove(&key);
                if other.is_some_and(|c| c.is_final) {
                    Some(AfterFinishCheck::LimitReached { kind: "limitReached" })
                } else {
                    None
                }
            }
        }
    }

    pub fn waits_for_check(&self, agent_id: &str, task_id: Option<&str>) -> bool {
        self.chains.get(&lane_key(agent_id, task_id)).is_some_and(|c| c.kind == ContinuationKind::FinishCheck && c.gap.is_none())
    }

    pub fn after_failed_compaction(&mut self, input: &FailureInput) -> Option<Consider> {
        self.after_failure(ContinuationKind::Compaction, input)
    }

    pub fn after_provider_exit(&mut self, input: &FailureInput) -> Option<Consider> {
        self.after_failure(ContinuationKind::ProviderExit, input)
    }

    fn after_failure(&mut self, kind: ContinuationKind, input: &FailureInput) -> Option<Consider> {
        let key = lane_key(input.agent_id, input.task_id);
        let previous = self.chains.remove(&key);
        let chained = previous.as_ref().is_some_and(|p| input.delivery_ids.iter().any(|d| p.delivery_ids.contains(d)));
        let prev = if chained { previous.as_ref() } else { None };
        let count = prev.map_or(0, |p| p.count);
        if count >= self.limit || prev.is_some_and(|p| p.failure_continued) {
            return None;
        }
        let plan: Option<Plan> = input.plan.cloned().or_else(|| prev.and_then(|p| p.plan.clone()));
        let earlier_steps = match prev {
            Some(p) => p.earlier_steps.clone(),
            None => earlier_set(input.earlier_plan),
        };
        let shown = Shown { current: 1, limit: 1 };
        let open_sig = signature(&plan.as_ref().map(|p| open_steps(p, &earlier_steps)).unwrap_or_default());
        self.chains.insert(
            key,
            Chain {
                delivery_ids: input.delivery_ids.iter().cloned().collect(),
                count: count + 1,
                kind,
                shown,
                next_steps: prev.map_or(0, |p| p.next_steps),
                checks: prev.map_or(0, |p| p.checks),
                gap: None,
                earlier_gaps: prev.map(|p| p.earlier_gaps.clone()).unwrap_or_default(),
                is_final: false,
                failure_continued: true,
                plan,
                open_steps: open_sig,
                earlier_steps,
            },
        );
        Some(Consider::go(kind, shown))
    }

    pub fn claim(&mut self, agent_id: &str, task_id: Option<&str>, delivery_id: &str, others_queued: bool) -> Option<String> {
        let key = lane_key(agent_id, task_id);
        let chain = match self.chains.get(&key) {
            Some(c) if c.delivery_ids.contains(delivery_id) && !others_queued => c,
            _ => {
                self.chains.remove(&key);
                return None;
            }
        };
        Some(match chain.kind {
            ContinuationKind::Compaction => compaction_continuation_prompt(),
            ContinuationKind::ProviderExit => provider_exit_continuation_prompt(),
            ContinuationKind::FinishCheck if chain.gap.is_some() => {
                finish_check_continuation_prompt(chain.gap.as_deref().unwrap_or(""), chain.shown.current, chain.shown.limit)
            }
            ContinuationKind::Plan if chain.plan.is_some() => {
                let plan = chain.plan.as_ref().expect("checked");
                plan_continuation_prompt(&open_steps(plan, &chain.earlier_steps), chain.shown.current, chain.shown.limit)
            }
            _ => next_step_continuation_prompt(chain.shown.current, chain.shown.limit),
        })
    }

    /// `cancel(agentId)` drops every lane of the agent; `cancel(agentId, taskId)` drops one lane.
    pub fn cancel(&mut self, agent_id: &str, task_id: Option<Option<&str>>) {
        match task_id {
            Some(task) => {
                self.chains.remove(&lane_key(agent_id, task));
            }
            None => {
                let prefix = format!("{agent_id}\u{0}");
                self.chains.retain(|key, _| key != agent_id && !key.starts_with(&prefix));
            }
        }
    }

    pub fn dispose(&mut self) {
        self.chains.clear();
    }
}
