//! `gglint slim`: splitting a request into its parts, counting use from session logs, and the
//! report.

mod common;

use common::TempDir;
use gglint::slim::parts::{Kind, split};
use gglint::slim::render::{Report, Style, draw, unused_list};
use gglint::slim::usage::count_in;
use gglint::slim::{Agent, command};
use serde_json::json;

fn codex_request() -> serde_json::Value {
    let skills = "<skills_instructions>\n## Skills\n### Skill roots\n\
        - `r0` = `/home/me/.codex/skills/.system`\n\
        - `r1` = `/home/me/.codex/plugins/cache/openai-curated-remote/vercel/1.0.0/skills`\n\
        ### Available skills\n\
        - imagegen: Make images. (file: r0/imagegen/SKILL.md)\n\
        - vercel:deploy: Deploy to Vercel. (file: r1/deploy/SKILL.md)\n\
        - vercel:logs: Read Vercel logs: build and runtime. (file: r1/logs/SKILL.md)\n\
        </skills_instructions>";
    json!({
        "model": "gpt-6",
        "stream": true,
        "input": [
            { "role": "developer", "type": "additional_tools", "tools": [
                { "name": "functions", "tools": [{ "name": "exec", "description": "Run a command" }] },
                { "name": "mcp__github", "tools": [{ "name": "create_issue", "description": "Open an issue" }] }
            ]},
            { "role": "developer", "type": "message", "content": [{ "type": "input_text", "text": "You are Codex." }] },
            { "role": "developer", "type": "message", "content": [
                { "type": "input_text", "text": skills },
                { "type": "input_text", "text": "<tools>\nDeferred tool namespaces:\n- mcp__linear: Issues.\n</tools>" }
            ]},
            { "role": "user", "type": "message", "content": [
                { "type": "input_text", "text": "# AGENTS.md instructions for /repo\n\n<INSTRUCTIONS>Be brief.</INSTRUCTIONS>" },
                { "type": "input_text", "text": "<environment_context><cwd>/repo</cwd></environment_context>" }
            ]},
            { "role": "user", "type": "message", "content": [{ "type": "input_text", "text": "ok" }] },
            { "type": "configuration_update", "settings": {} }
        ]
    })
}

#[test]
fn a_codex_request_is_split_into_its_parts_and_owners() {
    let parts = split(&codex_request());
    // Codex's own words around the list of MCP namespaces are its prompt too.
    assert_eq!(
        parts.size(Kind::AgentPrompt),
        "You are Codex.".len() + "<tools>\nDeferred tool namespaces:\n</tools>".len()
    );
    assert_eq!(parts.size(Kind::Prompt), 2);
    assert!(parts.size(Kind::Skills) > 0 && parts.size(Kind::Mcp) > 0 && parts.size(Kind::AgentTools) > 0);
    assert!(parts.size(Kind::Environment) > 0 && parts.size(Kind::Settings) > 0);
    assert_eq!(parts.size(Kind::History), 0);

    let skills: Vec<(&str, &str, &str)> = parts
        .items
        .iter()
        .filter(|i| i.kind == Kind::Skills)
        .map(|i| (i.name.as_str(), i.group.as_str(), i.needle.as_str()))
        .collect();
    assert_eq!(
        skills,
        [
            ("imagegen", "built in", "imagegen/SKILL.md"),
            ("vercel:deploy", "plugin vercel", "deploy/SKILL.md"),
            ("vercel:logs", "plugin vercel", "logs/SKILL.md"),
        ]
    );
    let servers: Vec<&str> = parts
        .items
        .iter()
        .filter(|i| i.kind == Kind::Mcp)
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(servers, ["github", "linear"]);
    let rules: Vec<&str> = parts
        .items
        .iter()
        .filter(|i| i.kind == Kind::Rules)
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(rules, ["/repo/AGENTS.md"]);
    // Every character is counted once.
    assert_eq!(parts.total(), parts.sizes.iter().map(|(_, n)| n).sum::<usize>());
}

