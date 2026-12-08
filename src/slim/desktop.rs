//! `gglint slim claude-desktop` and `codex-desktop`: what an agent's desktop app sends before
//! your prompt.
//!
//! Each app runs its agent with tools and instructions of its own, so a run of the agent's
//! command doesn't send them. But the agent records what it sends in the session's log, so the
//! first request of the newest session the app started is rebuilt from that, as it was sent,
//! and nothing is run to get it. A run of the command, with only your settings, then tells
//! the app's MCP servers from yours.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::parts::{Breakdown, Kind};
use super::usage::{log_dir, recent_logs};
use super::{Agent, home};

/// How many of the newest session logs are looked in, as a log can be large.
const LOGS: usize = 50;

impl Agent {
    /// The app, as the report names it.
    pub fn app_name(self) -> &'static str {
        match self {
            Agent::Claude => "The Claude app",
            Agent::Codex => "The ChatGPT app",
        }
    }

    /// How a session the app started is marked in its log.
    fn app_marker(self) -> &'static str {
        match self {
            Agent::Claude => "\"entrypoint\":\"claude-desktop\"",
            Agent::Codex => "\"originator\":\"Codex Desktop\"",
        }
    }

    /// How a subagent's log is marked: a session writes one for each subagent it starts, with
    /// the app's marker too.
    fn subagent_marker(self) -> &'static str {
        match self {
            Agent::Claude => "\"isSidechain\":true",
            Agent::Codex => "\"thread_source\":\"subagent\"",
        }
    }
}

/// Whether the first lines of a log are those of a session `agent`'s app started, not of one
/// of its subagents.
fn from_app<'a>(agent: Agent, head: impl IntoIterator<Item = &'a str>) -> bool {
    let mut from_app = false;
    for line in head {
        if line.contains(agent.subagent_marker()) {
            return false;
        }
        from_app |= line.contains(agent.app_marker());
    }
    from_app
}

/// The first request of the newest session `agent`'s app started in `dir`, or anywhere if it
/// has none there, with the folder it was in.
pub fn latest_request(agent: Agent, dir: &Path) -> Result<(Value, PathBuf), String> {
    let here = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut logs = recent_logs(&log_dir(agent, &home()), 30);
    logs.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    let from_app: Vec<(PathBuf, PathBuf)> = logs
        .into_iter()
        .take(LOGS)
        .filter_map(|log| peek(agent, &log).map(|cwd| (log, cwd)))
        .collect();
    let (here_first, elsewhere): (Vec<_>, Vec<_>) = from_app.into_iter().partition(|(_, cwd)| *cwd == here);
    here_first
        .into_iter()
        .chain(elsewhere)
        .find_map(|(log, cwd)| {
            let text = std::fs::read_to_string(log).ok()?;
            Some((first_request(agent, &text)?, cwd))
        })
        .ok_or_else(|| {
            format!(
                "{} has no session to read: start one, send it a message, and run this again",
                agent.app_name()
            )
        })
}

/// The folder of the session in `log`, if `agent`'s app started it. Only the first lines are
/// read, where both are written.
fn peek(agent: Agent, log: &Path) -> Option<PathBuf> {
    let file = std::fs::File::open(log).ok()?;
    let head: Vec<String> = BufReader::new(file).lines().take(40).map_while(Result::ok).collect();
    if !from_app(agent, head.iter().map(String::as_str)) {
        return None;
    }
    head.iter()
        .filter(|line| line.contains("\"cwd\":"))
        .find_map(|line| find_cwd(&serde_json::from_str(line).ok()?).map(PathBuf::from))
}

/// The first `cwd` in a log entry: at its top for Claude Code, in its `payload` for Codex.
fn find_cwd(entry: &Value) -> Option<&str> {
    entry
        .get("cwd")
        .or_else(|| entry.get("payload").and_then(|p| p.get("cwd")))
        .and_then(Value::as_str)
}

/// The first request of the session in `log`, if `agent`'s app started it.
pub fn first_request(agent: Agent, log: &str) -> Option<Value> {
    if !from_app(agent, log.lines().take(40)) {
        return None;
    }
    match agent {
        Agent::Claude => claude_request(log),
        Agent::Codex => codex_request(log),
    }
}

/// Claude Code records the system prompt and tools once per change (`api-request-shape`), each
/// message once (`api-request-blob`), and each request as references to them (`api-request`).
fn claude_request(log: &str) -> Option<Value> {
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

/// Codex records each item of its input as a `response_item`, in order, then the model's
/// answer: the first request is every item before the model's first.
fn codex_request(log: &str) -> Option<Value> {
    let entries: Vec<Value> = log.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    let of_type = |kind: &'static str| {
        entries
            .iter()
            .filter(move |e| e.get("type").and_then(Value::as_str) == Some(kind))
            .filter_map(|e| e.get("payload"))
    };
    let input: Vec<Value> = of_type("response_item")
        .take_while(|item| {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
            let role = item.get("role").and_then(Value::as_str).unwrap_or("");
            role != "assistant" && kind != "reasoning" && !kind.contains("call")
        })
        .cloned()
        .collect();
    if input.is_empty() {
        return None;
    }
    let mut body = Map::new();
    if let Some(model) = of_type("turn_context").find_map(|c| c.get("model")) {
        body.insert("model".into(), model.clone());
    }
    body.insert("input".into(), json!(input));
    Some(Value::Object(body))
}

/// Counts the MCP servers in `app` that aren't in `yours`, a run of the agent's command with
/// only your settings, as the app's own. Your claude.ai connectors stay yours: the Claude app
/// names each by its id, and the run, not signed in to claude.ai, doesn't start them.
pub fn move_app_servers(app: &mut Breakdown, yours: &Breakdown) {
    let is_yours =
        |name: &str| is_connector_id(name) || yours.items.iter().any(|i| i.kind == Kind::Mcp && i.name == name);
    let chars: usize = app
        .items
        .iter()
        .filter(|i| i.kind == Kind::Mcp && !is_yours(&i.name))
        .map(|i| i.chars)
        .sum();
    app.items.retain(|i| i.kind != Kind::Mcp || is_yours(&i.name));
    app.move_chars(Kind::Mcp, Kind::AgentTools, chars);
}

/// A claude.ai connector's name in the Claude app: an id such as
/// `1a59c906-04da-521d-bda7-7f71b9f9e01c`.
fn is_connector_id(name: &str) -> bool {
    let groups: Vec<&str> = name.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|g| g.chars().all(|c| c.is_ascii_hexdigit()))
}
