//! Which skills and MCP servers you've used lately, from the agent's own session logs:
//! Codex's in `~/.codex/sessions/`, Claude Code's in `~/.claude/projects/`. Only the lines
//! where the agent called a tool are read, so the skills list each session starts with
//! doesn't count as a use. Nothing leaves the machine.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use memchr::memmem;

use super::Agent;
use super::parts::Item;

/// Where the agent keeps its session logs.
pub fn log_dir(agent: Agent, home: &Path) -> PathBuf {
    match agent {
        Agent::Codex => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"))
            .join("sessions"),
        Agent::Claude => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"))
            .join("projects"),
    }
}

/// The session logs changed in the last `days` days.
pub(crate) fn recent_logs(dir: &Path, days: u64) -> Vec<PathBuf> {
    logs_changed_since(dir, SystemTime::now() - Duration::from_secs(days * 86_400))
}

/// The session logs under `dir` changed at `since` or later.
pub(crate) fn logs_changed_since(dir: &Path, since: SystemTime) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "jsonl") && meta.modified().is_ok_and(|m| m >= since) {
                found.push(path);
            }
        }
    }
    found
}

/// Whether a log line is the agent calling a tool, rather than text or a tool's output.
pub(crate) fn is_call(agent: Agent, line: &[u8]) -> bool {
    let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
    match agent {
        Agent::Codex => {
            has("\"type\":\"custom_tool_call\"")
                || has("\"type\":\"function_call\"")
                || has("\"type\":\"local_shell_call\"")
                || has("\"type\":\"mcp_tool_call")
        }
        Agent::Claude => has("\"type\":\"tool_use\""),
    }
}

/// The sessions and the number of them each item was used in.
pub struct Usage {
    pub sessions: usize,
    /// In the order of the items given.
    pub used_in: Vec<usize>,
}

pub fn count(agent: Agent, home: &Path, items: &[Item], days: u64) -> Usage {
    count_in(agent, &log_dir(agent, home), items, days)
}

/// `count`, reading the session logs in `dir`.
pub fn count_in(agent: Agent, dir: &Path, items: &[Item], days: u64) -> Usage {
    let logs = recent_logs(dir, days);
    let finders: Vec<Option<memmem::Finder>> = items
        .iter()
        .map(|item| (!item.needle.is_empty()).then(|| memmem::Finder::new(item.needle.as_bytes())))
        .collect();
    let mut used_in = vec![0; items.len()];
    for log in &logs {
        let Ok(bytes) = std::fs::read(log) else { continue };
        let mut seen = vec![false; items.len()];
        for line in bytes.split(|&b| b == b'\n') {
            if !is_call(agent, line) {
                continue;
            }
            for (index, finder) in finders.iter().enumerate() {
                if !seen[index] && finder.as_ref().is_some_and(|f| f.find(line).is_some()) {
                    seen[index] = true;
                }
            }
        }
        for (index, was) in seen.into_iter().enumerate() {
            used_in[index] += usize::from(was);
        }
    }
    Usage {
        sessions: logs.len(),
        used_in,
    }
}

/// The skills list in your latest Claude Code session, as the app sent it: Claude Code records
/// it in the session's log as an `attachment`. The desktop app adds skills of its own, so this
/// is the list it really sends, which a run of Claude Code alone doesn't have.
pub fn latest_claude_skills(home: &Path) -> Option<String> {
    let mut logs = recent_logs(&log_dir(Agent::Claude, home), 30);
    logs.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    for log in logs.iter().take(20) {
        let Ok(bytes) = std::fs::read(log) else { continue };
        let found = bytes.split(|&b| b == b'\n').rev().find_map(|line| {
            if memmem::find(line, b"The following skills are available").is_none()
                || memmem::find(line, b"\"type\":\"attachment\"").is_none()
            {
                return None;
            }
            let entry: serde_json::Value = serde_json::from_slice(line).ok()?;
            // A later list in a session holds only the skills added since.
            if entry.pointer("/attachment/isInitial") == Some(&serde_json::Value::Bool(false)) {
                return None;
            }
            entry
                .get("rendered")?
                .as_array()?
                .iter()
                .filter_map(|r| r.get("content")?.as_str())
                .find(|text| text.contains("The following skills are available"))
                .map(str::to_string)
        });
        if found.is_some() {
            return found;
        }
    }
    None
}
