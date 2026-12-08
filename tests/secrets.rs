//! `gglint secrets`.

mod common;

use std::process::Command;

use common::TempDir;

fn gglint(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gglint")).args(args).output().unwrap()
}

/// A GitHub token's shape without being one.
fn token() -> String {
    format!("ghp_{}", "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7aB3dE6gH9")
}

fn cursor_config(token: &str) -> String {
    format!(
        "{{\n  \"mcpServers\": {{\n    \"github\": {{\n      \"url\": \"https://api.githubcopilot.com/mcp/\",\n      \"headers\": {{ \"Authorization\": \"Bearer {token}\" }}\n    }}\n  }}\n}}\n"
    )
}

#[test]
fn reports_a_secret_by_place_and_never_prints_its_value() {
    let dir = TempDir::new();
    let token = token();
    dir.write(".cursor/mcp.json", cursor_config(&token));

    let output = gglint(&[
        "secrets".as_ref(),
        "--format".as_ref(),
        "lines".as_ref(),
        dir.path().as_os_str(),
    ]);

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.contains(".cursor/mcp.json:5:"), "{stdout}");
    assert!(stdout.contains("inline-secret"), "{stdout}");
    assert!(!stdout.contains(&token) && !stderr.contains(&token));
}

#[test]
fn a_repository_without_secrets_passes() {
    let dir = TempDir::new();
    dir.write(".cursor/mcp.json", cursor_config("${env:GITHUB_TOKEN}"));
    dir.write(
        ".codex/config.toml",
        "[mcp_servers.github]\nurl = \"https://x\"\nbearer_token_env_var = \"GITHUB_TOKEN\"\n",
    );
    dir.write(
        "CLAUDE.md",
        "Use ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx as an example.\n",
    );

    let output = gglint(&["secrets".as_ref(), dir.path().as_os_str()]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn fix_replaces_the_secret_with_the_agents_own_reference_and_is_idempotent() {
    let dir = TempDir::new();
    let path = dir.write(".cursor/mcp.json", cursor_config(&token()));

    let output = gglint(&["secrets".as_ref(), "--fix".as_ref(), dir.path().as_os_str()]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        cursor_config("${env:GITHUB_TOKEN}")
    );
    let again = gglint(&["secrets".as_ref(), "--fix".as_ref(), dir.path().as_os_str()]);
    assert!(again.status.success());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        cursor_config("${env:GITHUB_TOKEN}")
    );
}

#[test]
fn fix_leaves_a_secret_in_a_file_whose_agent_has_no_reference_syntax() {
    // Codex reads a whole value with keys of its own; Kilo Code and Zed read no variable in a
    // repository's file, and Kilo Code skips a file that has one.
    let header = format!("\"Authorization\": \"Bearer {}\"", token());
    for (file, text) in [
        (
            ".codex/config.toml",
            format!(
                "[mcp_servers.github]\nurl = \"https://x\"\nhttp_headers = {{ Authorization = \"Bearer {}\" }}\n",
                token()
            ),
        ),
        (
            "kilo.json",
            format!(
                "{{ \"mcp\": {{ \"github\": {{ \"type\": \"remote\", \"url\": \"https://x\", \"headers\": {{ {header} }} }} }} }}\n"
            ),
        ),
        (
            ".zed/settings.json",
            format!(
                "{{ \"context_servers\": {{ \"github\": {{ \"url\": \"https://x\", \"headers\": {{ {header} }} }} }} }}\n"
            ),
        ),
    ] {
        let dir = TempDir::new();
        let path = dir.write(file, &text);

        let output = gglint(&["secrets".as_ref(), "--fix".as_ref(), dir.path().as_os_str()]);

        assert_eq!(output.status.code(), Some(1), "{file}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "{file}");
    }
}

#[test]
fn agent_files_named_on_the_command_line_are_checked() {
    let dir = TempDir::new();
    let clean = dir.write(".cursor/mcp.json", "{}\n");
    let dirty = dir.write("CLAUDE.md", format!("key: {}\n", token()));

    let ok = gglint(&["secrets".as_ref(), clean.as_os_str()]);
    let bad = gglint(&[
        "secrets".as_ref(),
        "--format".as_ref(),
        "lines".as_ref(),
        dirty.as_os_str(),
    ]);

    assert!(ok.status.success());
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8(bad.stdout).unwrap().contains("CLAUDE.md:1:"));
}

#[test]
fn other_files_named_on_the_command_line_are_skipped_as_lint_staged_passes_them_all() {
    let dir = TempDir::new();
    let fixture = dir.write("tests/fixtures/login.json", "{\"password\": \"Test1234!\"}\n");
    let notes = dir.write("notes.md", format!("key: {}\n", token()));

    let output = gglint(&[
        "secrets".as_ref(),
        "--format".as_ref(),
        "lines".as_ref(),
        fixture.as_os_str(),
        notes.as_os_str(),
    ]);

    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
}

#[test]
fn an_agent_file_named_by_its_full_path_gets_its_agents_fix() {
    let dir = TempDir::new();
    let file = dir.write(".cursor/mcp.json", cursor_config(&token()));

    let output = gglint(&["secrets".as_ref(), "--fix".as_ref(), file.as_os_str()]);

    assert!(output.status.success());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        cursor_config("${env:GITHUB_TOKEN}")
    );
}

