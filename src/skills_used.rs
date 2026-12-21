//! `gglint skills-used`: the agent skills used for a commit, as `Skill-Used:` trailers.
//!
//! A `commit-msg` hook runs it on each commit. It reads the session logs of Claude Code and
//! Codex, as `gglint slim` does, and keeps the skills an agent called in this repository since
//! the last commit: Claude Code through its `Skill` tool, Codex by reading a skill's
//! `SKILL.md`. Each one becomes a line at the end of the message, after any `Co-Authored-By:`,
//! so the skills behind a commit can be counted from git history alone:
//!
//! ```text
//! Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
//! Skill-Used: frontend-design
//! ```
//!
//! A plugin's skill is named `plugin:skill` for both agents. Nothing leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use memchr::memmem;
use serde_json::Value;

use crate::slim::Agent;
use crate::slim::usage::{is_call, log_dir, logs_changed_since};

/// The trailer each skill is written as.
pub const TRAILER: &str = "Skill-Used";

/// How far back to look when the repository has no commit yet.
const FIRST_COMMIT_WINDOW: Duration = Duration::from_secs(86_400);

/// The top of the git repository that holds `path`.
pub fn repository_root(path: &Path) -> Result<PathBuf, String> {
    let text = git(path, &["rev-parse", "--show-toplevel"]).ok_or("this isn't a git repository")?;
    Ok(PathBuf::from(text))
}

/// When the commit being made started: the time of the last commit, or a day ago in a
/// repository without one.
pub fn last_commit_time(root: &Path) -> SystemTime {
    git(root, &["log", "-1", "--format=%ct"])
        .and_then(|text| text.parse::<u64>().ok())
        .map_or_else(
            || SystemTime::now() - FIRST_COMMIT_WINDOW,
            |seconds| UNIX_EPOCH + Duration::from_secs(seconds),
        )
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).current_dir(dir).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The skills Claude Code and Codex called in the repository at `root` since `since`, in the
/// order they were first called, reading the logs under `home`.
pub fn skills_used(root: &Path, home: &Path, since: SystemTime) -> Vec<String> {
    let after = iso_utc(since);
    let mut found = Vec::new();
    for agent in [Agent::Claude, Agent::Codex] {
        let mut logs = logs_changed_since(&log_dir(agent, home), since);
        logs.sort();
        for log in logs {
            let Ok(bytes) = std::fs::read(&log) else { continue };
            for (time, skill) in calls_in(agent, root, &bytes) {
                if time >= after && !found.contains(&skill) {
                    found.push(skill);
                }
            }
        }
    }
    found
}

/// Each skill call in one session log made in the repository at `root`, with its time as the
/// log writes it: `2026-12-15T09:30:00.000Z`.
fn calls_in(agent: Agent, root: &Path, bytes: &[u8]) -> Vec<(String, String)> {
    let mut calls = Vec::new();
    // Codex writes a session's directory once, at its start and on each turn; Claude Code
    // writes it on every line.
    let mut cwd: Option<String> = None;
    for line in bytes.split(|&b| b == b'\n') {
        let sets_cwd = agent == Agent::Codex
            && (memmem::find(line, b"\"type\":\"session_meta\"").is_some()
                || memmem::find(line, b"\"type\":\"turn_context\"").is_some());
        if sets_cwd {
            if let Some(dir) = serde_json::from_slice::<Value>(line)
                .ok()
                .and_then(|entry| entry.pointer("/payload/cwd")?.as_str().map(str::to_string))
            {
                cwd = Some(dir);
            }
            continue;
        }
        if !is_call(agent, line) {
            continue;
        }
        let skills = match agent {
            Agent::Claude => {
                if memmem::find(line, b"\"name\":\"Skill\"").is_none() {
                    continue;
                }
                let Ok(entry) = serde_json::from_slice::<Value>(line) else {
                    continue;
                };
                cwd = entry.get("cwd").and_then(Value::as_str).map(str::to_string);
                claude_skills(&entry)
            }
            Agent::Codex => skill_files(&String::from_utf8_lossy(line)),
        };
        if skills.is_empty() || !cwd.as_deref().is_some_and(|dir| inside(Path::new(dir), root)) {
            continue;
        }
        let Some(time) = timestamp(line) else { continue };
        calls.extend(skills.into_iter().map(|skill| (time.clone(), skill)));
    }
    calls
}

