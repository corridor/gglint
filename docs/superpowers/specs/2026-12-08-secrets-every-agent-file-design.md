# gglint secrets: every file an agent reads, at any depth

## Why

`gglint secrets` says "clean" for files coding agents read but gglint never opens. Review
bots on five outreach PRs (happier, orca, spree, farm, gea) found it: `packages/AGENTS.md`,
`.claude/rules/*.md` and nested `CLAUDE.md` files are skipped by the full scan, `--staged`
and the CI action. A secrets checker that passes a file it never read is worse than none,
and it is what maintainers see first. Fix the coverage in depth (every file of the agents
we know, wherever it sits) and in breadth (more agents), then release.

## Goals

- Every file a supported agent loads from the repository is scanned: instruction files at
  any depth, and every text file inside an agent folder, at any depth, wherever the folder
  sits (`apps/web/.cursor/rules/api/x.mdc`, `.claude/skills/deploy/run.sh`).
- One rule decides "is this an agent file", used by the full scan, `--staged`, the file
  list a hook passes, the pre-commit `files` pattern, and the docs page. Today four places
  each keep their own list, which is how they drifted.
- More agents: the ones in the table below, for secrets only. Secrets coverage is
  independent of `gglint mcp`; an agent with no MCP file still gets its files scanned.
- Speed: a full scan of a large monorepo stays under 100 ms; the pre-commit hook path
  (`--staged`, file lists) stays around 20 ms. Measured, not assumed (see Verification).

## Non-goals

- No change to `gglint mcp`, its agent roster or its comparisons.
- No new secret-detection rules; only which files are read.
- No scanning of files outside the repository (home-directory configs).

## Anti-goals

- Slower than 100 ms on a big repository. Coverage that costs a slow hook gets the hook
  removed, as Maintainerr did.
- More noise. Widening the files must not flood users with false positives from source
  code; only agent files are read, never the whole repository.

## Approaches considered

1. **List files with `git ls-files`, filter with one matcher (chosen).** Reads git's index:
   19 ms for the 4,566-file llama.cpp checkout here, gitignored folders such as
   `node_modules` already left out, no new dependency.
2. **Walk the folders ourselves.** Works without git but has to reimplement gitignore and
   skip lists; slower on monorepos and a source of bugs. Kept only as the fallback outside
   a git repository.
3. **Glob patterns per agent with a glob crate.** Reads well in the table but adds a
   dependency and still needs 1 or 2 to find files.

Measured on the same checkout: `git ls-files --cached --others --exclude-standard` (adding
untracked files) took 169 ms, over budget, because git walks the whole tree for them. So
the full scan lists tracked files from the index, plus the fixed root paths read from disk
as today (which covers the personal files git ignores, like `settings.local.json`). A new
nested agent file that is not yet added to git is caught as soon as it is staged, by the
hook, which is where secrets enter a repository.

## Design

### The agent table (`src/harness/agents.rs`)

Each row keeps its MCP fields untouched and gets its secrets coverage as data:

- `instruction_files`: file names matched at any depth (`AGENTS.md`, `CLAUDE.md`,
  `CLAUDE.local.md`, `GEMINI.md`, `WARP.md`, …).
- `root_files`: paths matched only at the root (`.mcp.json`, `.cursorrules`,
  `.aider.conf.yml`), as today's `other_files`, MCP files and personal files.
- `folders`: agent folders matched at any depth, each a path like `.claude` or
  `.github/instructions`, with an optional list of the subfolders the agent reads
  (`.claude` → `rules`, `skills`, `agents`, `commands`, `hooks`, `output-styles`, plus the
  settings files). Every text file below a listed subfolder, at any depth, is an agent file.

Agents with no MCP support get rows of their own, marked secrets-only, and `gglint mcp`
skips them. `OTHER_AGENTS_FILES` goes away; Windsurf and Cline become rows.

### One matcher (`src/secrets.rs`)

`fn is_agent_file(relative: &str) -> bool`, built once into a lookup (a hash set of file
names and of folder names, then a check of the path components) so each path costs a few
string compares. Used by:

- full scan: `git ls-files -z --cached` from the root, filtered; plus the root files that
  exist on disk; outside git, a walk that skips `.git`, `node_modules`, `target`, `vendor`
  and dot-folders that are not agent folders;
- `--staged`: `git diff --cached` as today, filtered by the same matcher;
- file lists from hooks: the same matcher on the path, with the base found as today by
  stripping the matched suffix (`agent_file_in`).

Which files count inside a folder: any file under 1 MiB without a NUL byte in its first
8 KiB (text), instead of today's extension list, so skill scripts (`.py`, `.sh`, `.js`) are
read. Instruction files and root files are read whatever their extension.

### Generated pattern and docs

The pre-commit `files` regex in `.pre-commit-hooks.yaml` (and gglint-pre-commit through
`pre-commit/build.py`) is generated from the table and allows any depth
(`(^|/)(AGENTS\.md|…)$`, `(^|/)\.claude/(rules|skills|…)/`). A test fails when the file
and the table disagree, as the version test does now. The agents page
(`docs/src/content/docs/reference/agents.md`) gets a "files gglint secrets reads" column
written from the same table, checked by a test.