#[test]
fn a_path_that_doesnt_exist_is_an_error_not_a_pass() {
    let dir = TempDir::new();
    let missing = dir.path().join("no-such-repo");

    let output = gglint(&["secrets".as_ref(), missing.as_os_str()]);

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("no-such-repo"));
}

#[test]
fn staged_checks_only_what_is_staged() {
    let dir = TempDir::new();
    let git = |args: &[&str]| {
        let status = Command::new("git").args(args).current_dir(dir.path()).status().unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    dir.write(".cursor/mcp.json", cursor_config(&token()));

    let unstaged = gglint(&["secrets".as_ref(), "--staged".as_ref(), dir.path().as_os_str()]);
    git(&["add", ".cursor/mcp.json"]);
    let staged = gglint(&["secrets".as_ref(), "--staged".as_ref(), dir.path().as_os_str()]);

    assert!(unstaged.status.success());
    assert_eq!(staged.status.code(), Some(1));
}

/// Runs git in `dir`, and fails the test if git does.
fn git(dir: &TempDir, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn staged_checks_the_copy_in_the_commit_not_the_one_on_disk() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    let clean = cursor_config("${env:GITHUB_TOKEN}");

    // Staged with a secret, then fixed on disk only: the commit would still have it.
    dir.write(".cursor/mcp.json", cursor_config(&token()));
    git(&dir, &["add", ".cursor/mcp.json"]);
    dir.write(".cursor/mcp.json", &clean);
    let staged_secret = gglint(&["secrets".as_ref(), "--staged".as_ref(), dir.path().as_os_str()]);

    // Staged clean, with a secret only on disk: the commit is fine.
    dir.write(".cursor/mcp.json", &clean);
    git(&dir, &["add", ".cursor/mcp.json"]);
    dir.write(".cursor/mcp.json", cursor_config(&token()));
    let disk_secret = gglint(&["secrets".as_ref(), "--staged".as_ref(), dir.path().as_os_str()]);

    assert_eq!(staged_secret.status.code(), Some(1));
    assert!(disk_secret.status.success());
}

#[test]
fn staged_finds_files_under_a_root_below_the_top_of_the_repository() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write("app/.cursor/mcp.json", cursor_config(&token()));
    git(&dir, &["add", "."]);

    let output = gglint(&[
        "secrets".as_ref(),
        "--staged".as_ref(),
        "--format".as_ref(),
        "lines".as_ref(),
        dir.path().join("app").as_os_str(),
    ]);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains(".cursor/mcp.json:5:")
    );
}

