//! Draws `gglint slim`'s report: one sentence, one bar, a few rows, and what to do.
//!
//! The bar has a fixed scale, the size before your first `--fix`, so a fix shows as a shorter
//! bar with the saving drawn in grey, not as the same bar stretched.

use std::collections::BTreeMap;

use super::parts::{Breakdown, Item, Kind};

/// What the report shows a row for. Everything the agent adds itself is one row, as none of it
/// is yours to change.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Skills,
    Mcp,
    Rules,
    Agent,
    Saved,
}

const ROWS: [Row; 4] = [Row::Skills, Row::Mcp, Row::Rules, Row::Agent];

fn row_of(kind: Kind) -> Option<Row> {
    match kind {
        Kind::Skills => Some(Row::Skills),
        Kind::Mcp => Some(Row::Mcp),
        Kind::Rules => Some(Row::Rules),
        Kind::Prompt => None,
        _ => Some(Row::Agent),
    }
}

fn rgb(row: Row) -> (u8, u8, u8) {
    match row {
        Row::Skills => (0xEF, 0x9F, 0x27),
        Row::Mcp => (0xD4, 0x53, 0x7E),
        Row::Rules => (0x1D, 0x9E, 0x75),
        Row::Agent => (0x7F, 0x77, 0xDD),
        Row::Saved => (0x88, 0x87, 0x80),
    }
}

/// Each row's letter, for the bar without colour.
fn letter(row: Row) -> char {
    match row {
        Row::Skills => 's',
        Row::Mcp => 'm',
        Row::Rules => 'r',
        Row::Agent => 'a',
        Row::Saved => '-',
    }
}

pub struct Style {
    pub color: bool,
    pub width: usize,
}

impl Style {
    fn fg(&self, (r, g, b): (u8, u8, u8), text: &str) -> String {
        if self.color {
            format!("\x1b[38;2;{r};{g};{b}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    fn bold(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[1m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    fn dim(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[2m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
}

/// Characters as tokens, roughly: about four characters a token for English and code.
pub fn tokens(chars: usize) -> String {
    let t = chars as f64 / 4.0;
    if t >= 1000.0 {
        format!("{:.1}K", t / 1000.0)
    } else {
        format!("{}", t.round() as usize)
    }
}

fn percent(part: usize, total: usize) -> usize {
    (part as f64 * 100.0 / total.max(1) as f64).round() as usize
}

pub struct Report<'a> {
    /// "Codex"
    pub agent: &'a str,
    /// The command that measures it: `gglint slim codex`.
    pub command: &'a str,
    pub breakdown: &'a Breakdown,
    /// How many sessions each item was used in, by its index in `breakdown.items`; `None`
    /// when there were no session logs to read.
    pub used_in: Option<&'a [usize]>,
    pub days: u64,
    /// The model's context window, in tokens, when it's known.
    pub window: Option<usize>,
    /// Characters sent before your prompt when `--fix` was first run, to show what it saved.
    pub baseline: Option<usize>,
    /// Whether `--fix` can turn the unused skills off for this agent.
    pub fixable: bool,
    /// Whether to end with what to do about the unused skills: not while `--fix` runs.
    pub advice: bool,
}

impl Report<'_> {
    /// What goes out before your prompt, in characters.
    pub fn before(&self) -> usize {
        self.breakdown.total() - self.breakdown.size(Kind::Prompt)
    }

    fn saved(&self) -> usize {
        self.baseline.map_or(0, |was| was.saturating_sub(self.before()))
    }

    fn rows(&self) -> Vec<(Row, usize)> {
        ROWS.iter()
            .map(|&row| {
                let n = Kind::ORDER
                    .iter()
                    .filter(|&&k| row_of(k) == Some(row))
                    .map(|&k| self.breakdown.size(k))
                    .sum();
                (row, n)
            })
            .filter(|&(_, n)| n > 0)
            .collect()
    }

    /// The skills no session used.
    fn unused_skills(&self) -> Vec<&Item> {
        let Some(used) = self.used_in else { return Vec::new() };
        self.breakdown
            .items
            .iter()
            .zip(used)
            .filter(|(item, n)| item.kind == Kind::Skills && **n == 0)
            .map(|(item, _)| item)
            .collect()
    }
}

/// Draws `pieces` on a bar `width` cells wide whose full width is `scale`, so bars on the same
/// scale compare. Every piece with something in it gets at least one cell.
fn bar(style: &Style, pieces: &[(Row, usize)], scale: usize, width: usize) -> String {
    let mut cells: Vec<(Row, usize, f64)> = pieces
        .iter()
        .map(|&(row, n)| {
            let exact = n as f64 * width as f64 / scale.max(1) as f64;
            (row, exact.floor() as usize, exact - exact.floor())
        })
        .collect();
    let mut left = width.saturating_sub(cells.iter().map(|c| c.1).sum());
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by(|&a, &b| cells[b].2.total_cmp(&cells[a].2));
    for index in order {
        if left == 0 {
            break;
        }
        cells[index].1 += 1;
        left -= 1;
    }
    for index in 0..cells.len() {
        if cells[index].1 == 0
            && pieces[index].1 > 0
            && let Some(biggest) = (0..cells.len()).max_by_key(|&i| cells[i].1)
        {
            cells[biggest].1 -= 1;
            cells[index].1 = 1;
        }
    }
    cells
        .iter()
        .map(|&(row, n, _)| {
            if style.color {
                let glyph = if row == Row::Saved { "░" } else { "█" };
                style.fg(rgb(row), &glyph.repeat(n))
            } else {
                letter(row).to_string().repeat(n)
            }
        })
        .collect()
}

fn label(row: Row, agent: &str) -> String {
    match row {
        Row::Skills => "Your skills".to_string(),
        Row::Mcp => "Your MCP tools".to_string(),
        Row::Rules => "Your rules files".to_string(),
        Row::Agent => agent.to_string(),
        Row::Saved => "Saved".to_string(),
    }
}

/// The bar and its rows, on a scale of `scale` characters: a bar smaller than that ends early,
/// and the rest is drawn as saved.
pub fn chart(style: &Style, report: &Report, scale: usize) -> String {
    let width = style.width.saturating_sub(4).clamp(20, 72);
    let mut pieces = report.rows();
    let used: usize = pieces.iter().map(|(_, n)| n).sum();
    if scale > used {
        pieces.push((Row::Saved, scale - used));
    }
    let mut out = format!("  {}\n\n", bar(style, &pieces, scale, width));
    let unused = report.unused_skills().len();
    let skills = report.breakdown.items.iter().filter(|i| i.kind == Kind::Skills).count();
    for &(row, n) in &pieces {
        let note = match row {
            Row::Skills if unused > 0 => format!("{unused} of {skills} unused"),
            Row::Agent => "built in".to_string(),
            _ => String::new(),
        };
        let swatch = if style.color {
            style.fg(rgb(row), if row == Row::Saved { "░" } else { "■" })
        } else {
            letter(row).to_string()
        };
        out += &format!(
            "  {swatch} {:<17}{:>7}   {}\n",
            label(row, report.agent),
            tokens(n),
            style.dim(&note)
        );
    }
    out
}

/// The full report.
pub fn draw(style: &Style, report: &Report) -> String {
    let before = report.before();
    let saved = report.saved();
    let mut out = format!(
        "{} sends {} before your prompt",
        report.agent,
        style.bold(&format!("{} tokens", tokens(before)))
    );
    if let Some(window) = report.window {
        out += &format!(", {}% of its context window", percent(before, window * 4).max(1));
    }
    out += ".\n";
    if saved > 0 {
        out += &format!("That's {} less than before --fix.\n", tokens(saved));
    }
    out += "\n";
    out += &chart(style, report, before + saved);

    let unused = report.unused_skills();
    if report.used_in.is_none() {
        out += &format!(
            "\n  {}\n",
            style.dim("No session history found, so unused skills can't be spotted.")
        );
    } else if !unused.is_empty() && report.advice {
        let mut plugins: BTreeMap<&str, usize> = BTreeMap::new();
        for item in &unused {
            let name = item.group.strip_prefix("plugin ").unwrap_or(&item.group);
            *plugins.entry(if name.is_empty() { "other" } else { name }).or_default() += 1;
        }
        let mut plugins: Vec<(&str, usize)> = plugins.into_iter().collect();
        plugins.sort_by_key(|p| std::cmp::Reverse(p.1));
        let top: Vec<String> = plugins
            .iter()
            .take(3)
            .map(|(name, n)| format!("{name} ({n})"))
            .collect();
        let more = plugins.len().saturating_sub(3);
        let chars: usize = unused.iter().map(|i| i.chars).sum();
        out += &format!(
            "\n  {} skills weren't used in {} days, mostly {}{}.\n  {} lists them.\n",
            unused.len(),
            report.days,
            top.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            },
            style.bold(&format!("{} --unused", report.command))
        );
        if report.fixable {
            out += &format!(
                "  {} turns them off and saves about {} tokens per request.\n",
                style.bold(&format!("{} --fix", report.command)),
                tokens(chars)
            );
        } else {
            out += &format!(
                "  Turning them off would save about {} tokens per request.\n",
                tokens(chars)
            );
        }
    }
    out
}

