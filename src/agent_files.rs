//! Every file a coding agent reads from a repository, for `gglint secrets`: one table, and the
//! one test of whether a path is in it. The full scan, `--staged`, the files a hook passes, the
//! pre-commit pattern and the docs all follow this table, so they can't disagree.
//!
//! Reading a file for secrets doesn't depend on reading its MCP servers: an agent with no MCP
//! config file gets a row here too. The MCP config files of the agents `gglint mcp` compares
//! come from their own table and count as root files.

use std::sync::OnceLock;

use crate::harness::{HARNESSES, Harness};

/// An agent folder, and the subfolders of it the agent reads.
pub struct Folder {
    /// Such as `.claude` or `.github`.
    pub path: &'static str,
    /// Whether the agent reads the folder wherever it is in the repository, as Cursor reads a
    /// `.cursor/rules` folder in a subfolder, or only at the root.
    pub anywhere: bool,
    /// The subfolders whose files, at any depth, the agent reads. None: every file in it.
    pub subfolders: &'static [&'static str],
}

/// The files of one coding agent.
pub struct AgentFiles {
    pub name: &'static str,
    /// The agent, when `gglint mcp` compares its servers too.
    pub harness: Option<Harness>,
    /// File names it reads in any folder: instructions such as `AGENTS.md`.
    pub anywhere: &'static [&'static str],
    /// Paths it reads only at the root, besides its MCP config files.
    pub root: &'static [&'static str],
    pub folders: &'static [Folder],
    /// Its files meant for one person's machine and never for git, at the root, and what each
    /// one is.
    pub personal: &'static [(&'static str, &'static str)],
}

