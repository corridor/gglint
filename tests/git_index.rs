//! Reading git's index directly gives the same files as `git ls-files`.

mod common;

use std::process::Command;

use common::TempDir;

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// What `git ls-files` lists in `dir`, sorted.
fn ls_files(dir: &std::path::Path) -> Vec<String> {
    let mut files: Vec<String> = git(dir, &["ls-files", "-z"])
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

fn read(dir: &std::path::Path) -> Vec<String> {
    let mut files = gglint::git_index::tracked_files(dir, |_| true).expect("the index is read");
    files.sort();
    files
}

/// A repository with files at several depths, names with spaces and non-ASCII letters, and
/// long names that share a long start, as index version 4 compresses them.
fn repository(version: &str) -> TempDir {
    let dir = TempDir::new();
    git(dir.path(), &["init", "-q"]);
    for name in [
        "AGENTS.md",
        "packages/core/CLAUDE.md",
        "packages/core/src/a.ts",
        "packages/core/src/a_very_long_name_that_shares_its_start.ts",
        "packages/core/src/a_very_long_name_that_shares_its_start_too.ts",
        "docs/my rules/AGENTS.md",
        "paquetes/añadir/CLAUDE.md",
        ".claude/rules/x.md",
    ] {
        dir.write(name, "x\n");
    }
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["update-index", "--index-version", version]);
    git(dir.path(), &["commit", "-q", "-m", "x"]);
    dir
}

#[test]
fn reads_index_versions_2_3_and_4_as_git_does() {
    for version in ["2", "3", "4"] {
        let dir = repository(version);
        assert_eq!(read(dir.path()), ls_files(dir.path()), "index version {version}");
    }
}

#[test]
fn reads_a_subfolder_relative_to_it() {
    let dir = repository("2");
    let sub = dir.path().join("packages/core");
    assert_eq!(read(&sub), ls_files(&sub));
}

#[test]
fn reads_the_index_of_a_linked_worktree() {
    let dir = repository("2");
    let linked = TempDir::new();
    let path = linked.path().join("tree");
    git(dir.path(), &["worktree", "add", "-q", path.to_str().unwrap()]);
    assert_eq!(read(&path), ls_files(&path));
}

#[test]
fn includes_staged_files_and_skips_none_git_lists() {
    let dir = repository("2");
    dir.write("new/AGENTS.md", "x\n");
    git(dir.path(), &["add", "new/AGENTS.md"]);
    std::fs::remove_file(dir.path().join("AGENTS.md")).unwrap();
    assert_eq!(read(dir.path()), ls_files(dir.path()));
}

#[test]
fn gives_up_outside_a_repository() {
    let dir = TempDir::new();
    assert_eq!(gglint::git_index::tracked_files(dir.path(), |_| true), None);
}

#[test]
fn gives_up_on_a_split_index() {
    let dir = repository("2");
    git(dir.path(), &["update-index", "--split-index"]);
    assert_eq!(gglint::git_index::tracked_files(dir.path(), |_| true), None);
}

#[test]
fn reads_entries_with_extended_flags() {
    let dir = repository("3");
    dir.write("later/AGENTS.md", "x\n");
    // Intent to add is kept in an entry's extended flags.
    git(dir.path(), &["add", "-N", "later/AGENTS.md"]);
    assert_eq!(read(dir.path()), ls_files(dir.path()));
}

/// Real repositories, named by `GGLINT_INDEX_REPOS` (separated by `:`), read as git reads them.
#[test]
#[ignore = "needs clones; set GGLINT_INDEX_REPOS"]
fn reads_real_repositories_as_git_does() {
    let repos = std::env::var("GGLINT_INDEX_REPOS").expect("GGLINT_INDEX_REPOS");
    for repo in repos.split(':') {
        let repo = std::path::Path::new(repo);
        assert_eq!(read(repo), ls_files(repo), "{}", repo.display());
    }
}
