//! `gglint slim --fix`: turns off the skills you haven't used, in the agent's own settings.
//! Nothing is deleted. For Codex each skill gets an entry in `config.toml`,
//!
//! ```toml
//! [[skills.config]]
//! path = "/Users/me/.codex/plugins/cache/.../deploy/SKILL.md"
//! enabled = false
//! ```
//!
//! the one switch that also works for skills from a ChatGPT account's plugins, which have no
//! entry of their own in `config.toml`. For Claude Code each skill gets an entry in
//! `~/.claude/settings.json`,
//!
//! ```json
//! "skillOverrides": { "pdf": "user-invocable-only" }
//! ```
//!
//! which takes the skill out of what's sent to the model but keeps `/pdf` working. What was
//! changed is kept in `~/.gglint/slim/`, with a copy of the file from before, so `--restore`
//! undoes exactly that.

use std::path::{Path, PathBuf};

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstObject, CstRootNode};
use serde_json::{Value, json};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::Agent;
use super::parts::{Breakdown, Item as Part, Kind};

/// The skills to turn off: those used in no session. Codex turns a skill off by its
/// `SKILL.md`, so there only those with a known one; Claude Code by its name.
pub fn unused_skills<'a>(agent: Agent, breakdown: &'a Breakdown, used_in: &[usize]) -> Vec<&'a Part> {
    breakdown
        .items
        .iter()
        .zip(used_in)
        .filter(|(item, used)| {
            item.kind == Kind::Skills && **used == 0 && (agent == Agent::Claude || item.path.is_some())
        })
        .map(|(item, _)| item)
        .collect()
}

/// What `--fix` turns off for `agent`: each skill's `SKILL.md` for Codex, its name for Claude
/// Code.
pub fn keys<'a>(agent: Agent, skills: &[&'a Part]) -> Vec<&'a str> {
    skills
        .iter()
        .filter_map(|item| match agent {
            Agent::Codex => item.path.as_deref(),
            Agent::Claude => Some(item.name.as_str()),
        })
        .collect()
}