#[test]
fn staged_and_fix_cannot_be_combined() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);

    let output = gglint(&[
        "secrets".as_ref(),
        "--staged".as_ref(),
        "--fix".as_ref(),
        dir.path().as_os_str(),
    ]);

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("git add"));
}

#[test]
fn staged_and_a_file_list_cannot_be_combined() {
    let dir = TempDir::new();
    let file = dir.write("a.json", "{}\n");

    let output = gglint(&["secrets".as_ref(), "--staged".as_ref(), file.as_os_str()]);

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("use one"));
}

#[test]
fn hook_installs_into_husky_once_and_prints_lines_for_lefthook() {
    let dir = TempDir::new();
    dir.write(".husky/pre-commit", "npx lint-staged\n");

    let first = gglint(&["hook".as_ref(), dir.path().as_os_str()]);
    let second = gglint(&["hook".as_ref(), dir.path().as_os_str()]);
    let print = gglint(&["hook".as_ref(), "print".as_ref(), "--tool=lefthook".as_ref()]);

    assert!(first.status.success() && second.status.success());
    let script = std::fs::read_to_string(dir.path().join(".husky/pre-commit")).unwrap();
    assert!(script.starts_with("npx lint-staged\n"));
    assert_eq!(script.matches("secrets --staged").count(), 1, "{script}");
    let stdout = String::from_utf8(print.stdout).unwrap();
    assert!(
        stdout.contains("gglint-secrets:") && stdout.contains("secrets --staged"),
        "{stdout}"
    );
}

/// `gglint secrets --format lines` in `dir`, with `extra` arguments before the path.
fn lines(dir: &TempDir, extra: &[&str]) -> (Option<i32>, String) {
    let mut args: Vec<&std::ffi::OsStr> = vec!["secrets".as_ref(), "--format".as_ref(), "lines".as_ref()];
    args.extend(extra.iter().map(|arg| std::ffi::OsStr::new(*arg)));
    args.push(dir.path().as_os_str());
    let output = gglint(&args);
    (output.status.code(), String::from_utf8(output.stdout).unwrap())
}

/// Claude Code's personal settings, with no secret in them.
const LOCAL_SETTINGS: &str = "{\n  \"permissions\": { \"allow\": [\"Bash(ls)\"] }\n}\n";

#[test]
fn a_personal_agent_file_that_is_staged_fails_the_hook() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".claude/settings.local.json", LOCAL_SETTINGS);
    git(&dir, &["add", "."]);

    let (code, stdout) = lines(&dir, &["--staged"]);

    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains(".claude/settings.local.json:1:1  local-file"),
        "{stdout}"
    );
}

#[test]
fn a_committed_personal_agent_file_fails_and_fix_doesnt_untrack_it() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".codex/auth.json", "{}\n");
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "x"]);

    let (code, stdout) = lines(&dir, &[]);
    let table = gglint(&["secrets".as_ref(), dir.path().as_os_str()]);
    let (fixed_code, _) = lines(&dir, &["--fix"]);

    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("local-file  ") && stdout.contains("is in git"),
        "{stdout}"
    );
    let table = String::from_utf8(table.stdout).unwrap();
    assert!(table.contains("git rm --cached .codex/auth.json"), "{table}");
    // Ignoring a file doesn't take it out of git: that's `git rm --cached`, left to the user.
    assert_eq!(fixed_code, Some(1));
}

#[test]
fn a_personal_agent_file_git_doesnt_ignore_is_a_warning_that_fix_resolves() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".gitignore", "target/\n");
    dir.write(".claude/settings.local.json", LOCAL_SETTINGS);

    let (code, stdout) = lines(&dir, &[]);
    let (fixed_code, _) = lines(&dir, &["--fix"]);
    let (after_code, after) = lines(&dir, &[]);

    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("local-file") && stdout.contains("warning"), "{stdout}");
    assert_eq!(fixed_code, Some(0));
    let gitignore = std::fs::read_to_string(dir.path().join(".gitignore")).unwrap();
    assert_eq!(gitignore, "target/\n.claude/settings.local.json\n");
    assert_eq!((after_code, after.as_str()), (Some(0), ""));
}

