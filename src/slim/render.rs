//! Draws `gglint slim`'s report: a bar of every part of a request, like a disk-usage bar,
//! then the biggest things you control and what you haven't used.

use std::collections::BTreeMap;

use super::parts::{Breakdown, Item, Kind};

/// Each kind's colour: warm for what's yours, cool for the agent's, green for your prompt.
fn rgb(kind: Kind) -> (u8, u8, u8) {
    match kind {
        Kind::Skills => (0xEF, 0x9F, 0x27),
        Kind::Mcp => (0xD4, 0x53, 0x7E),
        Kind::Rules => (0x1D, 0x9E, 0x75),
        Kind::AgentPrompt => (0x7F, 0x77, 0xDD),
        Kind::AgentTools => (0x37, 0x8A, 0xDD),
        Kind::Environment => (0x88, 0x87, 0x80),
        Kind::Settings => (0x5F, 0x5E, 0x5A),
        Kind::History => (0xB4, 0xB2, 0xA9),
        Kind::Prompt => (0x97, 0xC4, 0x59),
    }
}

/// Each kind's letter in the bar when there's no colour.
fn letter(kind: Kind) -> char {
    match kind {
        Kind::Skills => 's',
        Kind::Mcp => 'm',
        Kind::Rules => 'r',
        Kind::AgentPrompt => 'P',
        Kind::AgentTools => 'T',
        Kind::Environment => 'E',
        Kind::Settings => '.',
        Kind::History => 'H',
        Kind::Prompt => 'Y',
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

/// Characters to tokens, roughly: about four characters a token for English and code.
pub fn tokens(chars: usize) -> String {
    let t = chars as f64 / 4.0;
    if t >= 1000.0 {
        format!("{:.1}K", t / 1000.0)
    } else {
        format!("{}", t.round() as usize)
    }
}

fn percent(part: usize, total: usize) -> String {
    let p = part as f64 * 100.0 / total.max(1) as f64;
    if p > 0.0 && p < 0.01 {
        "<0.01%".to_string()
    } else if p > 0.0 && p < 0.1 {
        format!("{p:.2}%")
    } else if p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

/// The label of a kind for this agent: "Codex's system prompt".
fn label(kind: Kind, agent: &str) -> String {
    match kind {
        Kind::AgentPrompt | Kind::AgentTools => format!("{agent}'s {}", kind.label()),
        _ => kind.label().to_string(),
    }
}

/// A piece of a bar: a kind of part, what `--fix` saved, or space left over.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Piece {
    Part(Kind),
    Saved,
    Free,
}

const SAVED: (u8, u8, u8) = (0x88, 0x87, 0x80);
const FREE: (u8, u8, u8) = (0x44, 0x44, 0x41);

/// Draws `pieces` on a bar `width` cells wide whose full width is `scale`, so bars drawn on
/// the same scale can be compared: a smaller request is a shorter coloured run, not the same
/// run stretched. The pieces must add up to `scale`. Anything used, and your prompt, gets at
/// least one cell.
fn bar(style: &Style, pieces: &[(Piece, usize)], scale: usize, width: usize) -> String {
    let mut cells: Vec<(Piece, usize, f64)> = pieces
        .iter()
        .map(|&(piece, n)| {
            let exact = n as f64 * width as f64 / scale.max(1) as f64;
            (piece, exact.floor() as usize, exact - exact.floor())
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
    let tiny = |p: Piece| p == Piece::Part(Kind::Prompt);
    for index in 0..cells.len() {
        let (piece, n, _) = cells[index];
        let used: usize = cells
            .iter()
            .filter(|c| matches!(c.0, Piece::Part(_)))
            .map(|c| c.1)
            .sum();
        if n == 0
            && pieces[index].1 > 0
            && (tiny(piece) || (matches!(piece, Piece::Part(_)) && used == 0))
            && let Some(biggest) = (0..cells.len()).max_by_key(|&i| cells[i].1)
        {
            cells[biggest].1 -= 1;
            cells[index].1 = 1;
        }
    }
    cells
        .iter()
        .map(|&(piece, n, _)| {
            let (color, glyph, letter) = match piece {
                Piece::Part(kind) => (rgb(kind), "█", self::letter(kind)),
                Piece::Saved => (SAVED, "▒", 'x'),
                Piece::Free => (FREE, "░", '-'),
            };
            if style.color {
                style.fg(color, &glyph.repeat(n))
            } else {
                letter.to_string().repeat(n)
            }
        })
        .collect()
}

/// A row of a two-column table: a label padded to `width`, then the rest.
fn pad(text: &str, width: usize) -> String {
    let n = text.chars().count();
    if n >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - n))
    }
}

pub struct Report<'a> {
    pub agent: &'a str,
    pub bytes: usize,
    pub breakdown: &'a Breakdown,
    /// How many sessions each item was used in, by its index in `breakdown.items`; `None`
    /// when there were no session logs to read.
    pub used_in: Option<&'a [usize]>,
    pub sessions: usize,
    pub days: u64,
    /// The model's context window, in tokens, when it's known.
    pub window: Option<usize>,
    /// Characters sent before your prompt when `--fix` was first run, to show what it saved.
    pub baseline: Option<usize>,
}