#[test]
fn a_claude_code_request_is_split_into_its_parts_and_owners() {
    let body = json!({
        "model": "claude",
        "system": [{ "type": "text", "text": "You are Claude Code." }],
        "tools": [
            { "name": "Bash", "description": "Run a command", "input_schema": {} },
            { "name": "mcp__github__create_issue", "description": "Open an issue", "input_schema": {} }
        ],
        "messages": [{ "role": "user", "content": [
            { "type": "text", "text": "<system-reminder>\nContents of /repo/CLAUDE.md (project instructions):\nBe brief.\n</system-reminder>" },
            { "type": "text", "text": "<system-reminder>\nThe following skills are available for use with the Skill tool:\n- superpowers:brainstorming: Brainstorm first.\n- pdf: Read PDFs.\n</system-reminder>" },
            { "type": "text", "text": "ok" }
        ]}]
    });
    let parts = split(&body);
    assert_eq!(parts.size(Kind::AgentPrompt), "You are Claude Code.".len());
    assert_eq!(parts.size(Kind::Prompt), 2);
    let names: Vec<(Kind, &str, &str)> = parts
        .items
        .iter()
        .map(|i| (i.kind, i.name.as_str(), i.group.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (Kind::Mcp, "github", ""),
            (Kind::Rules, "/repo/CLAUDE.md", ""),
            (Kind::Skills, "superpowers:brainstorming", "plugin superpowers"),
            (Kind::Skills, "pdf", "no plugin"),
        ]
    );
}

#[test]
fn only_tool_calls_count_as_use() {
    let dir = TempDir::new();
    let parts = split(&codex_request());
    // The skills list every session starts with names every skill; only the call counts.
    dir.write(
        "2026/11/25/rollout-a.jsonl",
        concat!(
            r#"{"type":"response_item","payload":{"type":"message","content":"deploy/SKILL.md logs/SKILL.md mcp__github"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","input":"cat /home/me/x/deploy/SKILL.md"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"function_call","name":"mcp__github__create_issue"}}"#,
            "\n",
        ),
    );
    dir.write(
        "2026/11/24/rollout-b.jsonl",
        r#"{"type":"response_item","payload":{"type":"function_call","name":"exec","arguments":"cat deploy/SKILL.md"}}"#,
    );
    let usage = count_in(Agent::Codex, dir.path(), &parts.items, 30);
    assert_eq!(usage.sessions, 2);
    let used: Vec<(&str, usize)> = parts
        .items
        .iter()
        .map(|i| i.name.as_str())
        .zip(usage.used_in.iter().copied())
        .collect();
    assert!(used.contains(&("vercel:deploy", 2)), "{used:?}");
    assert!(used.contains(&("vercel:logs", 0)), "{used:?}");
    assert!(used.contains(&("imagegen", 0)), "{used:?}");
    assert!(used.contains(&("github", 1)), "{used:?}");
    assert!(used.contains(&("linear", 0)), "{used:?}");
}

#[test]
fn the_report_is_a_sentence_a_bar_a_few_rows_and_what_to_do() {
    let parts = split(&codex_request());
    let used_in: Vec<usize> = parts
        .items
        .iter()
        .map(|i| usize::from(i.name == "vercel:deploy"))
        .collect();
    let report = Report {
        agent: "Codex",
        command: "gglint slim codex",
        breakdown: &parts,
        used_in: Some(&used_in),
        days: 30,
        window: None,
        baseline: None,
        fixable: true,
        advice: true,
    };
    let text = draw(
        &Style {
            color: false,
            width: 60,
        },
        &report,
    );
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("Codex sends ") && lines[0].ends_with(" tokens before your prompt."),
        "{text}"
    );
    // One bar, the width less its margin, and only your parts and the agent's.
    let bar = lines[2].trim();
    assert_eq!(bar.chars().count(), 56, "{text}");
    assert!(bar.chars().all(|c| "smra".contains(c)), "{text}");
    assert!(text.contains("s Your skills"), "{text}");
    assert!(text.contains("2 of 3 unused"), "{text}");
    assert!(text.contains("m Your MCP tools"), "{text}");
    assert!(text.contains("r Your rules files"), "{text}");
    assert!(text.contains("a Codex"), "{text}");
    assert!(
        text.contains("2 skills weren't used in 30 days, mostly built in (1), vercel (1)."),
        "{text}"
    );
    assert!(text.contains("gglint slim codex --fix turns them off"), "{text}");

    // Without session logs, it says so; while --fix runs, it doesn't advise.
    let quiet = draw(
        &Style {
            color: false,
            width: 60,
        },
        &Report {
            used_in: None,
            ..report
        },
    );
    assert!(quiet.contains("No session history found"), "{quiet}");
    let fixing = draw(
        &Style {
            color: false,
            width: 60,
        },
        &Report {
            advice: false,
            ..report
        },
    );
    assert!(!fixing.contains("--fix"), "{fixing}");
}

