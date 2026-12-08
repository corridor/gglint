//! Which paths `gglint secrets` counts as the files of a coding agent.

use gglint::agent_files::{AGENT_FILES, is_agent_file, is_folder_file, personal_file};

/// Where a folder's sample file goes: under its first subfolder, or right in it.
fn folder_sample(path: &str, subfolders: &[&str]) -> String {
    match subfolders.first() {
        Some(sub) => format!("{path}/{sub}/deep/x.md"),
        None => format!("{path}/deep/x.md"),
    }
}

#[test]
fn every_agent_finds_its_files_at_the_root_and_nested() {
    for agent in AGENT_FILES {
        for name in agent.anywhere {
            assert!(is_agent_file(name), "{}: {name}", agent.name);
            assert!(
                is_agent_file(&format!("packages/app/{name}")),
                "{}: nested {name}",
                agent.name
            );
        }
        for path in agent.root {
            assert!(is_agent_file(path), "{}: {path}", agent.name);
            if !agent.anywhere.contains(path) {
                assert!(
                    !is_agent_file(&format!("packages/app/{path}")),
                    "{}: nested {path}",
                    agent.name
                );
            }
        }
        for folder in agent.folders {
            let sample = folder_sample(folder.path, folder.subfolders);
            assert!(is_agent_file(&sample), "{}: {sample}", agent.name);
            assert!(is_folder_file(&sample), "{}: {sample} is a folder file", agent.name);
            let nested = format!("apps/web/{sample}");
            if folder.anywhere {
                assert!(is_agent_file(&nested), "{}: {nested}", agent.name);
            }
        }
    }
}

#[test]
fn the_reported_misses_are_agent_files() {
    for path in [
        "packages/core/CLAUDE.md",
        ".claude/rules/x.md",
        "apps/cli/AGENTS.md",
        "src/main/daemon/AGENTS.md",
        ".claude/skills/deploy/run.sh",
        ".cursor/rules/backend/api.mdc",
        "packages/AGENTS.md",
        "apps/web/.cursor/rules/api/x.mdc",
        ".agents/skills/release/SKILL.md",
        ".github/agents/reviewer.agent.md",
        ".windsurf/workflows/deploy.md",
        ".clinerules/workflows/release.md",
        ".roo/rules-code/style.md",
        ".amazonq/rules/cdk.md",
        "services/api/WARP.md",
        "lib/.goosehints",
        ".aider.conf.yml",
    ] {
        assert!(is_agent_file(path), "{path}");
    }
}

#[test]
fn source_files_are_not_agent_files() {
    for path in [
        "src/main.rs",
        "README.md",
        "docs/CONVENTIONS.md",
        "site/.rules",
        "pkg/.github/workflows/ci.yml",
        ".github/workflows/ci.yml",
        "node_modules/x/README.md",
        ".claude/worktrees/feature/src/main.rs",
        "packages/app/.cursorrules",
        "AGENTS.md.bak",
    ] {
        assert!(!is_agent_file(path), "{path}");
    }
}

#[test]
fn files_named_at_any_depth_are_not_folder_files() {
    assert!(!is_folder_file("packages/AGENTS.md"));
    assert!(!is_folder_file(".mcp.json"));
}

#[test]
fn personal_files_are_found_at_the_root_only() {
    assert!(personal_file(".claude/settings.local.json").is_some());
    assert!(personal_file("apps/x/.claude/settings.local.json").is_none());
    assert!(personal_file("CLAUDE.md").is_none());
}
