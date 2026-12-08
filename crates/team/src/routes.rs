//! Route shape checks from `current.ts` (`isConversationRoute` and friends) and the route table of
//! the groups this crate serves. The path is read like `new URL(path, "http://codebot.invalid").pathname`.

use url::Url;

fn pathname(path: &str) -> Option<String> {
    let base = Url::parse("http://codebot.invalid").ok()?;
    base.join(path).ok().map(|url| url.path().to_string())
}

/// `^/v1/agents/<one segment>/<tail>$`
fn agent_tail(pathname: &str, tails: &[&str]) -> bool {
    let Some(rest) = pathname.strip_prefix("/v1/agents/") else { return false };
    let Some((id, tail)) = rest.split_once('/') else { return false };
    !id.is_empty() && !id.contains('/') && tails.contains(&tail)
}

fn check(method: &str, expected: &str, path: &str, test: impl Fn(&str) -> bool) -> bool {
    method == expected && pathname(path).is_some_and(|p| test(&p))
}

pub fn is_conversation_unread_route(method: &str, path: &str) -> bool {
    check(method, "POST", path, |p| agent_tail(p, &["conversation/unread"]))
}
pub fn is_queue_snapshot_route(method: &str, path: &str) -> bool {
    check(method, "GET", path, |p| agent_tail(p, &["queue"]))
}
pub fn is_conversation_route(method: &str, path: &str) -> bool {
    check(method, "GET", path, |p| agent_tail(p, &["conversation", "conversation-page"]))
}
pub fn is_agent_profile_route(method: &str, path: &str) -> bool {
    check(method, "POST", path, |p| p == "/v1/agents/profile/generate" || p == "/v1/agents/profile/save")
}
pub fn is_agent_analytics_route(method: &str, path: &str) -> bool {
    check(method, "GET", path, |p| agent_tail(p, &["analytics"]))
}
pub fn is_host_analytics_route(method: &str, path: &str) -> bool {
    check(method, "GET", path, |p| p == "/v1/analytics")
}
pub fn is_agent_create_route(method: &str, path: &str) -> bool {
    check(method, "POST", path, |p| p == "/v1/agents")
}
pub fn is_agent_message_route(method: &str, path: &str) -> bool {
    check(method, "POST", path, |p| agent_tail(p, &["messages"]))
}

/// `SERVER_AUDIT_ROUTES.read`.
pub const SERVER_AUDIT_READ: &str = "/v1/admin/host/audit";
/// `SERVER_AUDIT_CAPABILITY`.
pub const SERVER_AUDIT_CAPABILITY: &str = "server-audit-v1";