/// The report: the picture, then the biggest things you control.
pub fn draw(style: &Style, report: &Report) -> String {
    let mut out = picture(style, report);
    out += &controls(style, report);
    out
}

/// The heading, the bars and their legend.
pub fn picture(style: &Style, report: &Report) -> String {
    let b = report.breakdown;
    let total = b.total();
    let mut out = String::new();
    let parts: Vec<(Kind, usize)> = Kind::ORDER
        .iter()
        .map(|&k| (k, b.size(k)))
        .filter(|&(_, n)| n > 0)
        .collect();

    out += &format!(
        "{} {}\n",
        style.bold(report.agent),
        style.dim(&format!(
            "· measured from one request of {} KB, not sent to the model",
            report.bytes.div_ceil(1024)
        ))
    );
    let before = total - b.size(Kind::Prompt);
    let saved = report.baseline.map_or(0, |was| was.saturating_sub(before));
    out += &format!(
        "{} {}\n\n",
        style.bold(&format!("≈ {} tokens", tokens(before))),
        "go out with every request, before you type anything"
    );
    let width = style.width.saturating_sub(4).clamp(20, 100);
    let mut pieces: Vec<(Piece, usize)> = parts.iter().map(|&(k, n)| (Piece::Part(k), n)).collect();
    if saved > 0 {
        pieces.push((Piece::Saved, saved));
    }
    let key = |text: &str| style.dim(text);
    if let Some(window) = report.window {
        // The whole context window: what the request takes, what --fix saved, what's left.
        let capacity = (window * 4).max(total + saved);
        let mut whole = pieces.clone();
        whole.push((Piece::Free, capacity - total - saved));
        out += &format!("  {}\n", key(&format!("Context window · {} tokens", tokens(capacity))));
        out += &format!("  {}\n", bar(style, &whole, capacity, width));
        let mut line = format!("{} before you type ({})", tokens(before), percent(before, capacity));
        if saved > 0 {
            line += &format!(" · {} saved by --fix", tokens(saved));
        }
        line += &format!(" · {} left for your work", tokens(capacity - total - saved));
        out += &format!("  {}\n\n", key(&line));
        out += &format!(
            "  {}\n",
            key(&if saved > 0 {
                format!("Zoomed in, on the {} it took before --fix", tokens(before + saved))
            } else {
                format!("Zoomed in, on the {} before your prompt", tokens(before))
            })
        );
    }
    out += &format!("  {}\n\n", bar(style, &pieces, total + saved, width));
    for &(kind, n) in &parts {
        let owner = if kind == Kind::Prompt {
            String::new()
        } else if kind.yours() {
            style.fg(rgb(kind), "yours")
        } else {
            style.dim(&format!("{}'s own", report.agent))
        };
        let count = match kind {
            Kind::Skills | Kind::Mcp | Kind::Rules => {
                let n = b.items.iter().filter(|i| i.kind == kind).count();
                if n > 0 { format!(" · {n}") } else { String::new() }
            }
            _ => String::new(),
        };
        let swatch = if style.color {
            "■".to_string()
        } else {
            letter(kind).to_string()
        };
        out += &format!(
            "  {} {}{:>8}{:>8}   {}\n",
            style.fg(rgb(kind), &swatch),
            pad(&format!("{}{count}", label(kind, report.agent)), 34),
            tokens(n),
            percent(n, total),
            owner
        );
    }

    if saved > 0 {
        let swatch = if style.color {
            "▒".to_string()
        } else {
            "x".to_string()
        };
        out += &format!(
            "  {} {}{:>8}{:>8}   {}\n",
            style.fg(SAVED, &swatch),
            pad("Saved by gglint slim --fix", 34),
            tokens(saved),
            "",
            style.dim("undo with --restore")
        );
    }
    out
}

