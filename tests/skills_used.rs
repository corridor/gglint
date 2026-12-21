//! `gglint skills-used`, on a repository with Claude Code and Codex session logs of its own.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::TempDir;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// gglint with `home` as the home directory its agents keep their logs in.
fn gglint(home: &Path, args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gglint"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .output()
        .unwrap()
}

fn claude_skill(cwd: &Path, time: &str, skill: &str) -> String {
    serde_json::json!({
        "type": "assistant",
        "cwd": cwd,
        "timestamp": time,
        "message": { "content": [
            { "type": "tool_use", "id": "toolu_1", "name": "Skill", "input": { "skill": skill } }
        ] }
    })
    .to_string()
}

/// A repository whose last commit is from 2020, and logs of skills used in it before and after
/// that commit, and in another repository.
fn setup(dir: &TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    let repo = std::fs::canonicalize(&repo).unwrap();
    let home = dir.path().join("home");
    let elsewhere = dir.path().join("other");
    let claude = [
        claude_skill(&repo, "2019-06-01T00:00:00.000Z", "before-the-commit"),
        claude_skill(&repo, "2026-12-15T09:00:00.000Z", "frontend-design"),
        claude_skill(&elsewhere, "2026-12-15T09:00:00.000Z", "another-repository"),
        // The skills list a session starts with isn't a use.
        r#"{"type":"attachment","timestamp":"2026-12-15T09:00:00.000Z","content":"- listed-only: a skill"}"#
            .to_string(),
    ];
    dir.write("home/.claude/projects/-repo/session.jsonl", claude.join("\n") + "\n");
    let codex = [
        serde_json::json!({"timestamp": "2026-12-15T09:00:00.000Z", "type": "session_meta", "payload": {"cwd": repo.join("src")}}).to_string(),
        serde_json::json!({"timestamp": "2026-12-15T09:01:00.000Z", "type": "response_item", "payload": {
            "type": "function_call", "name": "exec_command",
            "arguments": "{\"cmd\":\"cat /h/.codex/plugins/cache/curated/superpowers/7.0.1/skills/brainstorming/SKILL.md\"}"
        }}).to_string(),
        // Codex reading the same skill again adds nothing.
        serde_json::json!({"timestamp": "2026-12-15T09:02:00.000Z", "type": "response_item", "payload": {
            "type": "function_call", "name": "exec_command",
            "arguments": "{\"cmd\":\"cat /h/.codex/plugins/cache/curated/superpowers/7.0.1/skills/brainstorming/SKILL.md\"}"
        }}).to_string(),
    ];
    dir.write("home/.codex/sessions/2026/12/15/rollout.jsonl", codex.join("\n") + "\n");
    (repo, home)
}

#[test]
fn lists_the_skills_used_in_this_repository_since_the_last_commit() {
    let dir = TempDir::new();
    let (repo, home) = setup(&dir);

    let output = gglint(&home, &["skills-used".as_ref(), repo.as_os_str()]);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Skill-Used: frontend-design\nSkill-Used: superpowers:brainstorming\n"
    );
}

#[test]
fn adds_the_skills_to_a_commit_message_once() {
    let dir = TempDir::new();
    let (repo, home) = setup(&dir);
    let message = dir.write(
        "COMMIT_EDITMSG",
        "feat: add a chat guide tab\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\n",
    );
    let add = [
        "skills-used".as_ref(),
        "--add".as_ref(),
        message.as_os_str(),
        repo.as_os_str(),
    ];

    assert!(gglint(&home, &add).status.success());
    assert!(gglint(&home, &add).status.success());

    assert_eq!(
        std::fs::read_to_string(&message).unwrap(),
        "feat: add a chat guide tab\n\n\
         Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\n\
         Skill-Used: frontend-design\n\
         Skill-Used: superpowers:brainstorming\n"
    );
}

#[test]
fn leaves_an_empty_message_for_git_to_refuse() {
    let dir = TempDir::new();
    let (repo, home) = setup(&dir);
    let message = dir.write("COMMIT_EDITMSG", "\n# Please enter the commit message.\n");

    let output = gglint(
        &home,
        &[
            "skills-used".as_ref(),
            "--add".as_ref(),
            message.as_os_str(),
            repo.as_os_str(),
        ],
    );

    assert!(output.status.success());
    assert_eq!(
        std::fs::read_to_string(&message).unwrap(),
        "\n# Please enter the commit message.\n"
    );
}

#[test]
fn never_stops_a_commit_outside_a_repository() {
    let dir = TempDir::new();
    let message = dir.write("COMMIT_EDITMSG", "fix\n");

    let output = gglint(
        dir.path(),
        &[
            "skills-used".as_ref(),
            "--add".as_ref(),
            message.as_os_str(),
            dir.path().as_os_str(),
        ],
    );

    assert!(output.status.success());
    assert_eq!(std::fs::read_to_string(&message).unwrap(), "fix\n");
}

#[test]
fn hook_with_skills_writes_a_commit_msg_hook() {
    let dir = TempDir::new();
    let (repo, home) = setup(&dir);

    let output = gglint(
        &home,
        &[
            "hook".as_ref(),
            "--tool".as_ref(),
            "git".as_ref(),
            "--with-skills".as_ref(),
            repo.as_os_str(),
        ],
    );

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let script = std::fs::read_to_string(repo.join(".git/hooks/commit-msg")).unwrap();
    assert!(script.starts_with("#!/bin/sh\n"), "{script}");
    assert!(script.ends_with(" skills-used --add \"$1\"\n"), "{script}");
    assert!(repo.join(".git/hooks/pre-commit").is_file());
}
