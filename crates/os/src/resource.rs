//! Resource monitor: process listing and provider-tree accounting.
//!
//! Ports `parsePsOutput` and `providerTrees` from src/main/resource-summary.ts (same maths, so the daily summary
//! stays comparable) and adds a cross-platform lister (`sysinfo`) that also works on Windows, where the TS code has
//! no provider tree (`providerTreeSupported = process.platform !== "win32"`).
//! Electron-only parts stay in the shell: `app.getAppMetrics()` groups (renderer/GPU/utility), window JS heap via
//! CDP, event-loop delay, render-process-gone events.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsProcess {
    pub pid: u32,
    pub ppid: u32,
    pub rss_kb: u64,
    pub cpu_seconds: f64,
    pub command: String,
}

fn parse_cpu_time(text: &str) -> Option<f64> {
    let (days, clock) = match text.split_once('-') {
        Some((days, clock)) => (days, clock),
        None => ("0", text),
    };
    let parts: Vec<&str> = clock.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut seconds = 0.0;
    for part in parts {
        if part.is_empty() {
            return None;
        }
        let value: f64 = part.parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        seconds = seconds * 60.0 + value;
    }
    let day_count: u32 = days.parse().ok()?;
    Some(f64::from(day_count) * 86_400.0 + seconds)
}

/// Same grammar as the TS regex `^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s+(.+?)\s*$` on `ps -A -o pid=,ppid=,rss=,time=,comm=`.
pub fn parse_ps_output(text: &str) -> Vec<OsProcess> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut rest = line.trim_start();
        let mut fields = [""; 4];
        let mut ok = true;
        for slot in &mut fields {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if end == 0 {
                ok = false;
                break;
            }
            *slot = &rest[..end];
            rest = rest[end..].trim_start();
        }
        let command = rest.trim_end();
        if !ok || command.is_empty() {
            continue;
        }
        let digits = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
        if !(digits(fields[0]) && digits(fields[1]) && digits(fields[2])) {
            continue;
        }
        let Some(cpu_seconds) = parse_cpu_time(fields[3]) else { continue };
        let (Ok(pid), Ok(ppid), Ok(rss_kb)) = (fields[0].parse(), fields[1].parse(), fields[2].parse()) else { continue };
        out.push(OsProcess { pid, ppid, rss_kb, cpu_seconds, command: command.to_string() });
    }
    out
}

pub const PROVIDER_EXECUTABLES: [(&str, &str); 4] =
    [("claude", "claude"), ("codex", "codex"), ("opencode", "opencode"), ("grok", "grok")];

fn executable_provider(command: &str) -> Option<&'static str> {
    let name = command.rsplit(['/', '\\']).next()?.to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    PROVIDER_EXECUTABLES.iter().find(|(key, _)| *key == name).map(|(_, provider)| *provider)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTreeUsage {
    pub provider: String,
    pub rss_mb: f64,
    pub cpu_pct: Option<f64>,
    pub process_count: u32,
}

pub struct ProviderTreeInput<'a> {
    pub processes: &'a [OsProcess],
    pub root_pid: u32,
    pub excluded_pids: &'a HashSet<u32>,
    /// pid -> provider id for processes the app launched itself (provider-processes.ts registry).
    pub registry: &'a HashMap<u32, String>,
    pub previous_cpu_seconds: Option<&'a HashMap<u32, f64>>,
    pub elapsed_seconds: f64,
}

pub struct ProviderTreeResult {
    pub usage: Vec<ProviderTreeUsage>,
    pub cpu_seconds: HashMap<u32, f64>,
}

