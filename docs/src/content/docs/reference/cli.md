---
title: Command line
description: Every gglint command, option and exit status.
---

```text
gglint mcp     [--fix] [--source AGENT] [--format FORMAT] [PATH]
gglint mcp     --servers [PATH]
gglint secrets [--fix] [--staged] [--format FORMAT] [PATH | FILE...]
gglint hook    [install | print] [--tool NAME] [--with-mcp] [--with-skills] [PATH]
gglint skills-used [--add MSG_FILE] [PATH]
gglint slim    claude | codex [--unused | --fix [--yes] | --restore] [--days N] [PATH]
gglint slim    claude-desktop | codex-desktop [--unused | --fix [--yes] | --restore] [--days N] [PATH]
```

`PATH` is the root of the repository, and defaults to where you are. `mcp`, `secrets` and `hook`
exit with `0` when everything is fine and `1` when they found a problem. Colours are turned off when the output
isn't a terminal or `NO_COLOR` is set.

## `gglint mcp`

Runs the [MCP servers](/gglint/checks/mcp-servers/) check. It also exits with `1` if the
repository has no MCP config files at all.

| Option            | What it does                                                             |
| ----------------- | ------------------------------------------------------------------------ |
| `--fix`           | Add missing servers and config files, and make setups match              |
| `--source AGENT`  | Copy servers from this agent first, such as `codex` ([names](/gglint/reference/agents/)) |
| `--servers`       | Just list every server, file by file                                     |
| `--format FORMAT` | `table`, `lines`, `github`, `sarif` or `markdown` ([examples](/gglint/reference/output-formats/)) |

## `gglint secrets`

Runs the [Secrets](/gglint/checks/secrets/) check. Warnings don't change the exit status.

| Option            | What it does                                                          |
| ----------------- | --------------------------------------------------------------------- |
| `--fix`           | Swap secrets for environment variables and gitignore personal files   |
| `--staged`        | Check only what's staged for the next commit                          |
| `FILE...`         | Check only these files                                                |
| `--format FORMAT` | `table`, `lines`, `github`, `sarif` or `markdown`                     |

## `gglint hook`

Sets up a check [before every commit](/gglint/guides/pre-commit/).

| Option        | What it does                                                       |
| ------------- | ------------------------------------------------------------------ |
| `install`     | The default. Sets up husky or git, or prints lines for other tools |
| `print`       | Only prints the lines to add                                       |
| `--tool NAME` | `husky`, `git`, `pre-commit`, `lefthook` or `lint-staged`          |
| `--with-mcp`  | Also checks MCP servers                                            |
| `--with-skills` | Also adds a `commit-msg` hook that runs `gglint skills-used --add` |

## `gglint skills-used`

Prints a `Skill-Used: NAME` line for each skill Claude Code or Codex called in this
repository since the last commit, read from their session logs on your machine. `--add
MSG_FILE` adds the lines to a commit message instead, as a `commit-msg` hook passes it, and
always exits with `0`, so it never stops a commit.

## `gglint slim`

Measures [what Claude Code or Codex sends](/gglint/checks/slim/) with every request before you
type anything, and which of your skills you haven't used. It exits with `0` once it has
measured, whatever it found, and `1` if it couldn't start the agent.

`claude-desktop` and `codex-desktop` show what the Claude app's Code tab or the ChatGPT app's
Codex sends instead, with the app's own tools, rebuilt from your latest session in the app. They
exit with `1` if the app has no session to read.

| Option        | What it does                                                          |
| ------------- | --------------------------------------------------------------------- |
| `--unused`    | List the skills you haven't used, with what each one costs            |
| `--fix`       | Turn them off in the agent's user settings, after showing the saving  |
| `--yes`       | With `--fix`, don't ask first                                         |
| `--restore`   | Turn back on what `--fix` turned off                                  |
| `--days N`    | How far back a use counts, in days (default 30)                       |
| `--save FILE` | Save the measured request as JSON                                     |
