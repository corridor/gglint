//! Splits a request an agent sends into its parts: what the agent itself adds (its system
//! prompt, its tools, the environment), what your setup adds (skills, MCP servers, rules
//! files), and the prompt you typed. Sizes are in characters of text, as the model reads it.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// The skills listed on every request, so the agent knows it can use them.
    Skills,
    /// Your MCP servers' tools.
    Mcp,
    /// `AGENTS.md`, `CLAUDE.md` and other instruction files.
    Rules,
    /// The agent's own instructions.
    AgentPrompt,
    /// The agent's built-in tools.
    AgentTools,
    /// Where you are, the date, the sandbox: added by the agent.
    Environment,
    /// Earlier turns.
    History,
    /// What you typed.
    Prompt,
    /// Model settings and metadata.
    Settings,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Skills => "Skills list",
            Kind::Mcp => "MCP tools",
            Kind::Rules => "Rules files",
            Kind::AgentPrompt => "system prompt",
            Kind::AgentTools => "built-in tools",
            Kind::Environment => "Environment",
            Kind::History => "Earlier conversation",
            Kind::Prompt => "Your prompt",
            Kind::Settings => "Settings and metadata",
        }
    }

    /// Whether your setup decides how big this is.
    pub fn yours(self) -> bool {
        matches!(self, Kind::Skills | Kind::Mcp | Kind::Rules)
    }

    /// The order parts are drawn in: yours first, then the agent's, then your prompt.
    pub const ORDER: [Kind; 9] = [
        Kind::Skills,
        Kind::Mcp,
        Kind::Rules,
        Kind::AgentPrompt,
        Kind::AgentTools,
        Kind::Environment,
        Kind::Settings,
        Kind::History,
        Kind::Prompt,
    ];
}

/// One thing in a part: a skill, an MCP server, a rules file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    /// What it comes from: a plugin, a folder.
    pub group: String,
    /// How to recognise it being used in a session log.
    pub needle: String,
    /// The skill's `SKILL.md`, where the request names it.
    pub path: Option<String>,
    pub chars: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Breakdown {
    /// Characters in each kind.
    pub sizes: Vec<(Kind, usize)>,
    pub items: Vec<Item>,
}

impl Breakdown {
    fn add(&mut self, kind: Kind, chars: usize) {
        match self.sizes.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += chars,
            None => self.sizes.push((kind, chars)),
        }
    }

    pub fn size(&self, kind: Kind) -> usize {
        self.sizes.iter().find(|(k, _)| *k == kind).map_or(0, |(_, n)| *n)
    }

    pub fn total(&self) -> usize {
        self.sizes.iter().map(|(_, n)| n).sum()
    }

    /// This breakdown without `items`.
    pub fn without(&self, items: &[&Item]) -> Breakdown {
        let mut out = self.clone();
        for item in items {
            if let Some(at) = out.items.iter().position(|i| i == *item) {
                out.items.remove(at);
                if let Some((_, n)) = out.sizes.iter_mut().find(|(k, _)| *k == item.kind) {
                    *n = n.saturating_sub(item.chars);
                }
            }
        }
        out
    }

    /// Counts `chars` of `from` as `to` instead.
    pub fn move_chars(&mut self, from: Kind, to: Kind, chars: usize) {
        if let Some((_, n)) = self.sizes.iter_mut().find(|(k, _)| *k == from) {
            *n = n.saturating_sub(chars);
        }
        self.sizes.retain(|(_, n)| *n > 0);
        if chars > 0 {
            self.add(to, chars);
        }
    }

    /// Puts the skills listed in `text` in place of the ones measured: the desktop app adds
    /// skills of its own, which its session history records but a measured run doesn't have.
    pub fn replace_skills(&mut self, text: &str) {
        let Some((_, list, _)) = skill_list(text) else { return };
        self.sizes.retain(|(k, _)| *k != Kind::Skills);
        self.items.retain(|i| i.kind != Kind::Skills);
        skills(self, list);
    }
}