const fn folder(path: &'static str, subfolders: &'static [&'static str]) -> Folder {
    Folder {
        path,
        anywhere: false,
        subfolders,
    }
}

const fn folder_anywhere(path: &'static str, subfolders: &'static [&'static str]) -> Folder {
    Folder {
        path,
        anywhere: true,
        subfolders,
    }
}

/// Every agent, in the order they're reported: the agents `gglint mcp` compares, then the rest.
pub const AGENT_FILES: &[AgentFiles] = &[
    AgentFiles {
        name: "Claude Code",
        harness: Some(Harness::ClaudeCode),
        anywhere: &["CLAUDE.md", "CLAUDE.local.md"],
        root: &[".claude/settings.json"],
        // Not `.claude/worktrees`, which holds whole checkouts.
        folders: &[folder_anywhere(
            ".claude",
            &["rules", "skills", "agents", "commands", "hooks", "output-styles"],
        )],
        personal: &[
            (
                ".claude/settings.local.json",
                "Claude Code's personal settings, where it saves the commands you allow, secrets and all",
            ),
            ("CLAUDE.local.md", "Claude Code's personal notes for this project"),
            (".claude/.credentials.json", "Claude Code's login"),
        ],
    },
    AgentFiles {
        name: "Codex",
        harness: Some(Harness::Codex),
        anywhere: &["AGENTS.md", "AGENTS.override.md"],
        root: &[],
        folders: &[folder(".agents", &["skills"])],
        personal: &[(".codex/auth.json", "Codex's login")],
    },
    AgentFiles {
        name: "Cursor",
        harness: Some(Harness::Cursor),
        anywhere: &["AGENTS.md"],
        root: &[".cursorrules", ".cursor/cli.json", ".cursor/hooks.json"],
        folders: &[folder_anywhere(".cursor", &["rules"]), folder(".cursor", &["commands"])],
        personal: &[],
    },
    AgentFiles {
        name: "OpenCode",
        harness: Some(Harness::OpenCode),
        anywhere: &["AGENTS.md"],
        root: &[],
        folders: &[folder(".opencode", &["agents", "agent", "commands", "command"])],
        personal: &[],
    },
    AgentFiles {
        name: "Amp",
        harness: Some(Harness::Amp),
        anywhere: &["AGENTS.md", "AGENT.md"],
        root: &[],
        folders: &[],
        personal: &[],
    },
    AgentFiles {
        name: "Antigravity",
        harness: Some(Harness::Antigravity),
        anywhere: &[],
        root: &[],
        folders: &[
            folder(".agents", &["rules", "workflows"]),
            folder(".agent", &["rules", "workflows"]),
        ],
        personal: &[],
    },
    AgentFiles {
        name: "Continue",
        harness: Some(Harness::Continue),
        anywhere: &[],
        root: &[],
        folders: &[folder(".continue", &["mcpServers", "models", "rules", "prompts"])],
        personal: &[(
            ".continue/.env",
            "Continue's secrets file, which `${{ secrets.NAME }}` reads",
        )],
    },
    AgentFiles {
        name: "Copilot CLI",
        harness: Some(Harness::CopilotCli),
        anywhere: &["AGENTS.md"],
        root: &[".github/copilot-instructions.md", ".github/copilot/settings.json"],
        folders: &[folder(".github", &["instructions", "hooks", "agents", "skills"])],
        personal: &[(
            ".github/copilot/settings.local.json",
            "Copilot CLI's personal settings for this repository",
        )],
    },
    AgentFiles {
        name: "Crush",
        harness: Some(Harness::Crush),
        anywhere: &["AGENTS.md"],
        root: &["CRUSH.md", ".crushrc", "crushrc"],
        folders: &[],
        personal: &[],
    },
    AgentFiles {
        name: "Factory Droid",
        harness: Some(Harness::FactoryDroid),
        anywhere: &["AGENTS.md"],
        root: &[".factory/settings.json"],
        folders: &[folder(".factory", &["droids", "commands"])],
        personal: &[(
            ".factory/settings.local.json",
            "Factory Droid's personal settings for this project",
        )],
    },
    AgentFiles {
        name: "Gemini CLI",
        harness: Some(Harness::GeminiCli),
        anywhere: &["GEMINI.md"],
        root: &[],
        folders: &[folder(".gemini", &["commands", "extensions"])],
        personal: &[(
            ".gemini/.env",
            "Gemini CLI's environment file, where its docs put your API key",
        )],
    },
    AgentFiles {
        name: "Junie",
        harness: Some(Harness::Junie),
        anywhere: &[],
        root: &[],
        folders: &[folder(".junie", &[])],
        personal: &[],
    },
    AgentFiles {
        name: "Kilo Code",
        harness: Some(Harness::KiloCode),
        anywhere: &["AGENTS.md"],
        root: &[],
        folders: &[folder(".kilo", &["rules"]), folder(".kilocode", &["rules"])],
        personal: &[],
    },
    AgentFiles {
        name: "Kimi Code",
        harness: Some(Harness::KimiCode),
        anywhere: &["AGENTS.md"],
        root: &[],
        folders: &[],
        personal: &[],
    },
    AgentFiles {
        name: "Kiro",
        harness: Some(Harness::Kiro),
        anywhere: &[],
        root: &[],
        folders: &[folder(".kiro", &["steering", "hooks"])],
        personal: &[],
    },
    AgentFiles {
        name: "Mistral Vibe",
        harness: Some(Harness::MistralVibe),
        anywhere: &["AGENTS.md"],
        root: &[],
        folders: &[folder(".vibe", &["agents"])],
        personal: &[],
    },
    AgentFiles {
        name: "Qoder",
        harness: Some(Harness::Qoder),
        anywhere: &["AGENTS.md"],
        root: &[],
        folders: &[],
        personal: &[(
            ".qoder/settings.local.json",
            "Qoder's personal settings, where it saves the commands you allow",
        )],
    },
    AgentFiles {
        name: "Qwen Code",
        harness: Some(Harness::QwenCode),
        anywhere: &["QWEN.md"],
        root: &[],
        folders: &[folder(".qwen", &["commands"])],
        personal: &[(
            ".qwen/.env",
            "Qwen Code's environment file, where its docs put your API key",
        )],
    },
    AgentFiles {
        name: "Trae",
        harness: Some(Harness::Trae),
        anywhere: &[],
        root: &[],
        folders: &[folder(".trae", &["rules"])],
        personal: &[],
    },
    AgentFiles {
        name: "VS Code",
        harness: Some(Harness::VsCode),
        anywhere: &["AGENTS.md"],
        root: &[".github/copilot-instructions.md"],
        folders: &[folder(
            ".github",
            &["instructions", "prompts", "agents", "chatmodes", "skills"],
        )],
        personal: &[],
    },
    AgentFiles {
        name: "Zed",
        harness: Some(Harness::Zed),
        anywhere: &["AGENTS.md"],
        root: &[".rules"],
        folders: &[],
        personal: &[],
    },
    AgentFiles {
        name: "Windsurf",
        harness: None,
        anywhere: &[],
        root: &[".windsurfrules"],
        folders: &[folder_anywhere(".windsurf", &["rules", "workflows"])],
        personal: &[],
    },
    AgentFiles {
        name: "Cline",
        harness: None,
        anywhere: &[],
        // `.clinerules` is a file or a folder.
        root: &[".clinerules"],
        folders: &[folder(".clinerules", &[]), folder(".cline", &[])],
        personal: &[],
    },
    AgentFiles {
        name: "Roo Code",
        harness: None,
        anywhere: &[],
        root: &[".roomodes", ".roorules"],
        folders: &[folder(".roo", &[])],
        personal: &[],
    },
    AgentFiles {
        name: "Augment",
        harness: None,
        anywhere: &[],
        root: &[".augment-guidelines"],
        folders: &[folder(".augment", &[])],
        personal: &[],
    },
    AgentFiles {
        name: "Goose",
        harness: None,
        anywhere: &[".goosehints"],
        root: &[],
        folders: &[],
        personal: &[],
    },
    AgentFiles {
        name: "Warp",
        harness: None,
        anywhere: &["WARP.md"],
        root: &[],
        folders: &[],
        personal: &[],
    },
    AgentFiles {
        name: "Amazon Q",
        harness: None,
        anywhere: &[],
        root: &[],
        folders: &[folder(".amazonq", &[])],
        personal: &[],
    },
    AgentFiles {
        name: "JetBrains AI Assistant",
        harness: None,
        anywhere: &[],
        root: &[],
        folders: &[folder(".aiassistant", &["rules"])],
        personal: &[],
    },
    AgentFiles {
        name: "OpenHands",
        harness: None,
        anywhere: &[],
        root: &[],
        folders: &[folder(".openhands", &[])],
        personal: &[],
    },
    AgentFiles {
        name: "Aider",
        harness: None,
        anywhere: &[],
        root: &[".aider.conf.yml"],
        folders: &[],
        personal: &[],
    },
];

/// The table, sorted for binary search: cheaper than hashing every path of a large
/// repository, as most comparisons end at the first byte.
struct Lookup {
    anywhere: Vec<&'static str>,
    root: Vec<&'static str>,
    /// Folders by their first path component.
    folders: Vec<(&'static str, Vec<&'static Folder>)>,
}

fn lookup() -> &'static Lookup {
    static LOOKUP: OnceLock<Lookup> = OnceLock::new();
    LOOKUP.get_or_init(|| {
        let sorted = |items: &mut Vec<&'static str>| {
            items.sort_unstable();
            items.dedup();
        };
        let mut anywhere: Vec<&str> = anywhere_names().collect();
        let mut root: Vec<&str> = root_files().collect();
        sorted(&mut anywhere);
        sorted(&mut root);
        let mut folders: Vec<(&str, Vec<&Folder>)> = Vec::new();
        for folder in AGENT_FILES.iter().flat_map(|agent| agent.folders) {
            let first = folder.path.split('/').next().unwrap_or(folder.path);
            match folders.iter_mut().find(|(name, _)| *name == first) {
                Some((_, list)) => list.push(folder),
                None => folders.push((first, vec![folder])),
            }
        }
        folders.sort_unstable_by_key(|(name, _)| *name);
        Lookup {
            anywhere,
            root,
            folders,
        }
    })
}