/// The `skills.config` entries already in `config.toml`, as (path, enabled).
fn existing(doc: &DocumentMut) -> Vec<(String, bool)> {
    doc.get("skills")
        .and_then(|s| s.get("config"))
        .and_then(Item::as_array_of_tables)
        .map(|tables| {
            tables
                .iter()
                .filter_map(|t| {
                    let path = t.get("path")?.as_str()?.to_string();
                    Some((path, t.get("enabled").and_then(Item::as_bool).unwrap_or(true)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read(config: &Path) -> Result<DocumentMut, String> {
    let text = match std::fs::read_to_string(config) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("can't read {}: {e}", config.display())),
    };
    text.parse()
        .map_err(|e| format!("can't parse {}: {e}", config.display()))
}

/// Codex's `-c` value that turns `paths` off for one run, keeping the entries already there.
pub fn override_value(config: &Path, paths: &[&str]) -> Result<String, String> {
    let doc = read(config)?;
    let mut entries: Vec<String> = existing(&doc)
        .into_iter()
        .filter(|(path, _)| !paths.contains(&path.as_str()))
        .map(|(path, enabled)| format!("{{path={},enabled={enabled}}}", value(path)))
        .collect();
    entries.extend(
        paths
            .iter()
            .map(|path| format!("{{path={},enabled=false}}", value(*path))),
    );
    Ok(format!("skills.config=[{}]", entries.join(",")))
}

/// What `--fix` changed, so `--restore` can undo it.
fn record_path(agent: Agent, home: &Path) -> PathBuf {
    let name = match agent {
        Agent::Codex => "codex-fix.json",
        Agent::Claude => "claude-fix.json",
    };
    home.join(".gglint").join("slim").join(name)
}

/// Adds what one `--fix` changed to the record, so one `--restore` undoes every fix, and
/// keeps the size from before the first.
fn remember(
    agent: Agent,
    home: &Path,
    file: &Path,
    baseline: usize,
    added: Vec<Value>,
    changed: Vec<Value>,
) -> Result<(), String> {
    let record = record_path(agent, home);
    let mut kept: Value = std::fs::read(&record)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({ "added": [], "changed": [] }));
    kept["config"] = json!(file.display().to_string());
    if kept.get("baseline").is_none() {
        kept["baseline"] = json!(baseline);
    }
    for entry in added {
        kept["added"].as_array_mut().unwrap().push(entry);
    }
    for change in changed {
        kept["changed"].as_array_mut().unwrap().push(change);
    }
    std::fs::write(&record, serde_json::to_string_pretty(&kept).unwrap())
        .map_err(|e| format!("can't write {}: {e}", record.display()))
}

/// Keeps a copy of `file` as it was, next to the record. Returns where.
fn back_up(agent: Agent, home: &Path, before: &[u8], extension: &str) -> Result<PathBuf, String> {
    let record = record_path(agent, home);
    let dir = record.parent().unwrap();
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let name = match agent {
        Agent::Codex => "codex-config",
        Agent::Claude => "claude-settings",
    };
    let backup = dir.join(format!("{name}-{}.{extension}", super::stamp()));
    std::fs::write(&backup, before).map_err(|e| format!("can't write {}: {e}", backup.display()))?;
    Ok(backup)
}

/// Turns `paths` off in `config`. Returns how many entries changed and where the copy of the
/// file from before is.
///
/// `baseline` is how many characters went out before your prompt beforehand; the first one is
/// kept, so later runs can show what every fix together saved.
pub fn apply(config: &Path, home: &Path, paths: &[&str], baseline: usize) -> Result<(usize, PathBuf), String> {
    let before = std::fs::read(config).unwrap_or_default();
    let mut doc = read(config)?;
    let skills = doc.entry("skills").or_insert(toml_edit::table());
    let skills = skills
        .as_table_mut()
        .ok_or("`skills` in config.toml isn't a table; change it by hand")?;
    skills.set_implicit(true);
    let tables = skills
        .entry("config")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or("`skills.config` in config.toml isn't written as [[skills.config]]; change it by hand")?;

    let mut added = Vec::new();
    let mut changed = Vec::new();
    for path in paths {
        let found = tables
            .iter()
            .position(|t| t.get("path").and_then(Item::as_str) == Some(*path));
        match found.and_then(|index| tables.get_mut(index)) {
            Some(table) => {
                let was = table.get("enabled").and_then(Item::as_bool);
                if was != Some(false) {
                    table["enabled"] = value(false);
                    changed.push(json!({ "path": path, "enabled": was }));
                }
            }
            None => {
                let mut table = Table::new();
                table["path"] = value(*path);
                table["enabled"] = value(false);
                tables.push(table);
                added.push(json!(path));
            }
        }
    }
    let count = added.len() + changed.len();
    let backup = back_up(Agent::Codex, home, &before, "toml")?;
    if count == 0 {
        return Ok((0, backup));
    }
    std::fs::write(config, doc.to_string()).map_err(|e| format!("can't write {}: {e}", config.display()))?;
    remember(Agent::Codex, home, config, baseline, added, changed)?;
    Ok((count, backup))
}

/// How many characters went out before your prompt before the first `--fix`, while its
/// changes are in place.
pub fn baseline(agent: Agent, home: &Path) -> Option<usize> {
    let kept: Value = serde_json::from_slice(&std::fs::read(record_path(agent, home)).ok()?).ok()?;
    kept.get("baseline")?.as_u64().map(|n| n as usize)
}

/// Undoes every `--fix`: removes the entries it added and puts back the ones it changed.
/// Entries you added yourself are left alone. Returns how many were undone.
pub fn restore(config: &Path, home: &Path) -> Result<usize, String> {
    let record = record_path(Agent::Codex, home);
    let kept: Value = match std::fs::read(&record) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("can't read {}: {e}", record.display()))?,
        Err(_) => return Ok(0),
    };
    let added: Vec<&str> = kept["added"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let changed: Vec<(&str, Option<bool>)> = kept["changed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["path"].as_str()?, c["enabled"].as_bool())))
        .collect();
    let mut doc = read(config)?;
    let mut undone = 0;
    if let Some(skills) = doc.get_mut("skills").and_then(Item::as_table_mut) {
        if let Some(tables) = skills.get_mut("config").and_then(Item::as_array_of_tables_mut) {
            let before = tables.len();
            tables.retain(|t| !t.get("path").and_then(Item::as_str).is_some_and(|p| added.contains(&p)));
            undone += before - tables.len();
            for table in tables.iter_mut() {
                let path = table.get("path").and_then(Item::as_str).map(str::to_string);
                if let Some((_, was)) = changed.iter().find(|(p, _)| Some(*p) == path.as_deref()) {
                    match was {
                        Some(enabled) => table["enabled"] = value(*enabled),
                        None => {
                            table.remove("enabled");
                        }
                    }
                    undone += 1;
                }
            }
            if tables.is_empty() {
                skills.remove("config");
            }
        }
        if skills.is_empty() {
            doc.remove("skills");
        }
    }
    std::fs::write(config, doc.to_string()).map_err(|e| format!("can't write {}: {e}", config.display()))?;
    std::fs::remove_file(&record).map_err(|e| format!("can't remove {}: {e}", record.display()))?;
    Ok(undone)
}

/// The setting that takes a skill out of what Claude Code sends to the model while keeping
/// its `/name` command. Of `skillOverrides`'s values, the one that loses nothing you use.
pub const CLAUDE_OFF: &str = "user-invocable-only";

/// Claude Code's `--settings` value that turns `names` off for one run. Laid over your own
/// settings, so the overrides already there stay.
pub fn claude_override_value(names: &[&str]) -> String {
    let overrides: serde_json::Map<String, Value> =
        names.iter().map(|name| (name.to_string(), json!(CLAUDE_OFF))).collect();
    json!({ "skillOverrides": overrides }).to_string()
}

/// Whether a `skillOverrides` value keeps the skill out of what's sent to the model.
fn hides(value: &str) -> bool {
    value == "off" || value == CLAUDE_OFF
}

fn parse_settings(settings: &Path) -> Result<(Vec<u8>, CstRootNode), String> {
    let before = match std::fs::read(settings) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("can't read {}: {e}", settings.display())),
    };
    let text = String::from_utf8(before.clone()).map_err(|_| format!("{} isn't UTF-8", settings.display()))?;
    let root = CstRootNode::parse(&text, &ParseOptions::default())
        .map_err(|e| format!("can't parse {}: {e}", settings.display()))?;
    Ok((before, root))
}

/// The value of `name` in `object`, when it's a string.
fn string_at(object: &CstObject, name: &str) -> Option<String> {
    object.get(name)?.value()?.as_string_lit()?.decoded_value().ok()
}

fn write_settings(settings: &Path, root: &CstRootNode) -> Result<(), String> {
    let mut text = root.to_string();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if let Some(dir) = settings.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    }
    std::fs::write(settings, text).map_err(|e| format!("can't write {}: {e}", settings.display()))
}

/// Turns `names` off in Claude Code's `settings`, keeping the rest of the file as it is.
/// Returns how many entries changed and where the copy of the file from before is.
pub fn claude_apply(settings: &Path, home: &Path, names: &[&str], baseline: usize) -> Result<(usize, PathBuf), String> {
    let (before, root) = parse_settings(settings)?;
    let by_hand = |what: &str| {
        format!(
            "{what} in {} isn't a JSON object; change it by hand",
            settings.display()
        )
    };
    let empty = before.iter().all(u8::is_ascii_whitespace);
    if !empty && root.object_value().is_none() {
        return Err(by_hand("the settings"));
    }
    let object = root.object_value_or_set();
    if object.get("skillOverrides").is_some() && object.object_value("skillOverrides").is_none() {
        return Err(by_hand("`skillOverrides`"));
    }
    let overrides = object.object_value_or_set("skillOverrides");
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for name in names {
        match (overrides.get(name), string_at(&overrides, name)) {
            (None, _) => {
                overrides.append(name, CLAUDE_OFF.into());
                added.push(json!(name));
            }
            (Some(property), Some(was)) if !hides(&was) => {
                property.set_value(CLAUDE_OFF.into());
                changed.push(json!({ "name": name, "was": was }));
            }
            // Already kept out, or a value Claude Code doesn't know: left as you set it.
            (Some(_), _) => {}
        }
    }
    let count = added.len() + changed.len();
    let backup = back_up(Agent::Claude, home, &before, "json")?;
    if count == 0 {
        return Ok((0, backup));
    }
    write_settings(settings, &root)?;
    remember(Agent::Claude, home, settings, baseline, added, changed)?;
    Ok((count, backup))
}

/// Undoes every Claude Code `--fix`: removes the overrides it added and puts back the ones it
/// changed, unless you've changed them since. Returns how many were undone.
pub fn claude_restore(settings: &Path, home: &Path) -> Result<usize, String> {
    let record = record_path(Agent::Claude, home);
    let kept: Value = match std::fs::read(&record) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("can't read {}: {e}", record.display()))?,
        Err(_) => return Ok(0),
    };
    let (_, root) = parse_settings(settings)?;
    let mut undone = 0;
    if let Some(object) = root.object_value()
        && let Some(overrides) = object.object_value("skillOverrides")
    {
        let ours = |name: &str| string_at(&overrides, name).as_deref() == Some(CLAUDE_OFF);
        for name in kept["added"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if ours(name) {
                overrides.get(name).unwrap().remove();
                undone += 1;
            }
        }
        for change in kept["changed"].as_array().into_iter().flatten() {
            let (Some(name), Some(was)) = (change["name"].as_str(), change["was"].as_str()) else {
                continue;
            };
            if ours(name) {
                overrides.get(name).unwrap().set_value(was.into());
                undone += 1;
            }
        }
        if overrides.properties().is_empty() {
            object.get("skillOverrides").unwrap().remove();
        }
        write_settings(settings, &root)?;
    }
    std::fs::remove_file(&record).map_err(|e| format!("can't remove {}: {e}", record.display()))?;
    Ok(undone)
}

/// The skills Claude Code's `settings` keep out of what's sent to the model, by any means:
/// what a session log recorded before a `--fix` still lists them.
pub fn claude_hidden(settings: &Path) -> Vec<String> {
    let Ok((_, root)) = parse_settings(settings) else {
        return Vec::new();
    };
    let Some(overrides) = root.object_value().and_then(|o| o.object_value("skillOverrides")) else {
        return Vec::new();
    };
    overrides
        .properties()
        .iter()
        .filter_map(|property| {
            let name = property.name()?.decoded_value().ok()?;
            hides(&string_at(&overrides, &name)?).then_some(name)
        })
        .collect()
}