/// A skill's name without its plugin, which has its own column: `ai-sdk`, not `vercel:ai-sdk`.
fn short_name(item: &Item) -> &str {
    item.name.split_once(':').map_or(&item.name, |(_, skill)| skill)
}

/// `--unused`: every skill no session used, most expensive first, with its plugin and what it
/// adds to each request.
pub fn unused_list(style: &Style, report: &Report) -> String {
    let mut unused = report.unused_skills();
    if report.used_in.is_none() {
        return "No session history found, so unused skills can't be spotted.\n".to_string();
    }
    if unused.is_empty() {
        return format!(
            "Every skill {} lists was used in the last {} days.\n",
            report.agent, report.days
        );
    }
    unused.sort_by(|a, b| b.chars.cmp(&a.chars).then(a.name.cmp(&b.name)));
    let total: usize = unused.iter().map(|i| i.chars).sum();
    let mut out = format!(
        "{} skills weren't used in {} days. Together they add {} to every request.\n\n",
        unused.len(),
        report.days,
        style.bold(&format!("{} tokens", tokens(total)))
    );
    let plugin = |item: &Item| {
        let name = item.group.strip_prefix("plugin ").unwrap_or(&item.group).to_string();
        if name.is_empty() { "-".to_string() } else { name }
    };
    let name_width = unused
        .iter()
        .map(|i| i.name.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(5, 40);
    let plugin_width = unused
        .iter()
        .map(|i| plugin(i).chars().count())
        .max()
        .unwrap_or(0)
        .clamp(6, 28);
    out += &style.dim(&format!(
        "  {:<name_width$}  {:<plugin_width$}  {:>7}\n",
        "Skill", "Plugin", "Tokens"
    ));
    for item in unused {
        let name: String = short_name(item).chars().take(name_width).collect();
        let from: String = plugin(item).chars().take(plugin_width).collect();
        out += &format!(
            "  {name:<name_width$}  {}  {:>7}\n",
            style.dim(&format!("{from:<plugin_width$}")),
            tokens(item.chars)
        );
    }
    if report.fixable {
        out += &format!(
            "\n{} turns them all off.\n",
            style.bold(&format!("{} --fix", report.command))
        );
    }
    out
}