#[test]
fn an_ignored_personal_agent_file_is_fine() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".gitignore", ".claude/settings.local.json\n");
    dir.write(".claude/settings.local.json", LOCAL_SETTINGS);

    assert_eq!(lines(&dir, &[]), (Some(0), String::new()));
}

#[test]
fn a_secret_in_an_ignored_file_is_a_warning_that_doesnt_fail() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".gitignore", ".cursor/\n");
    dir.write(".cursor/mcp.json", cursor_config(&token()));

    let (code, stdout) = lines(&dir, &[]);

    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("warning") && stdout.contains("gitignored"), "{stdout}");
}

#[test]
fn skips_dependencies_installed_inside_an_agent_folder() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".gitignore", "node_modules/\n.venv/\n");
    dir.write(".claude/skills/pdf/SKILL.md", "Read PDFs.\n");
    for folder in ["node_modules/lib", ".venv/lib"] {
        dir.write(
            &format!(".claude/skills/pdf/{folder}/index.md"),
            format!("key: {}\n", token()),
        );
    }

    let (code, stdout) = lines(&dir, &[]);

    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn a_secret_in_a_gitignored_file_says_so_and_codex_gets_its_own_advice() {
    let dir = TempDir::new();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    dir.write(".gitignore", ".codex\n");
    dir.write(
        ".codex/config.toml",
        format!(
            "[mcp_servers.refero]\nurl = \"https://x\"\n[mcp_servers.refero.http_headers]\nAuthorization = \"Bearer {}\"\n",
            "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7"
        ),
    );
    dir.write(".cursor/mcp.json", cursor_config(&token()));

    let output = gglint(&[
        "secrets".as_ref(),
        "--format".as_ref(),
        "lines".as_ref(),
        dir.path().as_os_str(),
    ]);

    let stdout = String::from_utf8(output.stdout).unwrap();
    let codex = stdout.lines().find(|line| line.contains(".codex/config.toml")).unwrap();
    let cursor = stdout.lines().find(|line| line.contains(".cursor/mcp.json")).unwrap();
    assert!(codex.contains("gitignored"), "{stdout}");
    assert!(!cursor.contains("gitignored"), "{stdout}");

    let table = gglint(&["secrets".as_ref(), dir.path().as_os_str()]);
    let table = String::from_utf8(table.stdout).unwrap();
    assert!(
        table.contains("bearer_token_env_var") && table.contains("env_http_headers"),
        "{table}"
    );
}

#[test]
fn an_agent_that_reads_no_variable_in_its_file_isnt_told_to_read_one() {
    for (file, advice) in [
        (
            ".junie/mcp/mcp.json",
            "Junie reads no environment variable in this file that gglint knows of, so keep the server in your own Junie config, out of the repository; rotate it",
        ),
        (
            ".kimi-code/mcp.json",
            "keep the server in your own Kimi Code config, out of the repository, or name the variable holding the Bearer token in `bearerTokenEnvVar`; rotate it",
        ),
    ] {
        let dir = TempDir::new();
        dir.write(file, cursor_config(&token()));

        let table = gglint(&["secrets".as_ref(), dir.path().as_os_str()]);
        let table = String::from_utf8(table.stdout).unwrap();

        assert!(table.contains(advice), "{file}: {table}");
        assert!(!table.contains("environment variable instead"), "{file}: {table}");
    }
}

/// Text with the mix of a credential's characters, `length` long, that is nothing else.
fn filler(length: usize) -> String {
    let alphabet = b"aB3dE6gH9jK2mN5pQ8sT1vW4yZ7";
    (0..length).map(|i| alphabet[i % alphabet.len()] as char).collect()
}