/// What you control, the biggest items, and what turning off the unused ones would save.
fn controls(style: &Style, report: &Report) -> String {
    let b = report.breakdown;
    let total = b.total();
    let mut out = String::new();
    let parts: Vec<(Kind, usize)> = Kind::ORDER
        .iter()
        .map(|&k| (k, b.size(k)))
        .filter(|&(_, n)| n > 0)
        .collect();
    let yours: usize = parts.iter().filter(|(k, _)| k.yours()).map(|(_, n)| n).sum();
    out += &format!(
        "\n  You control {} of every request.\n",
        style.bold(&format!("≈ {} tokens ({})", tokens(yours), percent(yours, total)))
    );

    // The biggest things you control, grouped: skills by plugin, then MCP servers and rules.
    let used = |index: usize| report.used_in.map(|u| u[index]);
    let mut lines: Vec<(usize, String)> = Vec::new();
    let mut unused_chars = 0usize;
    let mut unused_skills = 0usize;
    let skills: Vec<(usize, &Item)> = b
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.kind == Kind::Skills)
        .collect();
    if !skills.is_empty() {
        let mut groups: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
        for &(index, item) in &skills {
            let g = groups.entry(item.group.as_str()).or_default();
            g.0 += 1;
            g.1 += item.chars;
            if used(index).unwrap_or(1) > 0 {
                g.2 += 1;
            } else {
                unused_chars += item.chars;
                unused_skills += 1;
            }
        }
        let used_total: usize = groups.values().map(|g| g.2).sum();
        let mark = if report.used_in.is_some() && used_total == skills.len() {
            style.fg((0x97, 0xC4, 0x59), "✓")
        } else if report.used_in.is_some() && used_total * 4 < skills.len() {
            style.fg((0xF0, 0x95, 0x95), "✗")
        } else {
            style.fg((0xFA, 0xC7, 0x75), "!")
        };
        let usage = match report.used_in {
            Some(_) => format!("{used_total} used in {} days", report.days),
            None => String::new(),
        };
        lines.push((
            b.size(Kind::Skills),
            format!(
                "  {mark} {}{:>8}   {}\n",
                pad(&format!("{} skills listed on every request", skills.len()), 46),
                tokens(b.size(Kind::Skills)),
                style.dim(&usage)
            ),
        ));
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|g| std::cmp::Reverse(g.1.1));
        for (group, (count, chars, in_use)) in groups.into_iter().take(6) {
            let name = if group.is_empty() { "other" } else { group };
            let usage = match report.used_in {
                Some(_) if in_use == 0 => "not used".to_string(),
                Some(_) => format!("{in_use} of {count} used"),
                None => String::new(),
            };
            lines.push((
                chars,
                style.dim(&format!(
                    "      {}{:>8}   {}\n",
                    pad(
                        &format!("{name} · {count} skill{}", if count == 1 { "" } else { "s" }),
                        44
                    ),
                    tokens(chars),
                    usage
                )),
            ));
        }
    }
    let mut servers: Vec<(usize, &Item)> = b
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.kind == Kind::Mcp)
        .collect();
    servers.sort_by_key(|s| std::cmp::Reverse(s.1.chars));
    for (index, item) in servers.into_iter().take(8) {
        let (mark, usage) = match used(index) {
            Some(0) => {
                unused_chars += item.chars;
                (style.fg((0xFA, 0xC7, 0x75), "!"), "not used".to_string())
            }
            Some(n) => (
                style.fg((0x97, 0xC4, 0x59), "✓"),
                format!("used in {n} session{}", if n == 1 { "" } else { "s" }),
            ),
            None => (style.dim("·"), String::new()),
        };
        lines.push((
            item.chars,
            format!(
                "  {mark} {}{:>8}   {}\n",
                pad(&format!("MCP server {}", item.name), 46),
                tokens(item.chars),
                style.dim(&usage)
            ),
        ));
    }
    for item in b.items.iter().filter(|i| i.kind == Kind::Rules) {
        let mark = if item.chars > 20_000 {
            style.fg((0xFA, 0xC7, 0x75), "!")
        } else {
            style.fg((0x97, 0xC4, 0x59), "✓")
        };
        lines.push((
            item.chars,
            format!(
                "  {mark} {}{:>8}\n",
                pad(&shorten(&item.name, 46), 46),
                tokens(item.chars)
            ),
        ));
    }
    if !lines.is_empty() {
        out += &format!("\n  {}\n", style.dim("Biggest things you control"));
        for (_, line) in lines {
            out += &line;
        }
    }

    match report.used_in {
        Some(_) if unused_chars > 0 => {
            out += &format!(
                "\n  Turning off what you haven't used in {} days ({} session logs read) would save\n  {} per request ({}).\n",
                report.days,
                report.sessions,
                style.fg((0x97, 0xC4, 0x59), &format!("≈ {} tokens", tokens(unused_chars))),
                percent(unused_chars, total)
            );
            if unused_skills > 0 {
                out += &format!(
                    "  {}\n",
                    style.dim(&format!(
                        "That's {unused_skills} skills and the MCP servers marked ! above."
                    ))
                );
            }
        }
        Some(_) => {}
        None => out += &format!("\n  {}\n", style.dim("No session logs found, so usage isn't shown.")),
    }
    out
}

fn shorten(path: &str, width: usize) -> String {
    let n = path.chars().count();
    if n <= width {
        return path.to_string();
    }
    let tail: String = path.chars().skip(n - (width - 1)).collect();
    format!("…{tail}")
}