impl Lookup {
    fn folders(&self, component: &str) -> Option<&[&'static Folder]> {
        let index = self.folders.binary_search_by_key(&component, |(name, _)| name).ok()?;
        Some(&self.folders[index].1)
    }
}

/// Every path an agent reads at the root: its root and personal files, and the MCP config
/// files `gglint mcp` reads (not Continue's folder of them, a folder here).
pub fn root_files() -> impl Iterator<Item = &'static str> {
    AGENT_FILES
        .iter()
        .flat_map(|agent| {
            agent
                .root
                .iter()
                .copied()
                .chain(agent.personal.iter().map(|&(file, _)| file))
        })
        .chain(
            HARNESSES
                .iter()
                .flat_map(|harness| harness.mcp_files().iter().copied())
                .filter(|file| !file.ends_with('/')),
        )
}

/// Every file name agents read in any folder.
pub fn anywhere_names() -> impl Iterator<Item = &'static str> {
    AGENT_FILES.iter().flat_map(|agent| agent.anywhere.iter().copied())
}

/// Every folder in the table, as the path its files are under, such as `.claude/rules` or
/// `.junie`, and whether it counts anywhere.
pub fn folder_paths() -> impl Iterator<Item = (String, bool)> {
    AGENT_FILES.iter().flat_map(|agent| agent.folders).flat_map(|folder| {
        let paths: Vec<String> = if folder.subfolders.is_empty() {
            vec![folder.path.to_string()]
        } else {
            folder
                .subfolders
                .iter()
                .map(|sub| format!("{}/{sub}", folder.path))
                .collect()
        };
        paths.into_iter().map(move |path| (path, folder.anywhere))
    })
}

