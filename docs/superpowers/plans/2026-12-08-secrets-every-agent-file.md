# gglint secrets: every agent file, at any depth — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `gglint secrets` reads every file a coding agent loads from a repository, at any depth, for more agents, within 100 ms, and ships as 0.7.0.

**Architecture:** A new table of every agent's files (MCP agents and secrets-only agents alike) feeds one matcher, `is_agent_file`. The full scan lists tracked files with `git ls-files -z --cached` plus the root paths on disk, `--staged` and hook file lists filter through the same matcher, and the pre-commit pattern and docs are checked against the table by tests.

**Tech Stack:** Rust 2024, std only (no new dependencies), git CLI, existing integration tests in `tests/`.

**Spec:** `docs/superpowers/specs/2026-12-08-secrets-every-agent-file-design.md`

## Global Constraints

- No new crates in `Cargo.toml`.
- Full scan under 100 ms on a large repository; `--staged` under 20 ms (release build, warm cache).
- `gglint mcp`, its roster (`HARNESSES`, 21 agents) and its output do not change.
- Only agent files are read, never source code at large.
- Files over 1 MiB are not read (`MAX_FILE_SIZE`, unchanged). A file inside an agent folder is read when it has no NUL byte in its first 8 KiB.
- General code, no one-off special cases; every list of files lives in the table only.
- main is protected: everything lands through a PR, merged with squash; commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

- `gglint secrets packages/web` run on a subfolder of a git repository: `git ls-files` paths are relative to that folder, and files are found and printed relative to it. Test in Task 3.
- Paths with spaces or non-ASCII names (`docs/my rules/AGENTS.md`): `-z` output is split on NUL, never on newlines. Test in Task 3.
- A tracked file deleted from the working tree: skipped without an error. Test in Task 3.
- A symlinked folder (`.cursor/rules -> ../shared/rules`) in the non-git fallback walk: directory symlinks are not followed, so no loop. Test in Task 3.
- Common non-agent names: `CONVENTIONS.md`, `.rules` and `.github` count only at the root (or only with the agent subfolder), so a docs site or a package README tree is not swept in. Test in Task 2.

---

### Task 1: Confirm where each agent keeps its files

**Files:**
- Modify: `docs/superpowers/specs/2026-12-08-secrets-every-agent-file-design.md` (the "Agents added" table and the list under it)

**Interfaces:**
- Produces: the confirmed table Task 2 encodes, each row with a link to the vendor doc page that shows it, and a column saying whether the agent loads its instruction file from subfolders (any depth) or only the root.

- [ ] **Step 1:** For each agent in the spec table and each addition to an existing row, find the vendor's current documentation (WebSearch, inline, no subagents) and record the paths it shows, with the link.
- [ ] **Step 2:** Drop any path no doc shows; add paths the docs show that the spec missed. Mark which instruction files load at any depth (expected: `AGENTS.md`, `AGENTS.override.md`, `CLAUDE.md`, `CLAUDE.local.md`, `GEMINI.md`, `WARP.md`, `.goosehints`; Cursor and Windsurf rule folders at any depth).
- [ ] **Step 3:** Commit: `git commit -am "Design: confirm each agent's files against its docs"`

### Task 2: The agent-file table and the matcher

**Files:**
- Create: `src/agent_files.rs` (register in `src/lib.rs` as `pub mod agent_files;`)
- Modify: `src/harness/agents.rs` (remove `other_files`, `rule_directories`, `personal_files` from `Agent` and every row), `src/harness/mod.rs:140-153` (remove their accessors), `src/secrets.rs:26-73` (remove `OTHER_AGENTS_FILES`, `agent_files`, `agent_directories`, `personal_files`, `settings_owner` in favour of the new module)
- Test: `tests/agent_files.rs` (new)

