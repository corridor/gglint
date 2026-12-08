//! The README describes every agent gglint supports.

use gglint::agent_files::AGENT_FILES;
use gglint::harness::HARNESSES;

#[test]
fn the_readme_lists_every_agent_with_its_config_file() {
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    let section = readme
        .split("## Supported agents")
        .nth(1)
        .expect("the README has a Supported agents section");
    let section = section.split("\n## ").next().unwrap();
    for harness in HARNESSES {
        let name = harness.display_name();
        let row = section
            .lines()
            .find(|line| line.starts_with(&format!("| {name} ")))
            .unwrap_or_else(|| panic!("no row for {name} in the README's Supported agents table"));
        assert!(row.contains(&format!("`{}`", harness.mcp_file())), "{row}");
    }
}

/// Checks that the table under `heading` in `file` has a row for every agent in the table of
/// files `gglint secrets` reads, naming each of its files and folders.
fn lists_the_files_gglint_secrets_reads(file: &str, heading: &str) {
    let text = std::fs::read_to_string(format!("{}/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let section = text
        .split(heading)
        .nth(1)
        .unwrap_or_else(|| panic!("{file} has no {heading} section"));
    let section = section.split("\n#").next().unwrap();
    for agent in AGENT_FILES {
        let name = agent.name;
        let row = section
            .lines()
            .find(|line| line.starts_with(&format!("| {name} ")))
            .unwrap_or_else(|| panic!("no row for {name} in {file}'s {heading} table"));
        let folders = agent.folders.iter().flat_map(|folder| {
            let paths: Vec<String> = if folder.subfolders.is_empty() {
                vec![format!("`{}/`", folder.path)]
            } else {
                folder
                    .subfolders
                    .iter()
                    .map(|sub| format!("`{}/{sub}/`", folder.path))
                    .collect()
            };
            paths
        });
        let files = agent
            .anywhere
            .iter()
            .chain(agent.root)
            .chain(agent.personal.iter().map(|(file, _)| file))
            .map(|file| format!("`{file}`"));
        for listed in files.chain(folders) {
            assert!(row.contains(&listed), "{listed} isn't in {name}'s row in {file}: {row}");
        }
    }
}

#[test]
fn the_readme_lists_the_files_gglint_secrets_reads_for_every_agent() {
    lists_the_files_gglint_secrets_reads("README.md", "### Files it reads");
}

#[test]
fn the_agents_page_lists_the_files_gglint_secrets_reads_for_every_agent() {
    lists_the_files_gglint_secrets_reads(
        "docs/src/content/docs/reference/agents.md",
        "## Files `gglint secrets` reads",
    );
}