#[test]
fn no_planted_value_reaches_any_output_in_any_format_or_after_fix() {
    let planted = [
        format!("ghp_{}", filler(36)),
        format!("sk-ant-{}", filler(40)),
        format!("AKIA{}", "ABCDEFGH23456789"),
        format!("xoxb-{}", filler(24)),
        "Zx9Qw3Er7Ty1Uo5P".to_string(),
        format!("sk-{}", filler(40)),
        "Qw7Er5Ty3Ui1Op9".to_string(),
        filler(32),
        "Pg4Lk8Mn2Bv6Cx0".to_string(),
    ];
    let dir = TempDir::new();
    dir.write(
        ".cursor/mcp.json",
        format!(
            "{{\n  \"mcpServers\": {{\n    \"one\": {{\n      \"url\": \"https://x\",\n      \"env\": {{\n        \"GITHUB_TOKEN\": \"{}\",\n        \"ANTHROPIC_API_KEY\": \"{}\",\n        \"AWS_ACCESS_KEY_ID\": \"{}\",\n        \"SLACK_TOKEN\": \"{}\",\n        \"password\": \"{}\"\n      }}\n    }}\n  }}\n}}\n",
            planted[0], planted[1], planted[2], planted[3], planted[4]
        ),
    );
    dir.write(
        "CLAUDE.md",
        format!("Never commit {} or\n-----BEGIN PRIVATE KEY-----\n", planted[5]),
    );
    dir.write(
        ".mcp.json",
        format!(
            "{{\n  \"mcpServers\": {{\n    \"db\": {{\n      \"command\": \"db-mcp\",\n      \"env\": {{ \"DATABASE_URL\": \"postgresql://admin:{}@db.internal/app\" }}\n    }}\n  }}\n}}\n",
            planted[6]
        ),
    );
    dir.write(
        ".claude/settings.json",
        format!(
            "{{\n  \"permissions\": {{\n    \"allow\": [\n      \"Bash(curl -H \\\"Authorization: Bearer {}\\\" https://api.example.org)\",\n      \"Bash(PGPASSWORD={} psql -h db.internal)\"\n    ]\n  }}\n}}\n",
            planted[7], planted[8]
        ),
    );

    let mut runs: Vec<Vec<&str>> = ["table", "lines", "github", "sarif", "markdown"]
        .iter()
        .map(|format| vec!["secrets", "--format", format])
        .collect();
    runs.push(vec!["secrets", "--fix"]);
    runs.push(vec!["secrets", "--fix", "--format", "github"]);
    for args in runs {
        let mut command: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsStr::new).collect();
        command.push(dir.path().as_os_str());
        let output = gglint(&command);
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!printed.is_empty(), "{args:?} printed nothing");
        for value in &planted {
            assert!(!printed.contains(value), "{args:?} printed a planted value");
            assert!(
                !printed.contains(&value[value.len() - 10..]),
                "{args:?} printed the end of a planted value"
            );
        }
    }
}

/// `major.minor.patch` as numbers, to compare versions.
fn version(text: &str) -> (u32, u32, u32) {
    let mut parts = text.split('.').map(|part| part.parse::<u32>().unwrap());
    (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap())
}

#[test]
fn the_hooks_and_the_action_pin_one_release_no_older_than_this_one() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let hooks = std::fs::read_to_string(root.join(".pre-commit-hooks.yaml")).unwrap();
    let action = std::fs::read_to_string(root.join("action.yml")).unwrap();

    // Without a version, uvx can run an older gglint it has cached, without `secrets`.
    let entries: Vec<&str> = hooks
        .lines()
        .filter_map(|line| line.trim().strip_prefix("entry: "))
        .collect();
    let mut pins: Vec<&str> = entries
        .iter()
        .map(|entry| {
            let pinned = entry.strip_prefix("uvx gglint@");
            pinned
                .unwrap_or_else(|| panic!("not pinned: {entry}"))
                .split(' ')
                .next()
                .unwrap()
        })
        .collect();
    let version_input = action.split("  version:").nth(1).unwrap();
    let action_pin = version_input
        .lines()
        .find_map(|line| line.trim().strip_prefix("default: "))
        .unwrap();
    pins.push(action_pin.trim_matches('"'));

    assert_eq!(entries.len(), 2);
    assert!(pins.iter().all(|pin| *pin == pins[0]), "{pins:?}");
    assert!(version(pins[0]) >= version(env!("CARGO_PKG_VERSION")), "{pins:?}");
}

