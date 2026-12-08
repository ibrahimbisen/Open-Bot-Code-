//! The capability registry and the per-version capability sets (`team-protocol/current.ts`,
//! `capability-limits.ts`, `v1.ts` .. `v9.ts`). The registry is data recorded from the TypeScript
//! code (`data/capability-registry.json`, written by `tests/ts/record-team.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde::Deserialize;

pub const TEAM_PROTOCOL_V1: u32 = 1;
pub const TEAM_PROTOCOL_V2: u32 = 2;
pub const TEAM_PROTOCOL_V3: u32 = 3;
pub const TEAM_PROTOCOL_V4: u32 = 4;
pub const TEAM_PROTOCOL_V5: u32 = 5;
pub const TEAM_PROTOCOL_V6: u32 = 6;
pub const TEAM_PROTOCOL_V7: u32 = 7;
pub const TEAM_PROTOCOL_V8: u32 = 8;
pub const TEAM_PROTOCOL_V9: u32 = 9;
pub const TEAM_PROTOCOL_V10: u32 = 10;
/// Every protocol version this host code knows, oldest first.
pub const TEAM_PROTOCOL_VERSIONS: [u32; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];

pub const TEAM_PROTOCOL_VERSION_HEADER: &str = "CodeBot-Protocol-Version";
pub const TEAM_APP_VERSION_HEADER: &str = "CodeBot-App-Version";
pub const TEAM_CAPABILITIES_HEADER: &str = "CodeBot-Capabilities";
pub const TEAM_ABSENT_CAPABILITIES_HEADER: &str = "CodeBot-Absent-Capabilities";
pub const TEAM_PROTOCOL_V1_WEBSOCKET: &str = "codebot-team-v1";
pub const TEAM_LONG_CAPABILITY_LISTS_CAPABILITY: &str = "long-capability-lists-v1";
pub const TEAM_CAPABILITY_BASELINE_CAPABILITY: &str = "capability-baseline-v1";

#[derive(Debug, Clone, Deserialize)]
pub struct Placement {
    pub name: String,
    /// The first protocol version that carries the capability (1, 7, 8, 9 or 10).
    pub since: u32,
    pub bootstrap: bool,
}

#[derive(Debug, Deserialize)]
struct Data {
    registry: Vec<Placement>,
    limits: HashMap<String, usize>,
    constants: HashMap<String, Vec<String>>,
}

pub struct Registry {
    pub placements: Vec<Placement>,
    since: HashMap<String, u32>,
    names: HashSet<String>,
    limits: Vec<(u32, usize)>,
    constants: HashMap<String, Vec<String>>,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let data: Data = serde_json::from_str(include_str!("../data/capability-registry.json"))
        .expect("data/capability-registry.json is valid");
    let mut limits: Vec<(u32, usize)> =
        data.limits.iter().map(|(version, limit)| (version.parse().expect("version number"), *limit)).collect();
    limits.sort();
    Registry {
        since: data.registry.iter().map(|p| (p.name.clone(), p.since)).collect(),
        names: data.registry.iter().map(|p| p.name.clone()).collect(),
        placements: data.registry,
        limits,
        constants: data.constants,
    }
});

pub fn registry() -> &'static Registry {
    &REGISTRY
}

impl Registry {
    /// `TEAM_PROTOCOL_Vn_CAPABILITIES`, the fixed lists of the older versions (n = 1, 3..9; v2 has none).
    pub fn version_constant(&self, version: u32) -> Option<&[String]> {
        self.constants.get(&format!("v{version}")).map(Vec::as_slice)
    }

    /// `TEAM_CURRENT_CAPABILITIES`.
    pub fn current(&self) -> Vec<String> {
        self.placements.iter().map(|p| p.name.clone()).collect()
    }

    pub fn is_current(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// The protocol version that introduced a capability; unknown names count as version 1.
    pub fn since(&self, name: &str) -> u32 {
        self.since.get(name).copied().unwrap_or(1)
    }

    fn where_(&self, test: impl Fn(&Placement) -> bool) -> Vec<String> {
        self.placements.iter().filter(|p| test(p)).map(|p| p.name.clone()).collect()
    }

    /// `TEAM_BOOTSTRAP_CAPABILITIES`.
    pub fn bootstrap(&self) -> Vec<String> {
        self.where_(|p| p.bootstrap)
    }

    /// `TEAM_PROTOCOL_V10_BASELINE_CAPABILITIES` (everything since v9 or older).
    pub fn v10_baseline(&self) -> Vec<String> {
        self.where_(|p| p.since <= 9)
    }

    /// `teamCapabilitiesForProtocol`.
    pub fn for_protocol(&self, protocol: Option<i64>) -> Vec<String> {
        match protocol {
            None => self.bootstrap(),
            Some(p) if p < 7 => self.bootstrap(),
            Some(p) if p >= 10 => self.current(),
            Some(9) => self.v10_baseline(),
            Some(8) => self.where_(|p| p.since <= 8),
            Some(_) => self.where_(|p| p.since <= 7),
        }
    }

    /// `teamCapabilitiesVisibleToProtocol`.
    pub fn visible_to_protocol(&self, capabilities: &[String], protocol: i64) -> Vec<String> {
        let newest = if protocol >= 10 {
            10
        } else if protocol >= 9 {
            9
        } else {
            8
        };
        capabilities.iter().filter(|c| self.since(c) <= newest).cloned().collect()
    }

    /// `legacyTeamCapabilities`.
    pub fn legacy(&self, capabilities: &[String]) -> Vec<String> {
        capabilities.iter().filter(|c| self.since(c) == 1).cloned().collect()
    }

    /// `teamProtocolCapabilityLimit`: how many capabilities one list may hold at a protocol version.
    pub fn capability_limit(&self, protocol: Option<i64>) -> usize {
        let mut limit = self.limit_of(1);
        let Some(protocol) = protocol else { return limit };
        for (version, value) in &self.limits {
            if protocol >= i64::from(*version) {
                limit = *value;
            }
        }
        limit
    }

    /// `TEAM_PROTOCOL_CAPABILITY_LIMITS[version]`.
    pub fn limit_of(&self, version: u32) -> usize {
        self.limits.iter().find(|(v, _)| *v == version).map_or(64, |(_, limit)| *limit)
    }
}

/// A capability name: lower case words joined by single dashes, 1 to 64 characters.
pub fn is_capability_name(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 {
        return false;
    }
    let mut segments = value.split('-');
    let Some(first) = segments.next() else { return false };
    let mut chars = first.bytes();
    let first_ok = chars.next().is_some_and(|b| b.is_ascii_lowercase())
        && chars.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    first_ok && segments.all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}