#[test]
fn codex_is_pointed_at_the_listener() {
    let (args, env) = command(Agent::Codex, "http://127.0.0.1:9/backend-api/codex");
    assert!(args[1].contains("base_url=\"http://127.0.0.1:9/backend-api/codex\""));
    assert_eq!(
        &args[2..],
        [
            "-c",
            "model_provider=\"gglint_slim\"",
            "exec",
            "--skip-git-repo-check",
            "ok"
        ]
    );
    assert!(env.is_empty());
    let (args, env) = command(Agent::Claude, "http://127.0.0.1:9");
    assert_eq!(args, ["-p", "--no-session-persistence", "ok"]);
    // Only for the one run slim starts; nothing is written to the user's settings.
    assert_eq!(
        env[0],
        ("ANTHROPIC_BASE_URL".to_string(), "http://127.0.0.1:9".to_string())
    );
    assert_eq!(env[1].0, "ANTHROPIC_API_KEY");
}

/// A stand-in `codex` that sends one request to its base URL, the way Codex does.
#[cfg(unix)]
#[test]
fn measures_a_request_without_sending_it_on() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let fake = dir.write(
        "bin/codex",
        r#"#!/bin/sh
for a in "$@"; do case "$a" in *base_url=*) url=$(printf '%s' "$a" | sed 's/.*base_url="\([^"]*\)".*/\1/');; esac; done
curl -s -H 'content-type: application/json' --data '{"model":"m","instructions":"You are Codex.","input":[{"role":"user","content":[{"type":"input_text","text":"ok"}]}]}' "$url/responses"
"#,
    );
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir.write("repo/AGENTS.md", "Be brief.\n");
    let path = format!(
        "{}:{}",
        dir.path().join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gglint"))
        .args(["slim", "codex", "--no-color"])
        .arg(dir.path().join("repo"))
        .env("PATH", path)
        .env("HOME", dir.path())
        .env("CODEX_HOME", dir.path().join("codex-home"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.starts_with("Codex sends "), "{text}");
    assert!(text.contains("a Codex"), "{text}");
    assert!(text.contains("No session history found"), "{text}");
    // Nothing but the report on stdout; no narration on stderr outside a terminal.
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn fix_turns_skills_off_and_restore_puts_the_file_back() {
    use gglint::slim::fix::{apply, override_value, restore};
    let dir = TempDir::new();
    let original = "# my settings\nmodel = \"gpt-6\" # the model\n\n[[skills.config]]\npath = \"/s/keep/SKILL.md\"\nenabled = false\n\n[[skills.config]]\npath = \"/s/mine/SKILL.md\"\nenabled = true\n";
    let config = dir.write("codex/config.toml", original);
    let home = dir.path().join("home");

    // The preview keeps entries already there, and turns the new ones off.
    let preview = override_value(&config, &["/s/mine/SKILL.md", "/s/new/SKILL.md"]).unwrap();
    assert_eq!(
        preview,
        r#"skills.config=[{path="/s/keep/SKILL.md",enabled=false},{path="/s/mine/SKILL.md",enabled=false},{path="/s/new/SKILL.md",enabled=false}]"#
    );

    let (changed, backup) = apply(&config, &home, &["/s/mine/SKILL.md", "/s/new/SKILL.md"], 1000).unwrap();
    assert_eq!(
        gglint::slim::fix::baseline(gglint::slim::Agent::Codex, &home),
        Some(1000)
    );
    assert_eq!(changed, 2);
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
    let fixed = std::fs::read_to_string(&config).unwrap();
    assert!(
        fixed.starts_with("# my settings\nmodel = \"gpt-6\" # the model\n"),
        "{fixed}"
    );
    assert!(
        fixed.contains("path = \"/s/mine/SKILL.md\"\nenabled = false"),
        "{fixed}"
    );
    assert!(
        fixed.ends_with("[[skills.config]]\npath = \"/s/new/SKILL.md\"\nenabled = false\n"),
        "{fixed}"
    );
    // Again, nothing more to change.
    assert_eq!(
        apply(&config, &home, &["/s/mine/SKILL.md", "/s/new/SKILL.md"], 500)
            .unwrap()
            .0,
        0
    );

    assert_eq!(restore(&config, &home).unwrap(), 2);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), original);
    assert_eq!(restore(&config, &home).unwrap(), 0);
    assert_eq!(gglint::slim::fix::baseline(gglint::slim::Agent::Codex, &home), None);
}