/// Whether `dir` is `root` or a directory in it.
fn inside(dir: &Path, root: &Path) -> bool {
    dir.starts_with(root)
        || std::fs::canonicalize(dir)
            .ok()
            .zip(std::fs::canonicalize(root).ok())
            .is_some_and(|(dir, root)| dir.starts_with(root))
}

/// The time at the start of a log line, `"timestamp":"…"`.
fn timestamp(line: &[u8]) -> Option<String> {
    let key = b"\"timestamp\":\"";
    let start = memmem::find(line, key)? + key.len();
    let end = start + memchr::memchr(b'"', &line[start..])?;
    Some(String::from_utf8_lossy(&line[start..end]).into_owned())
}

/// The skills a Claude Code message calls with its `Skill` tool.
fn claude_skills(entry: &Value) -> Vec<String> {
    let Some(content) = entry.pointer("/message/content").and_then(Value::as_array) else {
        return Vec::new();
    };
    content
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter(|part| part.get("name").and_then(Value::as_str) == Some("Skill"))
        .filter_map(|part| part.pointer("/input/skill")?.as_str())
        .map(|skill| skill.trim_start_matches('/').to_string())
        .collect()
}

/// The skills whose `SKILL.md` a Codex command reads, as `…/skills/<name>/SKILL.md`. A skill
/// in a plugin, under `…/plugins/cache/<marketplace>/<plugin>/`, is named `plugin:name`.
fn skill_files(text: &str) -> Vec<String> {
    let mut skills = Vec::new();
    for (end, _) in text.match_indices("/SKILL.md") {
        let start = text[..end]
            .rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '=' | '(' | ','))
            .map_or(0, |i| i + 1);
        let parts: Vec<&str> = text[start..end].split('/').collect();
        let Some((name, folders)) = parts.split_last() else {
            continue;
        };
        if name.is_empty() || !folders.contains(&"skills") {
            continue;
        }
        let plugin = folders
            .windows(4)
            .find(|w| w[0] == "plugins" && w[1] == "cache")
            .map(|w| w[3]);
        let skill = match plugin {
            Some(plugin) => format!("{plugin}:{name}"),
            None => name.to_string(),
        };
        if !skills.contains(&skill) {
            skills.push(skill);
        }
    }
    skills
}

/// Adds a `Skill-Used:` trailer for each of `skills` to the commit message in `file`, with
/// `git interpret-trailers`, which puts them in the message's trailer block. A skill already
/// there isn't added twice, and an empty message, which git will refuse, is left alone.
pub fn add_trailers(root: &Path, file: &Path, skills: &[String]) -> Result<(), String> {
    let message = std::fs::read_to_string(file).map_err(|error| format!("can't read {}: {error}", file.display()))?;
    let empty = message
        .lines()
        .all(|line| line.trim().is_empty() || line.starts_with('#'));
    if skills.is_empty() || empty {
        return Ok(());
    }
    let mut command = Command::new("git");
    command
        .args(["interpret-trailers", "--in-place", "--if-exists", "addIfDifferent"])
        .current_dir(root);
    for skill in skills {
        command.arg("--trailer").arg(format!("{TRAILER}: {skill}"));
    }
    let status = command
        .arg(file)
        .status()
        .map_err(|error| format!("can't run git: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git interpret-trailers failed ({status})"))
    }
}

/// `time` as the agents' logs write it, to the second: `2026-12-15T09:30:00Z`. A log's time
/// has milliseconds, so it sorts after this from the same second on.
fn iso_utc(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The date `days` after 1970-01-01, by Howard Hinnant's algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_times_as_the_logs_do() {
        let time = UNIX_EPOCH + Duration::from_secs(1_797_327_000);
        assert_eq!(iso_utc(time), "2026-12-15T09:30:00");
        // A call in the same second sorts after it.
        assert!("2026-12-15T09:30:00.123Z" >= iso_utc(time).as_str());
        assert!("2026-12-15T09:29:59.999Z" < iso_utc(time).as_str());
    }

    #[test]
    fn names_a_codex_skill_from_its_file() {
        let line = r#"{"input":"cat /Users/me/.codex/plugins/cache/openai-curated/superpowers/7.0.1/skills/brainstorming/SKILL.md && cat /Users/me/.codex/skills/.system/imagegen/SKILL.md"}"#;
        assert_eq!(skill_files(line), ["superpowers:brainstorming", "imagegen"]);
        // A SKILL.md outside a skills folder isn't a skill being used.
        assert!(skill_files(r#"{"cmd":"sed -n 1,20p docs/SKILL.md"}"#).is_empty());
    }
}