/// Each agent's personal files, which its docs say to keep out of git, as `local-file` reports
/// them: one per agent that has one.
const PERSONAL_FILES: &[&str] = &[
    ".claude/settings.local.json",
    "CLAUDE.local.md",
    ".claude/.credentials.json",
    ".codex/auth.json",
    ".github/copilot/settings.local.json",
    ".factory/settings.local.json",
    ".gemini/.env",
    ".qoder/settings.local.json",
    ".qwen/.env",
    ".continue/.env",
];

#[test]
fn every_agents_personal_files_fail_when_staged() {
    for file in PERSONAL_FILES {
        let dir = TempDir::new();
        git(&dir, &["init", "-q"]);
        dir.write(file, "{}\n");
        git(&dir, &["add", "."]);

        let (code, stdout) = lines(&dir, &["--staged"]);

        assert_eq!(code, Some(1), "{file}: {stdout}");
        assert!(stdout.contains(&format!("{file}:1:1  local-file")), "{file}: {stdout}");
    }
}

/// The settings, hooks, rules and commands of each agent, other than MCP config files.
const OTHER_AGENT_FILES: &[&str] = &[
    ".claude/commands/deploy.md",
    ".cursor/cli.json",
    ".cursor/commands/deploy.md",
    ".opencode/agents/deploy.md",
    ".opencode/agent/deploy.md",
    ".opencode/commands/deploy.md",
    ".opencode/command/deploy.md",
    ".agents/rules/deploy.md",
    ".agents/workflows/deploy.md",
    ".agent/rules/deploy.md",
    ".agent/workflows/deploy.md",
    ".github/copilot/settings.json",
    ".github/hooks/deploy.json",
    ".factory/settings.json",
    ".factory/droids/deploy.md",
    ".factory/commands/deploy.md",
    ".gemini/commands/deploy.toml",
    ".kiro/hooks/deploy.json",
    ".kiro/hooks/deploy.kiro.hook",
    ".qwen/commands/deploy.md",
    ".trae/rules/project_rules.md",
    ".continue/models/deploy.yaml",
    ".continue/mcpServers/deploy.yml",
];

#[test]
fn reads_every_agents_settings_hooks_rules_and_commands() {
    for file in OTHER_AGENT_FILES {
        let dir = TempDir::new();
        dir.write(file, format!("{{ \"note\": \"{}\" }}\n", token()));

        let (code, stdout) = lines(&dir, &[]);

        assert_eq!(code, Some(1), "{file}: {stdout}");
        assert!(stdout.contains(&format!("{file}:1:")), "{file}: {stdout}");
    }
}

#[test]
fn a_command_saved_by_another_agent_names_that_agent() {
    let dir = TempDir::new();
    dir.write(
        ".qoder/settings.local.json",
        format!(
            "{{\n  \"permissions\": {{ \"allow\": [\"Bash(curl -H 'Authorization: Bearer {}' https://x)\"] }}\n}}\n",
            filler(32)
        ),
    );

    let output = gglint(&["secrets".as_ref(), dir.path().as_os_str()]);

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("if Qoder saved the command"), "{stdout}");
    assert!(!stdout.contains("/permissions"), "{stdout}");
}