#[test]
fn claude_fix_hides_skills_in_settings_and_restore_puts_the_file_back() {
    use gglint::slim::Agent;
    use gglint::slim::fix::{baseline, claude_apply, claude_override_value, claude_restore};
    let dir = TempDir::new();
    let original = "{\n  // mine\n  \"model\": \"opus\",\n  \"skillOverrides\": {\n    \"pdf\": \"off\",\n    \"docx\": \"name-only\"\n  }\n}\n";
    let settings = dir.write("claude/settings.json", original);
    let home = dir.path().join("home");

    assert_eq!(
        claude_override_value(&["loop", "superpowers:brainstorming"]),
        r#"{"skillOverrides":{"loop":"user-invocable-only","superpowers:brainstorming":"user-invocable-only"}}"#
    );

    // `pdf` is already off and stays so; `docx` still sends its name, so it changes.
    let names = ["pdf", "docx", "loop", "superpowers:brainstorming"];
    let (changed, backup) = claude_apply(&settings, &home, &names, 900).unwrap();
    assert_eq!(changed, 3);
    assert_eq!(baseline(Agent::Claude, &home), Some(900));
    assert_eq!(baseline(Agent::Codex, &home), None);
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
    let fixed = std::fs::read_to_string(&settings).unwrap();
    assert!(fixed.starts_with("{\n  // mine\n  \"model\": \"opus\","), "{fixed}");
    for (name, value) in [
        ("pdf", "off"),
        ("docx", "user-invocable-only"),
        ("loop", "user-invocable-only"),
        ("superpowers:brainstorming", "user-invocable-only"),
    ] {
        assert!(fixed.contains(&format!("\"{name}\": \"{value}\"")), "{fixed}");
    }
    assert_eq!(claude_apply(&settings, &home, &names, 500).unwrap().0, 0);

    assert_eq!(claude_restore(&settings, &home).unwrap(), 3);
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
    assert_eq!(claude_restore(&settings, &home).unwrap(), 0);
    assert_eq!(baseline(Agent::Claude, &home), None);
}

#[test]
fn claude_fix_makes_settings_when_there_are_none_and_restore_leaves_no_overrides() {
    use gglint::slim::fix::{claude_apply, claude_restore};
    let dir = TempDir::new();
    let settings = dir.path().join("claude/settings.json");
    let home = dir.path().join("home");
    claude_apply(&settings, &home, &["loop"], 100).unwrap();
    let fixed: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(fixed["skillOverrides"]["loop"], "user-invocable-only");
    // A value you changed yourself since is left as it is.
    let theirs = std::fs::read_to_string(&settings)
        .unwrap()
        .replace("user-invocable-only", "on");
    std::fs::write(&settings, theirs).unwrap();
    assert_eq!(claude_restore(&settings, &home).unwrap(), 0);
    let kept: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(kept["skillOverrides"]["loop"], "on");
}

#[test]
fn a_claude_skills_list_without_the_ones_turned_off() {
    let list =
        "The following skills are available:\n\n- pdf: PDFs\n- loop: Loops: on a timer\n- superpowers:tdd: Tests\n";
    assert_eq!(
        gglint::slim::parts::without_skills(list, &["loop", "superpowers:tdd"]),
        "The following skills are available:\n\n- pdf: PDFs\n"
    );
}

/// After a fix the bar keeps its scale: the request is a shorter bar, with what was saved
/// drawn after it, not the smaller request stretched over the whole width.
#[test]
fn after_a_fix_the_bar_shrinks_and_shows_what_was_saved() {
    let parts = split(&codex_request());
    let now = parts.total() - parts.size(Kind::Prompt);
    let report = Report {
        agent: "Codex",
        command: "gglint slim codex",
        breakdown: &parts,
        used_in: None,
        days: 30,
        window: Some(now), // in tokens, so 4 times the request in characters
        baseline: Some(now * 2),
        fixable: true,
        advice: true,
    };
    let text = draw(
        &Style {
            color: false,
            width: 84,
        },
        &report,
    );
    assert!(
        text.contains(" tokens before your prompt, 25% of its context window.\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "That's {} less than before --fix.",
            gglint::slim::render::tokens(now)
        )),
        "{text}"
    );
    let bar = text.lines().nth(3).unwrap().trim();
    assert_eq!(bar.chars().count(), 72, "{text}");
    // Half of the bar is the saving, drawn last.
    let saved = bar.chars().filter(|&c| c == '-').count();
    assert!((35..=37).contains(&saved), "{bar}");
    assert!(bar.ends_with('-') && !bar.starts_with('-'), "{bar}");
    assert!(text.contains("- Saved"), "{text}");
}