/// The text in a Claude Code request that holds its skills list.
pub fn skills_text(body: &Value) -> Option<String> {
    body.get("messages")?
        .as_array()?
        .iter()
        .flat_map(blocks)
        .map(|block| text_of(&block))
        .find(|text| skill_list(text).is_some())
}

/// `text`, a Claude Code skills list, without the skills in `names`: what it lists once
/// they're turned off.
pub fn without_skills(text: &str, names: &[&str]) -> String {
    text.split_inclusive('\n')
        .filter(|line| {
            let name = line
                .trim()
                .strip_prefix("- ")
                .and_then(|entry| entry.split_once(": "))
                .map(|(name, _)| name);
            !name.is_some_and(|name| names.contains(&name))
        })
        .collect()
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(text_of).collect::<Vec<_>>().join("\n"),
        Value::Object(map) => match (map.get("text"), map.get("content")) {
            (Some(Value::String(s)), _) => s.clone(),
            (_, Some(content)) => text_of(content),
            _ => value.to_string(),
        },
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn len(text: &str) -> usize {
    text.chars().count()
}

pub fn split(body: &Value) -> Breakdown {
    let mut out = Breakdown::default();
    let mut used: Vec<&str> = Vec::new();
    if let Some(instructions) = body.get("instructions") {
        used.push("instructions");
        out.add(Kind::AgentPrompt, len(&text_of(instructions)));
    }
    if let Some(system) = body.get("system") {
        used.push("system");
        let blocks = match system {
            Value::Array(blocks) => blocks.clone(),
            other => vec![other.clone()],
        };
        for block in blocks {
            let text = text_of(&block);
            context(&mut out, &text, Kind::AgentPrompt);
        }
    }
    if let Some(Value::Array(tools)) = body.get("tools") {
        used.push("tools");
        tool_list(&mut out, tools);
    }
    let items = body
        .get("messages")
        .or_else(|| body.get("input"))
        .and_then(Value::as_array);
    if let Some(items) = items {
        used.push("messages");
        used.push("input");
        let last_user = items
            .iter()
            .rposition(|m| m.get("role").and_then(Value::as_str) == Some("user"));
        for (index, item) in items.iter().enumerate() {
            let role = item.get("role").and_then(Value::as_str).unwrap_or("");
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
            if let Some(Value::Array(tools)) = item.get("tools") {
                tool_list(&mut out, tools);
                continue;
            }
            match role {
                "developer" | "system" => {
                    for block in blocks(item) {
                        context(&mut out, &text_of(&block), Kind::AgentPrompt);
                    }
                }
                "user" => {
                    for block in blocks(item) {
                        let text = text_of(&block);
                        let typed = block
                            .get("type")
                            .and_then(Value::as_str)
                            .is_none_or(|t| t.contains("text"));
                        if Some(index) == last_user && typed && !is_context(&text) {
                            out.add(Kind::Prompt, len(&text));
                        } else if is_context(&text) || Some(index) == last_user {
                            context(&mut out, &text, Kind::Environment);
                        } else {
                            out.add(Kind::History, len(&text));
                        }
                    }
                }
                // Items with no role are the agent's bookkeeping, such as Codex's
                // `configuration_update`; earlier turns have a role or a call type.
                "" if !kind.contains("call") && kind != "reasoning" => out.add(Kind::Settings, len(&item.to_string())),
                _ => out.add(Kind::History, len(&text_of(item))),
            }
        }
    }
    if let Value::Object(map) = body {
        let rest: serde_json::Map<String, Value> = map
            .iter()
            .filter(|(k, _)| !used.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !rest.is_empty() {
            out.add(Kind::Settings, len(&Value::Object(rest).to_string()));
        }
    }
    out
}

fn blocks(item: &Value) -> Vec<Value> {
    match item.get("content") {
        Some(Value::Array(blocks)) => blocks.clone(),
        Some(other) => vec![other.clone()],
        None => vec![item.clone()],
    }
}

fn is_context(text: &str) -> bool {
    let start = text.trim_start();
    [
        "<system-reminder>",
        "# AGENTS.md",
        "<environment_context>",
        "<INSTRUCTIONS>",
        "<user_instructions>",
        "<skills",
        "<permissions",
        "<tools>",
    ]
    .iter()
    .any(|tag| start.starts_with(tag))
}

/// A block of text an agent adds: rules files, a skills list, a list of MCP tools, or
/// `otherwise`. A Claude Code reminder can hold several.
fn context(out: &mut Breakdown, text: &str, otherwise: Kind) {
    let start = text.trim_start();
    // Claude Code lists skills inside a longer block: only the list is the skills'.
    if !start.starts_with("<skills_instructions>")
        && let Some((before, list, after)) = skill_list(text)
    {
        context(out, before, otherwise);
        skills(out, list);
        if !after.trim().is_empty() {
            context(out, after, otherwise);
        }
        return;
    }
    if start.starts_with("<skills_instructions>") {
        skills(out, text);
    } else if start.starts_with("# AGENTS.md instructions") {
        let name = start
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("# AGENTS.md instructions for "))
            .map_or("AGENTS.md".to_string(), |dir| format!("{dir}/AGENTS.md"));
        rules(out, name, len(text));
    } else if start.starts_with("<tools>") {
        deferred_tools(out, text);
    } else if let Some(name) = claude_md(text) {
        rules(out, name, len(text));
    } else {
        out.add(otherwise, len(text));
    }
}

/// Claude Code's list of skills in a block of text: `The following skills are available...`,
/// then one `- name: description` line each. Returns the text before, the list, and after.
fn skill_list(text: &str) -> Option<(&str, &str, &str)> {
    let start = text.find("The following skills are available")?;
    let mut end = start + text[start..].find('\n').map_or(text.len() - start, |n| n + 1);
    for line in text[end..].split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("- ") {
            end += line.len();
        } else {
            break;
        }
    }
    Some((&text[..start], &text[start..end], &text[end..]))
}

