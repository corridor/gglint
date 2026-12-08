//! The latency budgets: `gglint mcp` reading and comparing every coding agent's MCP config,
//! and `gglint secrets` on a large repository, which runs git, so it has a budget of its own.
//!
//! Timing needs an optimized build and the machine to itself, so this is ignored by
//! default:
//!
//! ```sh
//! cargo test --release --test latency -- --ignored --nocapture
//! ```

mod common;

use std::time::{Duration, Instant};

use common::TempDir;
use gglint::harness::{compare_mcp, read_mcp};

fn slowest(times: impl IntoIterator<Item = Duration>) -> Duration {
    times.into_iter().max().unwrap_or_default()
}

/// Every harness's MCP config, as in a repository set up for all of them.
fn mcp_repo() -> TempDir {
    let dir = TempDir::new();
    let mut json = String::from("{\n  \"mcpServers\": {\n");
    let mut opencode = String::from("{\n  \"mcp\": {\n");
    let mut toml = String::new();
    for n in 0..20 {
        opencode.push_str(&format!(
            "    \"server{n}\": {{ \"type\": \"local\", \"command\": [\"npx\", \"-y\", \"server{n}@1.0.0\"], \"environment\": {{ \"KEY\": \"{{env:KEY}}\" }} }},\n"
        ));
        json.push_str(&format!(
            "    \"server{n}\": {{ \"command\": \"npx\", \"args\": [\"-y\", \"server{n}@1.0.0\"], \"env\": {{ \"KEY\": \"${{KEY}}\" }} }},\n"
        ));
        toml.push_str(&format!(
            "[mcp_servers.server{n}]\ncommand = \"npx\"\nargs = [\"-y\", \"server{n}@1.0.0\"]\nenv_vars = [\"KEY\"]\n\n"
        ));
    }
    let docs = "    \"docs\": { \"url\": \"https://docs.example.com/mcp\" }\n  }\n}\n";
    json.push_str(docs);
    opencode.push_str(docs);
    dir.write(".mcp.json", &json);
    dir.write(".cursor/mcp.json", &json);
    dir.write(".codex/config.toml", toml);
    dir.write("opencode.json", opencode);
    dir
}

#[test]
#[ignore = "timing; run with --release"]
fn reads_and_compares_mcp_configs_within_budget() {
    let dir = mcp_repo();
    assert_eq!(read_mcp(dir.path()).len(), 4);

    let times: Vec<Duration> = (0..200)
        .map(|_| {
            let start = Instant::now();
            let configs = read_mcp(dir.path());
            let findings = compare_mcp(dir.path(), &configs);
            let elapsed = start.elapsed();
            assert_eq!(configs.iter().map(|config| config.servers.len()).sum::<usize>(), 83);
            // Codex is the only one without `docs`.
            assert_eq!(findings.len(), 1, "{findings:?}");
            elapsed
        })
        .collect();
    let slowest = slowest(times);
    eprintln!("slowest read and comparison of 4 files, 83 servers: {slowest:?}");
    assert!(slowest < Duration::from_millis(1), "slowest: {slowest:?}");
}

/// Runs git in `dir`, and fails the test if git does.
fn git(dir: &TempDir, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository of 20,000 committed files in 2,000 folders, 200 of them agent files at
/// various depths, as a large monorepo is.
fn large_repo() -> TempDir {
    let dir = TempDir::new();
    git(&dir, &["init", "-q"]);
    for folder in 0..2_000 {
        let base = format!("packages/p{}/src/m{folder}", folder % 50);
        for file in 0..10 {
            dir.write(&format!("{base}/f{file}.ts"), "export const x = 1;\n");
        }
        if folder % 10 == 0 {
            dir.write(&format!("packages/p{}/AGENTS.md", folder % 50), "Run the tests.\n");
            dir.write(&format!("{base}/.claude/rules/r{folder}.md"), "Be careful.\n");
        }
    }
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "x"]);
    dir
}

/// The slowest of 10 runs of `gglint secrets` with `args`, in `dir`, after one that warms the
/// file cache, as a repository someone is working in has.
fn slowest_secrets_run(dir: &TempDir, args: &[&str]) -> Duration {
    secrets_once(dir, args);
    slowest((0..10).map(|_| secrets_once(dir, args)))
}

/// How long one run of `gglint secrets` with `args` takes, in `dir`.
fn secrets_once(dir: &TempDir, args: &[&str]) -> Duration {
    let start = Instant::now();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gglint"))
        .arg("secrets")
        .args(args)
        .current_dir(dir.path())
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    elapsed
}

#[test]
#[ignore = "timing; run with --release"]
fn secrets_scans_a_large_repository_within_budget() {
    let dir = large_repo();
    let slowest = slowest_secrets_run(&dir, &[]);
    eprintln!("slowest full scan of 20,000 tracked files: {slowest:?}");
    assert!(slowest < Duration::from_millis(100), "slowest: {slowest:?}");
}

#[test]
#[ignore = "timing; run with --release"]
fn secrets_staged_within_budget() {
    let dir = large_repo();
    for n in 0..50 {
        dir.write(&format!("packages/p{n}/AGENTS.md"), "Run the tests twice.\n");
    }
    git(&dir, &["add", "."]);
    let slowest = slowest_secrets_run(&dir, &["--staged"]);
    eprintln!("slowest --staged scan of 50 staged agent files: {slowest:?}");
    assert!(slowest < Duration::from_millis(100), "slowest: {slowest:?}");
}
