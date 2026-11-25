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
//! entry of their own in `config.toml`. What was changed is kept in `~/.gglint/slim/`, with a
//! copy of the file from before, so `--restore` undoes exactly that.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::parts::{Breakdown, Item as Part, Kind};

/// The skills to turn off: those with a known `SKILL.md` used in no session.
pub fn unused_skills<'a>(breakdown: &'a Breakdown, used_in: &[usize]) -> Vec<&'a Part> {
    breakdown
        .items
        .iter()
        .zip(used_in)
        .filter(|(item, used)| item.kind == Kind::Skills && **used == 0 && item.path.is_some())
        .map(|(item, _)| item)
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
fn record_path(home: &Path) -> PathBuf {
    home.join(".gglint").join("slim").join("codex-fix.json")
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

    let record = record_path(home);
    let dir = record.parent().unwrap();
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let backup = dir.join(format!("codex-config-{}.toml", super::stamp()));
    std::fs::write(&backup, &before).map_err(|e| format!("can't write {}: {e}", backup.display()))?;
    if count == 0 {
        return Ok((0, backup));
    }
    std::fs::write(config, doc.to_string()).map_err(|e| format!("can't write {}: {e}", config.display()))?;

    // Earlier fixes stay in the record, so one `--restore` undoes them all.
    let mut kept: Value = std::fs::read(&record)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({ "added": [], "changed": [] }));
    kept["config"] = json!(config.display().to_string());
    if kept.get("baseline").is_none() {
        kept["baseline"] = json!(baseline);
    }
    for path in added {
        kept["added"].as_array_mut().unwrap().push(path);
    }
    for change in changed {
        kept["changed"].as_array_mut().unwrap().push(change);
    }
    std::fs::write(&record, serde_json::to_string_pretty(&kept).unwrap())
        .map_err(|e| format!("can't write {}: {e}", record.display()))?;
    Ok((count, backup))
}

/// How many characters went out before your prompt before the first `--fix`, while its
/// changes are in place.
pub fn baseline(home: &Path) -> Option<usize> {
    let kept: Value = serde_json::from_slice(&std::fs::read(record_path(home)).ok()?).ok()?;
    kept.get("baseline")?.as_u64().map(|n| n as usize)
}

/// Undoes every `--fix`: removes the entries it added and puts back the ones it changed.
/// Entries you added yourself are left alone. Returns how many were undone.
pub fn restore(config: &Path, home: &Path) -> Result<usize, String> {
    let record = record_path(home);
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