### Agents added and files confirmed (checked 8 Dec 2026)

Instruction files read at any depth, as their agents load them from subfolders:
`AGENTS.md`, `AGENTS.override.md` (Codex), `CLAUDE.md`, `CLAUDE.local.md`, `GEMINI.md`,
`WARP.md`, `.goosehints`. Folders read at any depth: `.claude` (`rules`, `skills`, `agents`,
`commands`, `hooks`, `output-styles`; not `worktrees`, which holds whole checkouts),
`.cursor/rules`, `.windsurf/rules`, `.windsurf/workflows`. Everything else counts at the root.

| Agent | Files read | Source |
|---|---|---|
| Claude Code | adds `.claude/rules`, `.claude/skills`, `.claude/hooks`, `.claude/output-styles` | [code.claude.com, .claude directory](https://code.claude.com/docs/en/claude-directory.md) |
| Codex | adds `AGENTS.override.md`, `.agents/skills` | [developers.openai.com, AGENTS.md](https://developers.openai.com/codex/guides/agents-md), [customization](https://developers.openai.com/codex/concepts/customization) |
| Copilot / VS Code | adds `.github/agents`, `.github/skills`, `.github/chatmodes`; `.agents/skills`, `.claude/skills` | [docs.github.com, add skills](https://docs.github.com/en/copilot/how-tos/copilot-on-github/customize-copilot/customize-cloud-agent/add-skills) |
| Gemini CLI | `GEMINI.md` at any depth | [geminicli.com, GEMINI.md](https://geminicli.com/docs/cli/gemini-md/) |
| Kilo Code | adds `.kilo/rules`, `.kilocode/rules` | [kilo.ai, AGENTS.md](https://kilo.ai/docs/agent-behavior/agents-md) |
| Windsurf | `.windsurfrules`; `.windsurf/rules`, `.windsurf/workflows` at any depth | [docs.windsurf.com, workflows](https://docs.windsurf.com/windsurf/cascade/workflows.md) |
| Cline | `.clinerules` as a file or a folder (with `workflows`); `.cline/` | [docs.cline.bot, rules](https://docs.cline.bot/features/cline-rules/overview) |
| Roo Code | `.roomodes`, `.roorules`; `.roo/` (`rules`, `rules-<mode>`) | [docs.roocode.com, custom instructions](https://docs.roocode.com/features/custom-instructions) |
| Augment | `.augment-guidelines`; `.augment/` | [docs.augmentcode.com, rules](https://docs.augmentcode.com/setup-augment/guidelines) |
| Goose | `.goosehints` at any depth | [goose docs, goosehints](https://goose-docs.ai/docs/guides/context-engineering/using-goosehints) |
| Warp | `WARP.md` at any depth | [docs.warp.dev, rules](https://docs.warp.dev/agent-platform/capabilities/rules) |
| Amazon Q | `.amazonq/` (rules, and its MCP file) | [docs.aws.amazon.com, project rules](https://docs.aws.amazon.com/amazonq/latest/qdeveloper-ug/context-project-rules.html) |
| JetBrains AI Assistant | `.aiassistant/rules` | [jetbrains.com, project rules](https://www.jetbrains.com/help/ai-assistant/configure-project-rules.html) |
| OpenHands | `.openhands/` (`microagents`, setup script) | [docs.all-hands.dev, repo microagents](https://docs.all-hands.dev/usage/prompting/microagents-repo) |
| Aider | `.aider.conf.yml` (can hold API keys) | Aider's config docs |

Dropped for lack of a doc showing them: Tabnine `.tabnine/guidelines`, Firebase Studio
`.idx/airules.md`, Aider `CONVENTIONS.md` (read only when configured).

## Verification

- Unit tests: one per agent row (a nested file and a folder file are found; a source file
  next to them is not), `--staged` and a hook file list agree with the full scan on the
  same tree, a binary file in a skill folder is skipped.
- The five PR reports reproduced as tests: `packages/core/CLAUDE.md`, `.claude/rules/x.md`,
  `apps/cli/AGENTS.md`, `src/main/daemon/AGENTS.md` each with a fake token are flagged.
- Speed, release build, warm cache, median of 10: full scan under 100 ms on llama.cpp
  (4.5k files) and on a large monorepo clone (for example `microsoft/vscode`, ~10k files,
  or `vercel/next.js`); `--staged` under 20 ms. Before and after numbers go in the PR.
- Rerun the 441-repository survey script and compare: more files read, findings
  reviewed by hand for new false positives.

## Release

A minor release (0.7.0), since coverage widens and users may see new findings: changelog
says so plainly. Through a PR, as main requires; CI publishes. Open outreach PRs on
`^0.6.0` pick up 0.7.0 only with a bump, which is done after the release, and the review
bot threads on farm, spree, gea, orca get a reply pointing at it.

## Left to the builder

Names of the new table fields, the exact lookup structure, and the order of the commits.
