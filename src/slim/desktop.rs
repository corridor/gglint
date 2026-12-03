//! `gglint slim claude-desktop`: what the Claude app's Code tab sends before your prompt.
//!
//! The app runs Claude Code with tools and instructions of its own, which it serves itself, so
//! running Claude Code alone doesn't send them. But Claude Code records every request it sends
//! in the session's log: the system prompt and tools once per change (`api-request-shape`), each
//! message once (`api-request-blob`), and each request as references to those (`api-request`).
//! The first request of the newest app session is rebuilt from them, exactly as it was sent.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::parts::{Breakdown, Kind};
use super::usage::log_dir;
use super::{Agent, home};

/// The first request of the newest Claude app session in `dir`, or anywhere if `dir` has none,
/// with the folder it was in. Only the newest logs are read, as a log can be large.
pub fn latest_request(dir: &Path) -> Result<(Value, PathBuf), String> {
    let logs = log_dir(Agent::Claude, &home());
    let here = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let folder = logs.join(project_folder(&here));
    let mut elsewhere: Vec<_> = std::fs::read_dir(&logs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && *p != folder)
        .flat_map(|p| logs_newest_first(&p))
        .collect();
    elsewhere.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
    let mut candidates = logs_newest_first(&folder)
        .into_iter()
        .take(20)
        .chain(elsewhere.into_iter().take(20));
    candidates.find_map(|(log, _)| request_in(&log)).ok_or_else(|| {
        "no Claude app session to measure: start one in the Claude app's Code tab, send it a \
         message, and run this again (it needs Claude Code 2.1.308 or later, which the app \
         updates on its own)"
            .to_string()
    })
}

/// Claude Code's folder name for a project: its path with every other character than a
/// letter or digit made `-`.
pub fn project_folder(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn logs_newest_first(folder: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut logs: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| {
            let time = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            Some((p, time))
        })
        .collect();
    logs.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
    logs
}

/// The first request of the session in `log`, if the Claude app sent it, and its folder.
fn request_in(log: &Path) -> Option<(Value, PathBuf)> {
    let text = std::fs::read_to_string(log).ok()?;
    let request = first_request(&text)?;
    let cwd = text
        .lines()
        .find(|line| line.contains("\"cwd\":"))
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|entry| entry.get("cwd").and_then(Value::as_str).map(PathBuf::from))?;
    Some((request, cwd))
}

/// The first request a session log records, if the Claude app sent it.
pub fn first_request(log: &str) -> Option<Value> {
    let from_app = log
        .lines()
        .find(|line| line.contains("\"entrypoint\":"))
        .is_some_and(|line| line.contains("\"entrypoint\":\"claude-desktop\""));
    if !from_app {
        return None;
    }
    let entries: Vec<Value> = log
        .lines()
        .filter(|line| line.contains("\"type\":\"api-request"))
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let field = |entry: &Value, key: &str| entry.get(key).and_then(Value::as_str).map(str::to_string);
    let of_type = |kind: &'static str| {
        entries
            .iter()
            .filter(move |e| field(e, "type").as_deref() == Some(kind))
    };
    let request = of_type("api-request").next()?;
    if request.get("keep").and_then(Value::as_u64).unwrap_or(0) != 0 {
        return None;
    }
    let shape_hash = field(request, "shapeHash")?;
    let shape = of_type("api-request-shape")
        .find(|s| field(s, "shapeHash").as_deref() == Some(&shape_hash))?
        .get("shape")?;
    let messages = request
        .get("tail")?
        .as_array()?
        .iter()
        .map(|hash| {
            let blob = of_type("api-request-blob").find(|b| b.get("hash") == Some(hash))?;
            blob.get("message").cloned()
        })
        .collect::<Option<Vec<Value>>>()?;
    let mut body = Map::new();
    if let Some(Value::Object(params)) = request.get("params") {
        body.extend(params.clone());
    }
    if let Value::Object(shape) = shape {
        body.extend(shape.clone());
    }
    body.insert("messages".into(), json!(messages));
    Some(Value::Object(body))
}

/// The MCP servers in a request that the Claude app serves itself, such as its browser and
/// its own `ccd_` tools, moved from yours into what it adds. Yours are those your Claude Code
/// settings start (`~/.claude.json` and the project's `.mcp.json`), your plugins' (named
/// `plugin_…`) and your claude.ai connectors (named by an id in the app).
pub fn move_app_servers(breakdown: &mut Breakdown, project: &Path) {
    let configured = configured_servers(project);
    let yours = |name: &str| {
        configured.iter().any(|c| c == name)
            || name.starts_with("plugin_")
            || name.starts_with("claude_ai_")
            || is_id(name)
    };
    let app: usize = breakdown
        .items
        .iter()
        .filter(|i| i.kind == Kind::Mcp && !yours(&i.name))
        .map(|i| i.chars)
        .sum();
    breakdown.items.retain(|i| i.kind != Kind::Mcp || yours(&i.name));
    breakdown.move_chars(Kind::Mcp, Kind::AgentTools, app);
}

/// The MCP servers your Claude Code settings name for `project`.
fn configured_servers(project: &Path) -> Vec<String> {
    let read = |path: PathBuf| -> Value {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null)
    };
    let names = |value: Option<&Value>| -> Vec<String> {
        value
            .and_then(Value::as_object)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default()
    };
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let user = read(match &config_dir {
        Some(dir) => dir.join(".claude.json"),
        None => home().join(".claude.json"),
    });
    let mut found = names(user.get("mcpServers"));
    found.extend(names(
        user.get("projects")
            .and_then(|p| p.get(project.to_string_lossy().as_ref()))
            .and_then(|p| p.get("mcpServers")),
    ));
    found.extend(names(read(project.join(".mcp.json")).get("mcpServers")));
    found
}

/// A claude.ai connector's name in the app: an id such as `1a59c906-04da-521d-bda7-7f71b9f9e01c`.
fn is_id(name: &str) -> bool {
    let groups: Vec<&str> = name.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|g| g.chars().all(|c| c.is_ascii_hexdigit()))
}