/// Claude Code puts each instruction file in a reminder: `Contents of /path/CLAUDE.md (...)`.
fn claude_md(text: &str) -> Option<String> {
    let at = text.find("Contents of ")?;
    let rest = &text[at + "Contents of ".len()..];
    let path = rest.split([' ', ':', '\n']).next()?;
    path.ends_with(".md").then(|| path.to_string())
}

fn rules(out: &mut Breakdown, name: String, chars: usize) {
    out.add(Kind::Rules, chars);
    out.items.push(Item {
        kind: Kind::Rules,
        group: String::new(),
        needle: String::new(),
        path: None,
        name,
        chars,
    });
}

/// Codex's skills list: a table of roots, then `- name: description (file: r3/x/SKILL.md)`.
fn skills(out: &mut Breakdown, text: &str) {
    out.add(Kind::Skills, len(text));
    let mut roots: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        // - `r0` = `/Users/me/.codex/skills/.system`
        if let Some(rest) = line.strip_prefix("- `")
            && let Some((root, path)) = rest.split_once("` = `")
        {
            roots.push((root.to_string(), path.trim_end_matches('`').to_string()));
            continue;
        }
        let Some(entry) = line.strip_prefix("- ") else { continue };
        let Some(file_at) = entry.rfind("(file: ") else {
            continue;
        };
        let file = entry[file_at + 7..].trim_end_matches(')').to_string();
        // `- name: description`, where plugin skills are named `plugin:skill`.
        let name = entry
            .split_once(": ")
            .map_or(entry, |(name, _)| name)
            .trim_matches(|c| c == '`' || c == '*' || c == ' ')
            .to_string();
        let full = match file.split_once('/') {
            Some((root, rest)) => roots
                .iter()
                .find(|(r, _)| r == root)
                .map_or(file.clone(), |(_, path)| format!("{path}/{rest}")),
            None => file.clone(),
        };
        let folder = full.trim_end_matches("/SKILL.md");
        let dir = folder.rsplit('/').next().unwrap_or(&name).to_string();
        out.items.push(Item {
            kind: Kind::Skills,
            group: skill_group(&full),
            needle: format!("{dir}/SKILL.md"),
            path: full.starts_with('/').then(|| full.clone()),
            name,
            chars: len(line),
        });
    }
    // Claude Code: `- name: description` lines with no file.
    if out.items.iter().all(|i| i.kind != Kind::Skills) {
        for line in text.lines() {
            if let Some(entry) = line.trim().strip_prefix("- ")
                && let Some((name, _)) = entry.split_once(": ")
                && !name.contains(' ')
            {
                let group = name
                    .split_once(':')
                    .map_or("no plugin".to_string(), |(plugin, _)| format!("plugin {plugin}"));
                out.items.push(Item {
                    kind: Kind::Skills,
                    needle: format!("\"skill\":\"{name}\""),
                    path: None,
                    name: name.to_string(),
                    group,
                    chars: len(line),
                });
            }
        }
    }
}