**Interfaces:**
- Produces, in `gglint::agent_files`:
  - `pub struct AgentFiles { pub name: &'static str, pub anywhere: &'static [&'static str], pub root: &'static [&'static str], pub folders: &'static [Folder], pub personal: &'static [(&'static str, &'static str)], pub saves_commands: &'static [&'static str] }` — `anywhere`: file names matched at any depth; `root`: paths matched only at the root (each MCP agent's MCP files come from `Harness::mcp_files()` and are added by the matcher, not repeated here); `saves_commands`: the settings files the agent saves allowed commands to (what `settings_owner` answered).
  - `pub struct Folder { pub path: &'static str, pub anywhere: bool, pub subfolders: &'static [&'static str] }` — `path` such as `.claude` or `.github/instructions`; `anywhere` false for folders that only count at the root (`.github/...`, `.vscode`, `.zed`); empty `subfolders` means every file below `path`.
  - `pub const AGENT_FILES: &[AgentFiles]` — every MCP agent plus the secrets-only ones from Task 1, in report order.
  - `pub fn is_agent_file(relative: &str) -> bool` — `relative` uses `/`; built once into a `OnceLock` lookup (a `HashSet` of `anywhere` names, a `HashSet` of root paths, folders keyed by their first component), so each call is a few hash lookups and a walk over the path's components.
  - `pub fn is_folder_file(relative: &str) -> bool` — true when the match came from a folder (callers apply the text check only to these).
  - `pub fn personal_file(relative: &str) -> Option<&'static str>` — the description, matched at the root only.
  - `pub fn settings_owner(relative: &str) -> Option<&'static AgentFiles>`.

- [ ] **Step 1: Write the failing tests** in `tests/agent_files.rs`:
  - `every_agent_finds_its_files_at_the_root_and_nested`: for every `AgentFiles`, every `anywhere` name matches at the root and under `packages/app/`; every `root` path matches at the root and does not under `packages/app/`; for every folder, `{path}/{sub}/x.md` (first subfolder, or `x.md` when none) matches, and under `apps/web/` too exactly when `anywhere`.
  - `the_reported_misses_are_agent_files`: `assert!` each of `packages/core/CLAUDE.md`, `.claude/rules/x.md`, `apps/cli/AGENTS.md`, `src/main/daemon/AGENTS.md`, `.claude/skills/deploy/run.sh`, `.cursor/rules/backend/api.mdc`, `packages/AGENTS.md`.
  - `source_files_are_not_agent_files`: `assert!(!...)` for `src/main.rs`, `README.md`, `docs/CONVENTIONS.md`, `site/.rules`, `pkg/.github/workflows/ci.yml`, `node_modules/x/README.md`.
  - `personal_files_are_found_at_the_root_only`: `.claude/settings.local.json` → `Some(_)`, `apps/x/.claude/settings.local.json` → `None`.
- [ ] **Step 2:** Run `cargo test --test agent_files` — expected: compile error, module missing.
- [ ] **Step 3:** Implement `src/agent_files.rs`, moving every existing `other_files`, `rule_directories` and `personal_files` entry from `agents.rs` into it (no coverage lost: today's paths are a subset), then the Task 1 additions. Point `secrets.rs` at the new functions; `is_agent_file` in `secrets.rs:921` becomes a call to the new one.
- [ ] **Step 4:** Run `cargo test` — expected: all pass, including the existing `tests/secrets.rs` and `tests/agents.rs` (fix the hook-pattern test's imports to the new module; its pattern assertions are rewritten in Task 4).
- [ ] **Step 5:** `cargo clippy --all-targets -- -D warnings && cargo fmt --check`, then commit: `Read every agent's files from one table, for more agents`.

### Task 3: Listing the files, the same way for every scope

**Files:**
- Modify: `src/secrets.rs:912-1100` (`wanted_in_directory`, `known_files`, `agent_file_in`, the `Scope` arms of `scan_files`)
- Test: `tests/secrets.rs`

**Interfaces:**
- Consumes: `agent_files::{is_agent_file, is_folder_file, personal_file}`.
- Produces: `fn listed_files(root: &Path) -> BTreeSet<PathBuf>` (private) — `git -C root ls-files -z --cached` split on NUL and filtered by `is_agent_file`, unioned with the root paths (`root`, `anywhere` names and the files under `anywhere`/root folders found by a non-following `read_dir` walk of each agent folder at the root, which catches untracked and gitignored files there as today); when git fails (not a repository), a walk of `root` that skips `.git`, `node_modules`, `target`, `vendor`, `dist`, `build`, and does not follow directory symlinks. `fn is_text(path: &Path) -> bool` — no NUL in the first 8 KiB.
- `Scope::Known` uses `listed_files`; `Scope::Staged` filters `staged_files` with `is_agent_file`; `Scope::Files` takes a path relative to the current directory (stripping it from an absolute path) and matches it with `is_agent_file`, falling back to today's suffix logic for root paths outside the current directory. Folder files go through `is_text` in every scope.

- [ ] **Step 1: Write the failing tests** in `tests/secrets.rs`, each in a `git init` temp repo with a fake token (use the token fixture the file already uses) committed in the named file:
  - `finds_secrets_in_nested_agent_files`: the seven paths from Task 2's `the_reported_misses_are_agent_files` each produce one finding in `gglint secrets`.
  - `the_three_scopes_agree`: same tree, files staged; `secrets`, `secrets --staged` and `secrets <every file>` report the same set of `path:line`.
  - `skips_binary_files_in_agent_folders`: `.claude/skills/x/logo.png` with a token inside after a NUL byte → no finding, no error.
  - `scans_a_subfolder_of_a_repository`: `gglint secrets packages/web` finds `packages/web/AGENTS.md` and prints it as `AGENTS.md`.
  - `reads_paths_with_spaces_and_unicode`: `docs/my rules/AGENTS.md` and `paquetes/añadir/CLAUDE.md` are found.
  - `skips_tracked_files_deleted_from_disk`: commit `apps/x/AGENTS.md`, delete it, exit status 0, no error output.
  - `walks_without_git_and_does_not_follow_folder_links`: no `git init`; `apps/a/AGENTS.md` found; a symlink `apps/a/.cursor/rules/loop -> ..` ends the scan.
  - `finds_an_untracked_root_agent_file`: an untracked `.claude/settings.local.json` is still reported, as today.
- [ ] **Step 2:** Run `cargo test --test secrets` — expected: the new tests fail (nested files not found).
- [ ] **Step 3:** Implement the listing and the scope changes; delete `wanted_in_directory` and `known_files`.
- [ ] **Step 4:** Run `cargo test` — expected: all pass.
- [ ] **Step 5:** clippy, fmt, commit: `gglint secrets reads agent files at any depth`.

### Task 4: The pre-commit pattern, the docs and the README follow the table

**Files:**
- Modify: `src/agent_files.rs` (add `pub fn pre_commit_pattern() -> String`), `.pre-commit-hooks.yaml` (the `gglint-secrets` `files:` line), `tests/secrets.rs:658-680`, `docs/src/content/docs/reference/agents.md` (new section "Files gglint secrets reads", one row per `AgentFiles`), `README.md:70` (no longer "a few files at fixed paths"), `tests/readme.rs`

**Interfaces:**
- Consumes: `AGENT_FILES`, `Harness::mcp_files()`.
- Produces: `pre_commit_pattern()` — a regex string in the syntax the file already uses: `anywhere` names as `(^|/)(AGENTS\.md|…)$`, root paths as `^(…)$`, folders as `(^|/)\.claude/(rules|skills|…)/` or `^\.github/instructions/`, joined with `|`.

- [ ] **Step 1: Write the failing tests:** `the_pre_commit_pattern_is_written_from_the_table` asserts the `files:` line equals `pre_commit_pattern()` and, on failure, prints the line to paste; keep `the_pre_commit_hook_passes_every_file_gglint_secrets_reads`, now looping over Task 2's sample paths and asserting the pattern matches exactly the paths `is_agent_file` accepts (both the positive and negative lists). `the_agents_page_lists_every_file_gglint_secrets_reads` in `tests/readme.rs`: every `anywhere`, `root` and folder path appears in the page.
- [ ] **Step 2:** Run `cargo test` — expected: those three fail.
- [ ] **Step 3:** Implement `pre_commit_pattern`, paste its output into `.pre-commit-hooks.yaml`, write the docs section and the README line.
- [ ] **Step 4:** Run `cargo test` and `python3 pre-commit/build.py --check` if it has a check mode (otherwise run it into a temp folder and confirm the hook carries the new pattern) — expected: pass.
- [ ] **Step 5:** Commit: `Write the pre-commit pattern and the docs from the agent table`.

### Task 5: Prove the speed

**Files:**
- Modify: `tests/latency.rs` (add a secrets budget next to the MCP one)

**Interfaces:**
- Consumes: the `gglint` binary via `common`.

- [ ] **Step 1: Write the test** `secrets_scans_a_large_repository_within_budget` (`#[ignore]`, like the file's other test): a temp git repo with 20,000 committed files across 2,000 folders, 200 of them agent files at various depths; run `gglint secrets` 10 times; assert the slowest is under 100 ms. `secrets_staged_within_budget`: same repo, 50 staged agent files, slowest of 10 under 20 ms.
- [ ] **Step 2:** Run `cargo test --release --test latency -- --ignored --nocapture` — expected: PASS, with times printed. If not, profile before changing anything (the likely costs are the `git` spawn and reading files; matching is hash lookups).
- [ ] **Step 3:** Measure on real repositories, release binary, median of 10, before (0.6.0 from `origin/main`) and after: `~/llama.cpp-vulkan`, and fresh clones of `microsoft/vscode` and `vercel/next.js` into the scratchpad. Record a table of the six numbers for the PR description.
- [ ] **Step 4:** Commit: `Hold gglint secrets to 100 ms on a large repository`.

### Task 6: Check against real repositories

- [ ] **Step 1:** If the survey corpus from the 441-repository run is on disk (`GGLINT_CORPUS`), run 0.6.0 and the new build of `gglint secrets --format lines` over every repository and diff the outputs.
- [ ] **Step 2:** Read every new finding by hand. A new finding in a real agent file is the point; one in a file that is not an agent's is a matcher bug: fix it in Task 2's table with a test, then rerun.
- [ ] **Step 3:** Put the counts (repositories, files read before and after, new findings, false positives fixed) in the PR description.

### Task 7: PR and release 0.7.0

- [ ] **Step 1:** `CHANGELOG.md`: a 0.7.0 entry saying plainly that `gglint secrets` now reads agent files at any depth and for the new agents, so a repository can see findings it did not before.
- [ ] **Step 2:** Open the PR from `secrets-every-agent-file` to main with the speed table and the corpus counts; after review, squash-merge.
- [ ] **Step 3:** Release through a second PR that mirrors corridor/gglint#32 (same files: versions in `Cargo.toml`, `Cargo.lock`, `pyproject.toml`, `action.yml`, `.pre-commit-hooks.yaml`, npm packages, docs); CI publishes on merge. Then regenerate gglint-pre-commit with `pre-commit/build.py`.
- [ ] **Step 4:** Stop and show the user: the outreach follow-ups (bumping open PRs to `^0.7.0`, replying on the farm, spree, gea and orca review threads) go out only on their go-ahead.