/// The `files` pattern of the hook `id` in `.pre-commit-hooks.yaml`.
fn hook_files_pattern(id: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    // Checked out with `\r\n` line ends on Windows.
    let hooks = std::fs::read_to_string(root.join(".pre-commit-hooks.yaml"))
        .unwrap()
        .replace("\r\n", "\n");
    hooks
        .split(&format!("\n- id: {id}\n"))
        .nth(1)
        .and_then(|hook| hook.lines().find_map(|line| line.trim().strip_prefix("files: ")))
        .unwrap()
        .trim_matches('\'')
        .to_string()
}

#[test]
fn the_pre_commit_pattern_is_written_from_the_table() {
    let expected = gglint::agent_files::pre_commit_pattern();
    assert_eq!(
        hook_files_pattern("gglint-secrets"),
        expected,
        "paste this into the gglint-secrets hook in .pre-commit-hooks.yaml:\n  files: '{expected}'"
    );
}

#[test]
fn the_pre_commit_hook_passes_exactly_the_files_gglint_secrets_reads() {
    let pattern = regex_lite::Regex::new(&hook_files_pattern("gglint-secrets")).unwrap();
    let samples = gglint::agent_files::root_files()
        .map(str::to_string)
        .chain(gglint::agent_files::folder_paths().flat_map(|(folder, _)| {
            [
                format!("{folder}/deploy.md"),
                format!("{folder}/team/run.sh"),
                format!("apps/web/{folder}/x.md"),
            ]
        }))
        .chain(
            PERSONAL_FILES
                .iter()
                .chain(OTHER_AGENT_FILES)
                .map(|file| file.to_string()),
        )
        .chain(
            [
                "packages/core/CLAUDE.md",
                "apps/cli/AGENTS.md",
                "lib/.goosehints",
                "src/main.rs",
                "README.md",
                "pkg/.github/workflows/ci.yml",
                ".github/workflows/ci.yml",
                "packages/app/.cursorrules",
                ".claude/worktrees/x/src/main.rs",
                "AGENTS.md.bak",
                "docs/CONVENTIONS.md",
            ]
            .map(str::to_string),
        );
    for file in samples {
        assert_eq!(
            pattern.is_match(&file),
            gglint::agent_files::is_agent_file(&file),
            "the hook and gglint secrets disagree on {file}"
        );
    }
}

#[test]
fn the_mcp_pre_commit_hook_runs_when_any_mcp_config_file_changes() {
    let pattern = regex_lite::Regex::new(&hook_files_pattern("gglint-mcp")).unwrap();

    for harness in gglint::harness::HARNESSES {
        for file in harness.mcp_files() {
            assert!(pattern.is_match(file), "the hook doesn't run for {file}");
        }
    }
}

/// The files the review bots found `gglint secrets` passing without reading.
const NESTED_AGENT_FILES: &[&str] = &[
    "packages/core/CLAUDE.md",
    ".claude/rules/x.md",
    "apps/cli/AGENTS.md",
    "src/main/daemon/AGENTS.md",
    ".claude/skills/deploy/run.sh",
    ".cursor/rules/backend/api.mdc",
    "packages/AGENTS.md",
];

/// A git repository with a token in each of `files`, committed.
fn repository_with_tokens(files: &[&str]) -> TempDir {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    for file in files {
        dir.write(file, format!("key: {}\n", token()));
    }
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "x"]);
    dir
}

/// The `path:line` of each finding in `lines` output, from `dir`.
fn places(dir: &TempDir, stdout: &str) -> std::collections::BTreeSet<String> {
    let prefix = format!("{}{}", dir.path().display(), std::path::MAIN_SEPARATOR);
    stdout
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(|place| place.trim_start_matches(&prefix).trim_start_matches("./"))
        .map(|place| place.rsplit_once(':').map_or(place, |(path, _)| path).to_string())
        .collect()
}