#[test]
fn unused_lists_each_unused_skill_with_its_plugin_and_cost() {
    let parts = split(&codex_request());
    let used_in: Vec<usize> = parts
        .items
        .iter()
        .map(|i| usize::from(i.name == "vercel:deploy"))
        .collect();
    let report = Report {
        agent: "Codex",
        command: "gglint slim codex",
        breakdown: &parts,
        used_in: Some(&used_in),
        days: 30,
        window: None,
        baseline: None,
        fixable: true,
        advice: true,
    };
    let text = unused_list(
        &Style {
            color: false,
            width: 80,
        },
        &report,
    );
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("2 skills weren't used in 30 days. Together they add "),
        "{text}"
    );
    assert_eq!(
        lines[2].split_whitespace().collect::<Vec<_>>(),
        ["Skill", "Plugin", "Tokens"]
    );
    // Most expensive first, named without the plugin, which has its own column.
    let rows: Vec<Vec<&str>> = lines[3..5].iter().map(|l| l.split_whitespace().collect()).collect();
    assert_eq!(rows[0][..3], ["logs", "vercel", "19"], "{text}");
    assert_eq!(rows[1][..3], ["imagegen", "built", "in"], "{text}");
    assert!(
        text.ends_with("gglint slim codex --fix turns them all off.\n"),
        "{text}"
    );
    // The report points to the list.
    assert!(
        draw(
            &Style {
                color: false,
                width: 80
            },
            &report
        )
        .contains("\n  gglint slim codex --unused lists them.\n")
    );
}

/// A Claude app session log: its first request recorded as a shape, blobs and references,
/// with a later request after it.
fn claude_app_log(entrypoint: &str) -> String {
    let lines = [
        json!({ "type": "user", "entrypoint": entrypoint, "cwd": "/repo" }),
        json!({ "type": "api-request-shape", "shapeHash": "s1", "shape": {
            "system": [{ "type": "text", "text": "You are Claude Code." }],
            "tools": [
                { "name": "Bash", "description": "Run a command" },
                { "name": "mcp__ccd_turn__wrap_up", "description": "The app's own" },
                { "name": "mcp__github__create_issue", "description": "Open an issue" }
            ]
        }}),
        json!({ "type": "api-request-blob", "hash": "b1", "message": { "role": "user", "content": [
            { "type": "text", "text": "<system-reminder>\nContents of /repo/CLAUDE.md (project):\n\nBe brief.\n</system-reminder>" },
            { "type": "text", "text": "ok" }
        ]}}),
        json!({ "type": "api-request", "shapeHash": "s1", "keep": 0, "tail": ["b1"],
            "params": { "model": "claude-opus-5-5", "max_tokens": 1000 } }),
        json!({ "type": "api-request-blob", "hash": "b2", "message": { "role": "assistant", "content": "Hi" }}),
        json!({ "type": "api-request", "shapeHash": "s1", "keep": 1, "tail": ["b2"], "params": {} }),
    ];
    lines.iter().map(|l| l.to_string() + "\n").collect()
}

/// A ChatGPT app session log: Codex's input items, then the model's answer and a second turn.
fn codex_app_log(originator: &str) -> String {
    let item = |payload: serde_json::Value| json!({ "type": "response_item", "payload": payload });
    let lines = [
        json!({ "type": "session_meta", "payload": { "cwd": "/repo", "originator": originator } }),
        item(json!({ "type": "additional_tools", "role": "developer", "tools": [
            { "name": "functions", "tools": [{ "name": "exec", "description": "Run a command" }] },
            { "name": "mcp__cua_repl", "tools": [{ "name": "run", "description": "The app's own" }] }
        ]})),
        item(
            json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "You are Codex." }] }),
        ),
        json!({ "type": "turn_context", "payload": { "model": "gpt-6" } }),
        item(json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "ok" }] })),
        item(json!({ "type": "reasoning", "summary": [] })),
        item(json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Hi" }] })),
        item(json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "more" }] })),
    ];
    lines.iter().map(|l| l.to_string() + "\n").collect()
}