pub fn provider_trees(input: &ProviderTreeInput) -> ProviderTreeResult {
    let mut children: HashMap<u32, Vec<&OsProcess>> = HashMap::new();
    for process in input.processes {
        children.entry(process.ppid).or_default().push(process);
    }
    // Insertion-ordered like the JS Map.
    let mut order: Vec<String> = Vec::new();
    let mut totals: HashMap<String, (u64, f64, u32)> = HashMap::new();
    let mut cpu_seconds = HashMap::new();
    let mut stack: Vec<(&OsProcess, Option<String>)> =
        children.get(&input.root_pid).into_iter().flatten().map(|process| (*process, None)).collect();
    let mut visited = HashSet::new();
    while let Some((process, inherited)) = stack.pop() {
        if visited.contains(&process.pid) || input.excluded_pids.contains(&process.pid) {
            continue;
        }
        visited.insert(process.pid);
        let provider = input
            .registry
            .get(&process.pid)
            .cloned()
            .or(inherited)
            .or_else(|| executable_provider(&process.command).map(str::to_string));
        let key = provider.clone().unwrap_or_else(|| "other".to_string());
        let previous = input.previous_cpu_seconds.and_then(|map| map.get(&process.pid)).copied();
        let used = (process.cpu_seconds - previous.unwrap_or(0.0)).max(0.0);
        if !totals.contains_key(&key) {
            order.push(key.clone());
        }
        let total = totals.entry(key).or_insert((0, 0.0, 0));
        total.0 += process.rss_kb;
        total.1 += used;
        total.2 += 1;
        cpu_seconds.insert(process.pid, process.cpu_seconds);
        for child in children.get(&process.pid).into_iter().flatten() {
            stack.push((child, provider.clone()));
        }
    }
    let measured = input.previous_cpu_seconds.is_some() && input.elapsed_seconds > 0.0;
    let usage = order
        .into_iter()
        .map(|provider| {
            let (rss_kb, cpu, count) = totals[&provider];
            ProviderTreeUsage {
                provider,
                rss_mb: rss_kb as f64 / 1024.0,
                cpu_pct: measured.then(|| cpu / input.elapsed_seconds * 100.0),
                process_count: count,
            }
        })
        .collect();
    ProviderTreeResult { usage, cpu_seconds }
}

/// Cross-platform process list. CPU seconds are cumulative CPU time (sysinfo `accumulated_cpu_time`).
pub fn list_processes() -> Vec<OsProcess> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::everything());
    system
        .processes()
        .values()
        .map(|process| OsProcess {
            pid: process.pid().as_u32(),
            ppid: process.parent().map(|pid| pid.as_u32()).unwrap_or(0),
            rss_kb: process.memory() / 1024,
            cpu_seconds: process.accumulated_cpu_time() as f64 / 1000.0,
            command: process.name().to_string_lossy().into_owned(),
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMemory {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub cpu_count: usize,
}

pub fn system_memory() -> SystemMemory {
    use sysinfo::System;
    let mut system = System::new();
    system.refresh_memory();
    system.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
    SystemMemory { total_bytes: system.total_memory(), available_bytes: system.available_memory(), cpu_count: system.cpus().len() }
}

/// Device class buckets, port of `deviceClass` in resource-summary.ts.
pub fn device_class(total_memory_bytes: u64, cpu_count: usize, arch: &str, server: bool) -> serde_json::Value {
    let gb = total_memory_bytes as f64 / 1024f64.powi(3);
    let ram = if gb <= 8.5 { "le8" } else if gb <= 16.5 { "16" } else if gb <= 32.5 { "32" } else if gb <= 64.5 { "64" } else { "gt64" };
    let cpu = if cpu_count <= 4 { "le4" } else if cpu_count <= 8 { "le8" } else if cpu_count <= 12 { "le12" } else if cpu_count <= 16 { "le16" } else { "gt16" };
    let arch = if arch == "arm64" || arch == "x64" { arch } else { "other" };
    serde_json::json!({ "ramClass": ram, "cpuClass": cpu, "arch": arch, "hostKind": if server { "server" } else { "desktop" } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_time_grammar() {
        assert_eq!(parse_cpu_time("0:01.50"), Some(1.5));
        assert_eq!(parse_cpu_time("1:02:03"), Some(3723.0));
        assert_eq!(parse_cpu_time("2-00:00:10"), Some(172_810.0));
        assert_eq!(parse_cpu_time("1:"), None);
        assert_eq!(parse_cpu_time("1:2:3:4"), None);
        assert_eq!(parse_cpu_time("x"), None);
    }

    #[test]
    fn current_process_is_listed() {
        let own = std::process::id();
        let processes = list_processes();
        assert!(processes.iter().any(|process| process.pid == own && process.rss_kb > 0));
    }

    #[test]
    fn memory_is_reported() {
        let memory = system_memory();
        assert!(memory.total_bytes > 0 && memory.cpu_count > 0);
    }
}