#[test]
fn finds_secrets_in_nested_agent_files() {
    let dir = repository_with_tokens(NESTED_AGENT_FILES);

    let (code, stdout) = lines(&dir, &[]);

    assert_eq!(code, Some(1));
    for file in NESTED_AGENT_FILES {
        assert!(stdout.contains(&format!("{file}:1:")), "{file} not reported: {stdout}");
    }
}

#[test]
fn the_three_scopes_agree() {
    let dir = repository_with_tokens(NESTED_AGENT_FILES);
    for file in NESTED_AGENT_FILES {
        dir.write(file, format!("key: {}\nmore\n", token()));
    }
    git(&dir, &["add", "."]);

    let (_, full) = lines(&dir, &[]);
    let (_, staged) = lines(&dir, &["--staged"]);
    let listed = Command::new(env!("CARGO_BIN_EXE_gglint"))
        .args(["secrets", "--format", "lines"])
        .args(NESTED_AGENT_FILES)
        .current_dir(dir.path())
        .output()
        .unwrap();
    let listed = String::from_utf8(listed.stdout).unwrap();

    assert_eq!(places(&dir, &full).len(), NESTED_AGENT_FILES.len(), "{full}");
    assert_eq!(
        places(&dir, &full),
        places(&dir, &staged),
        "full: {full}\nstaged: {staged}"
    );
    assert_eq!(
        places(&dir, &full),
        places(&dir, &listed),
        "full: {full}\nlisted: {listed}"
    );
}

#[test]
fn skips_binary_files_in_agent_folders() {
    let logo = format!("PNG\0\0\0key: {}\n", token());
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".claude/skills/x/logo.png", logo);
    git(&dir, &["add", "."]);

    let (code, stdout) = lines(&dir, &[]);

    assert_eq!(code, Some(0), "{stdout}");
}

#[test]
fn scans_a_subfolder_of_a_repository() {
    let dir = repository_with_tokens(&["packages/web/AGENTS.md", "packages/api/AGENTS.md"]);

    let output = gglint(&[
        "secrets".as_ref(),
        "--format".as_ref(),
        "lines".as_ref(),
        dir.path().join("packages/web").as_os_str(),
    ]);

    // The folder is printed as given, joined to the file with `\` on Windows.
    let stdout = String::from_utf8(output.stdout).unwrap().replace('\\', "/");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stdout.contains("packages/web/AGENTS.md:1:"), "{stdout}");
}

#[test]
fn reads_paths_with_spaces_and_unicode() {
    let files = ["docs/my rules/AGENTS.md", "paquetes/añadir/CLAUDE.md"];
    let dir = repository_with_tokens(&files);

    let (_, stdout) = lines(&dir, &[]);

    for file in files {
        assert!(stdout.contains(&format!("{file}:1:")), "{file}: {stdout}");
    }
}

#[test]
fn skips_tracked_files_deleted_from_disk() {
    let dir = repository_with_tokens(&["apps/x/AGENTS.md"]);
    std::fs::remove_file(dir.path().join("apps/x/AGENTS.md")).unwrap();

    let output = gglint(&["secrets".as_ref(), dir.path().as_os_str()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(!stderr.contains("error"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn walks_without_git_and_does_not_follow_folder_links() {
    let dir = TempDir::new();
    dir.write("apps/a/AGENTS.md", format!("key: {}\n", token()));
    dir.write("apps/a/.cursor/rules/style.md", "be kind\n");
    std::os::unix::fs::symlink("..", dir.path().join("apps/a/.cursor/rules/loop")).unwrap();

    let (code, stdout) = lines(&dir, &[]);

    assert_eq!(code, Some(1));
    assert!(stdout.contains("apps/a/AGENTS.md:1:"), "{stdout}");
}

#[test]
fn finds_an_untracked_root_agent_file() {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    dir.write(".claude/settings.local.json", LOCAL_SETTINGS);

    let (_, stdout) = lines(&dir, &[]);

    assert!(stdout.contains(".claude/settings.local.json"), "{stdout}");
}