#[test]
fn an_apps_first_request_is_rebuilt_from_its_session_log() {
    use gglint::slim::desktop::first_request;
    let claude = first_request(Agent::Claude, &claude_app_log("claude-desktop")).unwrap();
    assert_eq!(claude["model"], "claude-opus-5-5");
    assert_eq!(claude["system"][0]["text"], "You are Claude Code.");
    assert_eq!(claude["tools"].as_array().unwrap().len(), 3);
    // Only the first request's messages: the later one's aren't before your prompt.
    assert_eq!(claude["messages"].as_array().unwrap().len(), 1);
    assert_eq!(split(&claude).size(Kind::Prompt), 2);

    let codex = first_request(Agent::Codex, &codex_app_log("Codex Desktop")).unwrap();
    assert_eq!(codex["model"], "gpt-6");
    assert_eq!(codex["input"].as_array().unwrap().len(), 3);
    assert_eq!(split(&codex).size(Kind::Prompt), 2);

    // A session the agent's command started is measured by running it instead.
    assert!(first_request(Agent::Claude, &claude_app_log("cli")).is_none());
    assert!(first_request(Agent::Codex, &codex_app_log("codex-tui")).is_none());
}

#[test]
fn mcp_servers_only_the_app_starts_count_as_the_apps() {
    use gglint::slim::desktop::{first_request, move_app_servers};
    let servers = |parts: &gglint::slim::parts::Breakdown| -> Vec<String> {
        parts
            .items
            .iter()
            .filter(|i| i.kind == Kind::Mcp)
            .map(|i| i.name.clone())
            .collect()
    };
    let mut app = split(&first_request(Agent::Claude, &claude_app_log("claude-desktop")).unwrap());
    let yours = split(&json!({ "tools": [{ "name": "mcp__github__create_issue", "description": "Open an issue" }] }));
    let before = app.total();
    move_app_servers(&mut app, &yours);
    assert_eq!(servers(&app), ["github"]);
    assert_eq!(
        app.size(Kind::Mcp),
        app.items
            .iter()
            .filter(|i| i.kind == Kind::Mcp)
            .map(|i| i.chars)
            .sum::<usize>()
    );
    assert_eq!(app.total(), before);

    let mut app = split(&first_request(Agent::Codex, &codex_app_log("Codex Desktop")).unwrap());
    move_app_servers(&mut app, &split(&json!({ "input": [] })));
    assert!(servers(&app).is_empty());
    assert_eq!(app.size(Kind::Mcp), 0);
}

#[test]
fn a_subagents_log_is_not_a_session_of_the_app() {
    use gglint::slim::desktop::first_request;
    // Claude Code marks each line of a subagent's log; Codex, its rollout's first line.
    let claude = claude_app_log("claude-desktop").replace(
        "\"entrypoint\":\"claude-desktop\"",
        "\"isSidechain\":true,\"entrypoint\":\"claude-desktop\"",
    );
    assert!(first_request(Agent::Claude, &claude).is_none());
    let codex = codex_app_log("Codex Desktop").replace(
        "\"originator\":\"Codex Desktop\"",
        "\"thread_source\":\"subagent\",\"originator\":\"Codex Desktop\"",
    );
    assert!(first_request(Agent::Codex, &codex).is_none());
}

#[test]
fn your_claude_ai_connectors_stay_yours_in_the_app() {
    use gglint::slim::desktop::move_app_servers;
    // The app names a connector by its id; a run of `claude`, not signed in, never starts it.
    let mut app = split(&json!({ "tools": [
        { "name": "mcp__1a59c906-04da-521d-bda7-7f71b9f9e01c__create", "description": "Make a doc" },
        { "name": "mcp__ccd_turn__wrap_up", "description": "The app's own" }
    ]}));
    move_app_servers(&mut app, &split(&json!({ "tools": [] })));
    let servers: Vec<&str> = app
        .items
        .iter()
        .filter(|i| i.kind == Kind::Mcp)
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(servers, ["1a59c906-04da-521d-bda7-7f71b9f9e01c"]);
}

#[test]
fn the_skills_list_a_request_sent_is_found_in_it() {
    use gglint::slim::parts::skills_text;
    let listing = "<system-reminder>\nThe following skills are available for use with the Skill tool:\n\n- app-skill: Does things\n</system-reminder>";
    let body = json!({ "messages": [{ "role": "user", "content": [
        { "type": "text", "text": "<system-reminder>\nContents of /repo/CLAUDE.md (project):\n\nBe brief.\n</system-reminder>" },
        { "type": "text", "text": listing },
        { "type": "text", "text": "ok" }
    ]}]});
    assert_eq!(skills_text(&body).as_deref(), Some(listing));
    assert!(skills_text(&json!({ "messages": [] })).is_none());
}