/// Where a skill comes from, from its path: a plugin, the agent's own, or yours.
fn skill_group(path: &str) -> String {
    if let Some(at) = path.find("/plugins/cache/") {
        let mut parts = path[at + "/plugins/cache/".len()..].split('/');
        let _marketplace = parts.next();
        if let Some(plugin) = parts.next() {
            return format!("plugin {plugin}");
        }
    }
    if path.contains("/skills/.system/") {
        return "built in".to_string();
    }
    "your skills".to_string()
}

/// Tools, some in namespaces: `mcp__server` ones are yours, the rest the agent's.
fn tool_list(out: &mut Breakdown, tools: &[Value]) {
    for tool in tools {
        let name = tool
            .get("name")
            .or_else(|| tool.get("function").and_then(|f| f.get("name")))
            .and_then(Value::as_str)
            .unwrap_or("");
        let chars = len(&tool.to_string());
        match mcp_server(name) {
            Some(server) => mcp(out, server, chars),
            None => out.add(Kind::AgentTools, chars),
        }
    }
}

/// `mcp__github__create_issue` and `mcp__github` are both the `github` server.
fn mcp_server(name: &str) -> Option<String> {
    let rest = name.strip_prefix("mcp__")?;
    // Codex's own apps (`mcp__codex_apps__gmail`) are one server each.
    if let Some(app) = rest.strip_prefix("codex_apps__") {
        return Some(format!("codex_apps/{}", app.split("__").next().unwrap_or(app)));
    }
    Some(rest.split("__").next().unwrap_or(rest).to_string())
}

fn mcp(out: &mut Breakdown, server: String, chars: usize) {
    out.add(Kind::Mcp, chars);
    match out.items.iter_mut().find(|i| i.kind == Kind::Mcp && i.name == server) {
        Some(item) => item.chars += chars,
        None => out.items.push(Item {
            kind: Kind::Mcp,
            path: None,
            needle: format!("mcp__{}", server.replace("codex_apps/", "codex_apps__")),
            group: String::new(),
            name: server,
            chars,
        }),
    }
}

/// Codex's list of MCP tool namespaces it can load later: `- mcp__name: description`.
fn deferred_tools(out: &mut Breakdown, text: &str) {
    let mut counted = 0;
    for line in text.lines() {
        let entry = line.trim();
        if let Some(name) = entry.strip_prefix("- ").map(|e| e.split(':').next().unwrap_or(e))
            && let Some(server) = mcp_server(name.trim())
        {
            counted += len(line) + 1;
            mcp(out, server, len(line) + 1);
        }
    }
    out.add(Kind::AgentPrompt, len(text).saturating_sub(counted));
}