/// Whether the file at `components` is below `folder` starting at component `start`.
fn under(folder: &Folder, components: &[&str], start: usize) -> bool {
    let mut path = folder.path.split('/');
    let mut below = start;
    if !path.all(|part| {
        below += 1;
        components.get(below - 1) == Some(&part)
    }) {
        return false;
    }
    // The file itself is past the folder (and past a subfolder, when the folder has them).
    match folder.subfolders {
        [] => components.len() > below,
        subfolders => components.len() > below + 1 && subfolders.contains(&components[below]),
    }
}

/// Whether `relative`, a path from the root written with `/`, is in an agent folder.
pub fn is_folder_file(relative: &str) -> bool {
    let lookup = lookup();
    // Most paths have no agent folder in them: find that out without collecting the path.
    let first = relative
        .split('/')
        .enumerate()
        .find(|(_, component)| lookup.folders(component).is_some());
    let Some((first, _)) = first else {
        return false;
    };
    let components: Vec<&str> = relative.split('/').collect();
    (first..components.len()).any(|start| {
        lookup.folders(components[start]).is_some_and(|folders| {
            folders
                .iter()
                .any(|folder| (start == 0 || folder.anywhere) && under(folder, &components, start))
        })
    })
}

/// Whether `relative`, a path from the root written with `/`, is a file a coding agent reads.
pub fn is_agent_file(relative: &str) -> bool {
    let lookup = lookup();
    let name = relative.rsplit('/').next().unwrap_or(relative);
    lookup.root.binary_search(&relative).is_ok()
        || lookup.anywhere.binary_search(&name).is_ok()
        || is_folder_file(relative)
}

/// What `relative` is, when it's an agent's personal file at the root.
pub fn personal_file(relative: &str) -> Option<&'static str> {
    AGENT_FILES
        .iter()
        .flat_map(|agent| agent.personal)
        .find(|&&(file, _)| file == relative)
        .map(|&(_, description)| description)
}

/// The agent that reads `relative`, a root or personal file, when one does.
pub fn owner(relative: &str) -> Option<&'static AgentFiles> {
    AGENT_FILES
        .iter()
        .find(|agent| agent.root.contains(&relative) || agent.personal.iter().any(|&(file, _)| file == relative))
}

/// `text` with every character a regular expression gives a meaning escaped.
fn escape(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let special = !(c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-'));
            special.then_some('\\').into_iter().chain([c])
        })
        .collect()
}

/// `paths`, escaped, sorted and joined as alternatives.
fn alternatives(paths: impl Iterator<Item = String>) -> String {
    let paths: std::collections::BTreeSet<String> = paths.map(|path| escape(&path)).collect();
    paths.into_iter().collect::<Vec<_>>().join("|")
}

/// The `files` pattern of the `gglint-secrets` pre-commit hook: the paths `is_agent_file`
/// accepts, so pre-commit passes the hook exactly the files gglint reads.
pub fn pre_commit_pattern() -> String {
    let root = alternatives(root_files().map(str::to_string));
    let anywhere = alternatives(
        AGENT_FILES
            .iter()
            .flat_map(|agent| agent.anywhere)
            .map(|name| name.to_string()),
    );
    let folders = |anywhere: bool| {
        alternatives(
            folder_paths()
                .filter(move |&(_, everywhere)| everywhere == anywhere)
                .map(|(path, _)| path),
        )
    };
    format!(
        "^({root})$|(^|/)({anywhere})$|^({})/.+$|(^|/)({})/.+$",
        folders(false),
        folders(true)
    )
}
