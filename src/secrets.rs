//! Finds secrets written out in the files that configure coding agents: MCP config files,
//! settings, and instruction files such as `CLAUDE.md`.
//!
//! Two kinds of finding:
//!
//! - `inline-secret`: text in the format of a well-known credential (a GitHub token, an AWS
//!   access key ID, a private key block).
//! - `inline-credential`: a value written out under a name such as `token`, `password` or
//!   `Authorization`, in a JSON or TOML file, that isn't a reference to an environment
//!   variable.
//!
//! Nothing here prints, stores or sends a secret's value: findings carry the kind, the key
//! it's under and where it is. Where the agent can read a value from the environment,
//! `apply_fixes` replaces the secret with a reference to a variable, such as `${env:GITHUB_TOKEN}`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use crate::agent_files::{self, AgentFiles};
use crate::git_index;
use crate::harness::{Harness, Location, ignored_by_git};
use crate::report::{Diagnostic, Severity};

/// Files bigger than this aren't agent configuration, and aren't read.
const MAX_FILE_SIZE: u64 = 1 << 20;

/// The agent that keeps `relative` among its settings or personal files, when one does: an
/// agent that saves the commands you allow saves them to one of those.
fn settings_owner(relative: &str) -> Option<&'static AgentFiles> {
    agent_files::owner(relative).filter(|_| is_config(Path::new(relative)))
}

/// What to scan.
#[derive(Clone, Debug)]
pub enum Scope {
    /// Every agent file in the repository.
    Known,
    /// The agent files with changes staged in git.
    Staged,
    /// These files, whatever they are: what a pre-commit hook passes.
    Files(Vec<PathBuf>),
}

/// A secret that `apply_fixes` can replace with a reference to an environment variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingFix {
    pub path: PathBuf,
    pub relative_path: PathBuf,
    /// 1-based.
    pub line: usize,
    /// Byte offsets of the secret in its line.
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub files: usize,
    pub diagnostics: Vec<Diagnostic>,
    pub fixes: Vec<PendingFix>,
    /// Personal agent files that git doesn't ignore, relative to the root, for
    /// `ignore_local_files` to add to `.gitignore`.
    pub ignore: Vec<PathBuf>,
}

/// One secret found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hit {
    /// 1-based.
    line: usize,
    /// Byte offsets in the line.
    start: usize,
    end: usize,
    /// 1-based, in characters.
    column: usize,
    rule: &'static str,
    kind: String,
    /// The name it's written under: `GITHUB_TOKEN` in `"GITHUB_TOKEN": "ghp_…"`.
    key: Option<String>,
    /// The environment variable to read it from instead.
    env: String,
    /// Whether the key is one whose value an agent reads as an environment or header value, so
    /// a reference works there.
    replaceable: bool,
    /// Whether it's written in a command line, such as a command Claude Code saved as allowed.
    command: bool,
}

struct Detector {
    prefixes: &'static [&'static str],
    kind: &'static str,
    env: &'static str,
    /// How many characters of `charset` follow the prefix.
    min: usize,
    max: Option<usize>,
    charset: fn(char) -> bool,
}

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn dash(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn upper(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit()
}

/// Earlier entries win where two match the same text: `sk-ant-` before `sk-`.
const DETECTORS: &[Detector] = &[
    Detector {
        prefixes: &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"],
        kind: "GitHub token",
        env: "GITHUB_TOKEN",
        min: 36,
        max: None,
        charset: alnum,
    },
    Detector {
        prefixes: &["github_pat_"],
        kind: "GitHub token",
        env: "GITHUB_TOKEN",
        min: 22,
        max: None,
        charset: word,
    },
    Detector {
        prefixes: &["sk-ant-"],
        kind: "Anthropic API key",
        env: "ANTHROPIC_API_KEY",
        min: 20,
        max: None,
        charset: dash,
    },
    Detector {
        prefixes: &["sk-"],
        kind: "API key",
        env: "API_KEY",
        min: 20,
        max: None,
        charset: dash,
    },
    Detector {
        prefixes: &["AKIA", "ASIA"],
        kind: "AWS access key ID",
        env: "AWS_ACCESS_KEY_ID",
        min: 16,
        max: Some(16),
        charset: upper,
    },
    Detector {
        prefixes: &["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"],
        kind: "Slack token",
        env: "SLACK_TOKEN",
        min: 10,
        max: None,
        charset: dash,
    },
    Detector {
        prefixes: &["AIza"],
        kind: "Google API key",
        env: "GOOGLE_API_KEY",
        min: 35,
        max: Some(35),
        charset: dash,
    },
    Detector {
        prefixes: &["sk_live_", "rk_live_"],
        kind: "Stripe key",
        env: "STRIPE_API_KEY",
        min: 16,
        max: None,
        charset: alnum,
    },
    Detector {
        prefixes: &["glpat-"],
        kind: "GitLab token",
        env: "GITLAB_TOKEN",
        min: 20,
        max: None,
        charset: dash,
    },
    Detector {
        prefixes: &["npm_"],
        kind: "npm token",
        env: "NPM_TOKEN",
        min: 36,
        max: Some(36),
        charset: alnum,
    },
];

/// Words in a key's name that say its value is a credential.
const SENSITIVE_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "apikey",
    "credential",
    "credentials",
    "authorization",
    "bearer",
    "passphrase",
];

/// Pairs of consecutive words that say the same: `api_key`, `privateKey`.
const SENSITIVE_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("private", "key"),
    ("access", "key"),
    ("secret", "key"),
    ("auth", "key"),
];

/// Words that say the value names or locates a credential instead of being one:
/// `bearer_token_env_var = "GITHUB_TOKEN"`, `tokenFile`.
const REFERENCE_WORDS: &[&str] = &[
    "env", "var", "vars", "file", "path", "url", "uri", "endpoint", "header", "headers", "name", "type", "helper",
    "command", "cmd", "ref",
];

/// Keys under which an agent reads a command, arguments or a URL, where it writes an
/// environment variable another way than in the value of a variable or header.
const COMMAND_LINE_KEYS: &[&str] = &["url", "serverurl", "httpurl", "command", "args"];

/// The words in a key's name, lowercase: `apiKey` and `API_KEY` are both `api`, `key`.
fn words(key: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for c in key.chars() {
        if !c.is_ascii_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current).to_ascii_lowercase());
            }
            previous_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && previous_lower && !current.is_empty() {
            words.push(std::mem::take(&mut current).to_ascii_lowercase());
        }
        current.push(c);
        previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    if !current.is_empty() {
        words.push(current.to_ascii_lowercase());
    }
    words
}

/// Words that say a name is a credential when they end a name written as one word:
/// `PGPASSWORD`, `ACCESSTOKEN`.
const GLUED_ENDINGS: &[&str] = &["token", "secret", "password", "passwd", "apikey", "passphrase"];

fn names_a_credential(key: &str) -> bool {
    // The working directory, not a password.
    if key.eq_ignore_ascii_case("pwd") {
        return false;
    }
    let words = words(key);
    if words.iter().any(|w| REFERENCE_WORDS.contains(&w.as_str())) {
        return false;
    }
    words.iter().any(|w| SENSITIVE_WORDS.contains(&w.as_str()))
        || words
            .windows(2)
            .any(|pair| SENSITIVE_PAIRS.contains(&(pair[0].as_str(), pair[1].as_str())))
        || words.iter().any(|w| {
            GLUED_ENDINGS
                .iter()
                .any(|ending| w.len() > ending.len() && w.ends_with(ending))
        })
}

/// Where a run of characters that `keep` accepts, ending at byte `end` of `line`, starts.
fn run_start(line: &str, end: usize, keep: impl Fn(char) -> bool) -> usize {
    line[..end]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| keep(c))
        .last()
        .map_or(end, |(index, _)| index)
}

/// The number of spaces at the start of `text`.
fn spaces(text: &str) -> usize {
    text.len() - text.trim_start_matches(' ').len()
}

/// Whether `c` ends a value written without quotes in a command line.
fn ends_value(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '`' | ',' | ';' | ')' | '|' | '&')
}

/// The byte range of the value that starts at byte `at` of `line`: what's inside the quotes
/// of a quoted one (a JSON-escaped `\"` too), else the characters up to the end of the word.
fn command_value(line: &str, at: usize) -> Option<(usize, usize)> {
    let rest = &line[at..];
    for quote in ["\\\"", "\"", "'"] {
        if let Some(inner) = rest.strip_prefix(quote) {
            let start = at + quote.len();
            return inner.find(quote).map(|close| (start, start + close));
        }
    }
    let end = rest.find(ends_value).unwrap_or(rest.len());
    (end > 0).then_some((at, at + end))
}

/// Whether `value` is code or the name of a variable rather than a secret: a call or an
/// index, a dotted name such as `process.env.KEY`, or a name such as `MY_TOKEN`.
fn looks_like_code(value: &str) -> bool {
    // TypeScript's `process.env.KEY!` and a negation, `!!creds.token`, are code too.
    let value = value.trim_matches('!');
    let identifier = |part: &str| {
        (1..=24).contains(&part.len())
            && part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    value.contains(['(', ')', '[', ']', '{', '}', '<', '>'])
        || value.contains('.') && value.split('.').all(identifier)
        || names_a_variable(value)
}

/// Whether `value` is written like the name of an environment variable, such as `MY_TOKEN` or
/// the placeholder `OPENAI_API_KEY_HERE`, rather than being a secret.
fn names_a_variable(value: &str) -> bool {
    value.contains('_')
        && value.starts_with(|c: char| c.is_ascii_uppercase())
        && value
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Whether `value` names a file rather than being a secret: `./key.json`, `/etc/creds.json`,
/// or `@/run/token`, as curl and vault read a value from a file.
fn looks_like_path(value: &str) -> bool {
    let value = value.strip_prefix('@').unwrap_or(value);
    let extension = value.rsplit_once('.').is_some_and(|(_, extension)| {
        (2..=5).contains(&extension.len()) && extension.chars().all(|c| c.is_ascii_alphanumeric())
    });
    value.starts_with(['/', '~'])
        || value.starts_with("./")
        || value.starts_with("../")
        || value.contains('/') && extension
}

/// Whether `part` of a value is random, as the body of a key is: 16 characters or more, with a
/// digit.
fn random(part: &str) -> bool {
    part.len() >= 16 && part.contains(|c: char| c.is_ascii_digit())
}

/// Whether `value`, written under `name`, is something other than a credential, though it
/// looks like one: a URL, whose password is read on its own; an email address, as of a key's
/// owner; a date, as of when a password was set; the name of an option or a CSS variable, `--ly-h1-xl`; or words that repeat the
/// name, a type or placeholder named for the credential: `Ed25519PrivateKey` under
/// `private_key`, `base64-api-key` under `api_key`.
fn something_else(name: &str, value: &str) -> bool {
    let date = value.len() >= 10
        && value.bytes().take(10).enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    // The name's words and a couple more; a key's random body makes many words, or a long one.
    let (name_words, value_words) = (words(name), words(value));
    let repeats_name = value_words.len() <= name_words.len() + 2
        && !value_words.iter().any(|word| random(word))
        && name_words.iter().all(|word| value_words.contains(word));
    let email = value.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty()
            && user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
            && host.rsplit_once('.').is_some_and(|(domain, top)| {
                !domain.is_empty()
                    && domain
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                    && top.len() >= 2
                    && top.chars().all(|c| c.is_ascii_alphabetic())
            })
    });
    value.contains("://") || email || date || value.starts_with("--") || repeats_name
}

/// Whether `value` has a digit or a symbol other than the `-`, `_` and `.` that join words.
/// Commands and the prose around them are full of words and names (`Ownership`,
/// `publicAccessToken`, `app-reader`, `database/creds/readonly`); a secret almost always has one.
fn beyond_words(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.is_ascii_digit() || !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.' | '/'))
}

/// The secrets written into command lines in `line`, as the byte range of each and the name
/// it's given: a header (`Authorization: Bearer …`), a variable set for a command
/// (`PGPASSWORD=… psql`), an option (`--token …`, `sshpass -p …`, `mysql -p…`), or an option
/// and the value after it in a JSON list of arguments. This is how a command Claude Code saved
/// as allowed carries a secret.
fn command_secrets(line: &str) -> Vec<(usize, usize, String)> {
    let mut found = Vec::new();
    // The value is found only for a name that holds a credential: most don't.
    let mut accept = |name: &str, span: &dyn Fn() -> Option<(usize, usize)>| {
        if !names_a_credential(name) {
            return;
        }
        let Some((start, end)) = span() else {
            return;
        };
        let value = &line[start..end];
        // An unquoted value ends at a comma, so `A=x,y` is seen as `x` before `,y`.
        let listed = line[end..].starts_with(',') && line[end + 1..].starts_with(|c: char| c.is_ascii_alphanumeric());
        if !is_reference(value)
            && !placeholder(value)
            && !listed
            && !is_list(value)
            && credential_like(value)
            && beyond_words(value)
            && !looks_like_code(value)
            && !looks_like_path(value)
            && !something_else(name, value)
        {
            found.push((start, end, name.to_string()));
        }
    };

    // A header: `Authorization: Bearer …`, `X-Api-Key: …`.
    for (colon, _) in line.match_indices(':') {
        let start = run_start(line, colon, |c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let gap = spaces(&line[colon + 1..]);
        if start == colon || gap == 0 {
            continue;
        }
        let mut at = colon + 1 + gap;
        let scheme = ["Bearer ", "Basic ", "Token "].iter().find(|scheme| {
            line[at..]
                .get(..scheme.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
        });
        let shortest = match scheme {
            Some(scheme) => {
                at += scheme.len();
                if scheme.starts_with("Basic") {
                    0
                } else {
                    MIN_BEARER_TOKEN
                }
            }
            None => 0,
        };
        accept(&line[start..colon], &|| {
            command_value(line, at).filter(|&(start, end)| end - start >= shortest)
        });
    }

    // A variable set for a command: `PGPASSWORD=… psql`, `export API_TOKEN=…`.
    for (equals, _) in line.match_indices('=') {
        let start = run_start(line, equals, |c| c.is_ascii_alphanumeric() || c == '_');
        // `--password=…` is an option, read below; `a == b` and `key = "…"` aren't commands.
        if start == equals || line[..start].ends_with('-') || line[equals + 1..].starts_with(['=', ' ']) {
            continue;
        }
        accept(&line[start..equals], &|| command_value(line, equals + 1));
    }

    // An option: `--token …`, `--password=…`, or `"--api-key", "…"` in a list of arguments.
    for (dashes, _) in line.match_indices("--") {
        if line[..dashes].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-') {
            continue;
        }
        let name_start = dashes + 2;
        let name_end = name_start
            + line[name_start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .unwrap_or(line.len() - name_start);
        let name = &line[name_start..name_end];
        let mut at = name_end;
        if line[at..].starts_with('=') {
            at += 1;
        } else {
            let quoted = ["\\\"", "\""].iter().find(|quote| line[at..].starts_with(*quote));
            if let Some(quote) = quoted {
                at += quote.len();
                at += spaces(&line[at..]);
                if !line[at..].starts_with(',') {
                    continue;
                }
                at += 1;
                // Every argument in a list is a string: `"--password", required=True` is code.
                at += spaces(&line[at..]);
                if !line[at..].starts_with(['"', '\'', '\\']) {
                    continue;
                }
            } else if spaces(&line[at..]) == 0 {
                continue;
            }
            at += spaces(&line[at..]);
        }
        accept(name, &|| {
            command_value(line, at).filter(|&(start, _)| !line[start..].starts_with('-'))
        });
    }

    // A password given with `-p`: `sshpass -p …`, `mysql -p…`.
    if let Some(at) = line.find("sshpass -p") {
        let at = at + "sshpass -p".len();
        accept("password", &|| command_value(line, at + spaces(&line[at..])));
    }
    if let Some(program) = line.find("mysql").or_else(|| line.find("mariadb")) {
        for (option, _) in line[program..].match_indices(" -p") {
            let at = program + option + " -p".len();
            if line[at..].starts_with(|c: char| !ends_value(c)) {
                accept("password", &|| command_value(line, at));
            }
        }
    }
    found
}

/// Text that stands in for a secret in documentation and templates, or is cut short there:
/// `your-api-key`, `cal_live_abc123...`.
fn placeholder(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let distinct: BTreeSet<char> = text.chars().collect();
    distinct.len() < 5
        || [
            "your",
            "example",
            "changeme",
            "change-me",
            "placeholder",
            "xxxx",
            "****",
            "redacted",
            "todo",
            "dummy",
            "replace",
            "<",
            "1234567890",
            "...",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
}

/// Whether `value`, the text that would be the secret, is read from elsewhere in one of the
/// agents' syntaxes instead: `${NAME}`, `${env:NAME}`, `${{ secrets.NAME }}`, `{env:NAME}`,
/// `{file:path}`, or `$NAME`, `$(command)` and `%NAME%` at its start; or filled in by a
/// template, `{{password}}`. A `$` further in is part of the text, as passwords have them.
fn is_reference(value: &str) -> bool {
    value.contains("${")
        || value.contains("{{")
        || value.contains("{env:")
        || value.contains("{file:")
        || value.starts_with(['$', '%'])
}

/// The fewest characters in a token after `Bearer ` or `Token `: those are generated, so a
/// shorter one, `Bearer token123`, is an example.
const MIN_BEARER_TOKEN: usize = 16;

/// Whether `value` is a list of names, `zohoOAuth2Api,salesforceOAuth2Api`, as a setting about
/// credentials holds, rather than a credential.
fn is_list(value: &str) -> bool {
    let mut parts = value.split(',');
    value.contains(',')
        && parts.all(|part| part.len() > 2 && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
}

/// Whether `value` looks like a credential: long enough, no spaces, and not made of a
/// single kind of letters, which is how words and names look.
fn credential_like(value: &str) -> bool {
    let lower = value.chars().any(|c| c.is_ascii_lowercase());
    let upper = value.chars().any(|c| c.is_ascii_uppercase());
    let digit = value.chars().any(|c| c.is_ascii_digit());
    let symbol = value.chars().any(|c| !c.is_ascii_alphanumeric());
    value.len() >= 8 && !value.chars().any(char::is_whitespace) && (digit || symbol || (lower && upper))
}

/// A string, an identifier, a `:` or `=`, or anything else, in a line of JSON or TOML.
enum Token<'a> {
    Text { value: &'a str, start: usize, end: usize },
    Name(&'a str),
    Separator,
    Other,
}

fn tokens(line: &str) -> Vec<Token<'_>> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'"' | b'\'' => {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j] != c {
                    if bytes[j] == b'\\' && c == b'"' {
                        j += 1;
                    }
                    j += 1;
                }
                let end = j.min(bytes.len());
                tokens.push(Token::Text {
                    value: &line[start..end],
                    start,
                    end,
                });
                i = j + 1;
            }
            b':' | b'=' => {
                tokens.push(Token::Separator);
                i += 1;
            }
            c if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-') => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.' | b'-')) {
                    i += 1;
                }
                tokens.push(Token::Name(&line[start..i]));
            }
            _ => {
                if !c.is_ascii_whitespace() {
                    tokens.push(Token::Other);
                }
                i += 1;
            }
        }
    }
    tokens
}

/// A key and the string written for it, in one line: `"key": "value"` or `key = "value"`.
struct Pair<'a> {
    key: &'a str,
    value: &'a str,
    /// Byte offsets of the value, without its quotes.
    start: usize,
    end: usize,
}

fn pairs(line: &str) -> Vec<Pair<'_>> {
    let tokens = tokens(line);
    tokens
        .windows(3)
        .filter_map(|window| match window {
            [
                Token::Text { value: key, .. } | Token::Name(key),
                Token::Separator,
                Token::Text { value, start, end },
            ] => Some(Pair {
                key,
                value,
                start: *start,
                end: *end,
            }),
            _ => None,
        })
        .collect()
}

/// The environment variable to read a secret under `key` from: the key itself when it's
/// written like a variable's name, else a name made from its words.
fn env_name(key: &str, fallback: &str) -> String {
    let like_variable = key.len() > 2
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && key.starts_with(|c: char| c.is_ascii_uppercase());
    if like_variable {
        return key.to_string();
    }
    let words = words(key);
    match words.as_slice() {
        [] => fallback.to_string(),
        [only] if only == "authorization" => "AUTH_TOKEN".to_string(),
        words => words.join("_").to_ascii_uppercase(),
    }
}

/// Hosts that are this machine: a password for one is a local setup, not a secret.
const LOCAL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "0.0.0.0", "[::1]"];

/// Whether `host` is kept for examples, where no one runs a server: `example.com`, `.org` and
/// `.net`, and names ending in `.example`, `.test` or `.invalid` (RFC 2606).
fn is_example_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    [
        "example.com",
        "example.org",
        "example.net",
        "example",
        "test",
        "invalid",
    ]
    .iter()
    .any(|name| host == *name || host.ends_with(&format!(".{name}")))
}

/// Words that stand in for the password in an example URL.
const FILLER_PASSWORDS: &[&str] = &["password", "pass", "passwd", "pwd", "pw", "secret"];

/// Whether `value` could be a real password: 6 characters or more, with a digit, a symbol
/// or both cases of letters.
fn password_like(value: &str) -> bool {
    let lower = value.chars().any(|c| c.is_ascii_lowercase());
    let upper = value.chars().any(|c| c.is_ascii_uppercase());
    let digit = value.chars().any(|c| c.is_ascii_digit());
    let symbol = value.chars().any(|c| !c.is_ascii_alphanumeric());
    value.len() >= 6 && (digit || symbol || (lower && upper))
}

/// The byte ranges in `line` of passwords written into URLs: `secret` in
/// `postgresql://user:secret@host/db`.
fn url_passwords(line: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for (separator, _) in line.match_indices("://") {
        if !line[..separator].ends_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let start = separator + 3;
        let rest = &line[start..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | '`' | '<' | '>' | '\\' | ')' | ']')
            })
            .unwrap_or(rest.len());
        let authority = &rest[..end];
        let Some(at) = authority.rfind('@') else {
            continue;
        };
        let Some((user, password)) = authority[..at].split_once(':') else {
            continue;
        };
        // An IPv6 host is in brackets, `[::1]`, where a `]` doesn't end the URL.
        let after = &rest[at + 1..];
        let host = match after.find(']') {
            Some(close) if after.starts_with('[') => &after[..=close],
            _ => authority[at + 1..].split(':').next().unwrap_or_default(),
        };
        if password == user
            || host.is_empty()
            || LOCAL_HOSTS.contains(&host.to_ascii_lowercase().as_str())
            || is_example_host(host)
            || FILLER_PASSWORDS.contains(&password.to_ascii_lowercase().as_str())
            || is_reference(password)
            || placeholder(password)
            || !password_like(password)
        {
            continue;
        }
        let begin = start + user.len() + 1;
        found.push((begin, begin + password.len()));
    }
    found
}

/// The variable for the password in the URL under `key`: `DATABASE_PASSWORD` for
/// `DATABASE_URL`. `None` when the key isn't written like a variable's name.
fn password_variable(key: &str) -> Option<String> {
    if env_name(key, "") != key {
        return None;
    }
    ["_URL", "_URI", "_DSN"]
        .iter()
        .find_map(|suffix| key.strip_suffix(suffix))
        .map(|stem| format!("{stem}_PASSWORD"))
}

fn column(line: &str, offset: usize) -> usize {
    line[..offset].chars().count() + 1
}

/// Every secret in `text`. `config` is whether it's JSON or TOML, where a value under a
/// key such as `token` counts too.
/// Where each detector's prefixes start in `line`, in the order the detectors and their
/// prefixes are listed, then by position: one pass over the line, looking only where a byte
/// can start a prefix, instead of one search per prefix.
fn prefix_matches(line: &str) -> Vec<(&'static Detector, &'static &'static str, usize)> {
    static FIRST_BYTES: OnceLock<[bool; 256]> = OnceLock::new();
    let first_bytes = FIRST_BYTES.get_or_init(|| {
        let mut table = [false; 256];
        for prefix in DETECTORS.iter().flat_map(|detector| detector.prefixes) {
            table[usize::from(prefix.as_bytes()[0])] = true;
        }
        table
    });
    let mut matches: Vec<(usize, usize, usize)> = Vec::new();
    for (start, &byte) in line.as_bytes().iter().enumerate() {
        if !first_bytes[usize::from(byte)] {
            continue;
        }
        for (d, detector) in DETECTORS.iter().enumerate() {
            for (p, prefix) in detector.prefixes.iter().enumerate() {
                if line.as_bytes()[start..].starts_with(prefix.as_bytes()) {
                    matches.push((d, p, start));
                }
            }
        }
    }
    matches.sort_unstable();
    matches
        .into_iter()
        .map(|(d, p, start)| (&DETECTORS[d], &DETECTORS[d].prefixes[p], start))
        .collect()
}

/// Comments that mark a line as allowed to hold what looks like a secret, in other secret
/// scanners: detect-secrets, gitleaks and TruffleHog.
const ALLOWED_MARKERS: &[&str] = &["pragma: allowlist secret", "gitleaks:allow", "trufflehog:ignore"];

fn scan_text(text: &str, config: bool) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if ALLOWED_MARKERS.iter().any(|marker| line.contains(marker)) {
            continue;
        }
        // Most lines need no pairs: they're read only for a line with a finding, or of a config file.
        let line_pairs = std::cell::OnceCell::new();
        let pairs = || line_pairs.get_or_init(|| pairs(line));
        // The hits in this line start here.
        let first = hits.len();

        let mut spans: Vec<(usize, usize, &Detector)> = Vec::new();
        for (detector, prefix, start) in prefix_matches(line) {
            if line[..start].chars().next_back().is_some_and(alnum) {
                continue;
            }
            let tail_start = start + prefix.len();
            let run: usize = line[tail_start..]
                .chars()
                .take_while(|&c| (detector.charset)(c))
                .map(char::len_utf8)
                .sum();
            let tail = &line[tail_start..tail_start + run];
            if run < detector.min || detector.max.is_some_and(|max| run != max) || placeholder(tail) {
                continue;
            }
            // Many names start with `sk-` (`sk-image-generation-v2`); a key has a long
            // random part with a digit in it.
            if *prefix == "sk-" && !tail.split(['-', '_']).any(random) {
                continue;
            }
            let end = tail_start + run;
            if spans.iter().any(|&(s, e, _)| start < e && s < end) {
                continue;
            }
            spans.push((start, end, detector));
        }
        spans.sort_by_key(|span| span.0);
        for (start, end, detector) in spans {
            let pair = pairs().iter().find(|pair| pair.start <= start && end <= pair.end);
            let key = pair.map(|pair| pair.key.to_string());
            let replaceable = key
                .as_deref()
                .is_some_and(|key| !COMMAND_LINE_KEYS.contains(&key.to_ascii_lowercase().as_str()));
            hits.push(Hit {
                line: number,
                start,
                end,
                column: column(line, start),
                rule: "inline-secret",
                kind: detector.kind.to_string(),
                env: match &key {
                    Some(key) if key.len() > 2 && env_name(key, "") == *key => key.clone(),
                    _ => detector.env.to_string(),
                },
                key,
                replaceable,
                command: false,
            });
        }

        // A key's first line, `-----BEGIN RSA PRIVATE KEY-----`, not a mention of one such as
        // `-----BEGIN ... PRIVATE KEY-----`. The key goes on in the next line or after a `\n` in a
        // string, where a mention in a table or in backticks has more text after it.
        if let Some(start) = line.find("-----BEGIN ")
            && let Some((label, rest)) = line[start + "-----BEGIN ".len()..].split_once("PRIVATE KEY-----")
            && label.chars().all(|c| c.is_ascii_uppercase() || c == ' ')
            && (rest.starts_with("\\n")
                || rest
                    .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | '+'))
                    .is_empty())
        {
            hits.push(Hit {
                line: number,
                start,
                end: start + "-----BEGIN ".len(),
                column: column(line, start),
                rule: "inline-secret",
                kind: "private key".to_string(),
                key: None,
                env: "PRIVATE_KEY".to_string(),
                replaceable: false,
                command: false,
            });
        }

        for (start, end) in url_passwords(line) {
            if hits[first..].iter().any(|hit| start < hit.end && hit.start < end) {
                continue;
            }
            let key = pairs()
                .iter()
                .find(|pair| pair.start <= start && end <= pair.end)
                .map(|pair| pair.key.to_string());
            hits.push(Hit {
                line: number,
                start,
                end,
                column: column(line, start),
                rule: "inline-credential",
                kind: "password in a URL".to_string(),
                env: key
                    .as_deref()
                    .and_then(password_variable)
                    .unwrap_or_else(|| "DB_PASSWORD".to_string()),
                replaceable: key
                    .as_deref()
                    .is_some_and(|key| !COMMAND_LINE_KEYS.contains(&key.to_ascii_lowercase().as_str())),
                key,
                command: false,
            });
        }

        if config {
            for pair in pairs() {
                if !names_a_credential(pair.key) {
                    continue;
                }
                let (offset, credential, shortest) = ["Bearer ", "Basic ", "Token "]
                    .iter()
                    .find_map(|scheme| {
                        pair.value
                            .get(..scheme.len())
                            .filter(|head| head.eq_ignore_ascii_case(scheme))
                            .map(|_| {
                                let shortest = if scheme.starts_with("Basic") {
                                    0
                                } else {
                                    MIN_BEARER_TOKEN
                                };
                                (scheme.len(), &pair.value[scheme.len()..], shortest)
                            })
                    })
                    .unwrap_or((0, pair.value, 0));
                // The credential is what's judged, as in a command line: `Bearer $TOKEN` reads
                // the environment as surely as `$TOKEN` does.
                if is_reference(credential)
                    || something_else(pair.key, credential)
                    || looks_like_path(credential)
                    || names_a_variable(credential)
                    || placeholder(credential)
                    || is_list(credential)
                    || credential.len() < shortest
                    || !credential_like(credential)
                {
                    continue;
                }
                // Another secret in the line doesn't hide this one, unless it's the same text.
                let start = pair.start + offset;
                if hits[first..].iter().any(|hit| start < hit.end && hit.start < pair.end) {
                    continue;
                }
                hits.push(Hit {
                    line: number,
                    start: pair.start + offset,
                    end: pair.end,
                    column: column(line, pair.start + offset),
                    rule: "inline-credential",
                    kind: "credential".to_string(),
                    key: Some(pair.key.to_string()),
                    env: env_name(pair.key, "API_TOKEN"),
                    replaceable: !COMMAND_LINE_KEYS.contains(&pair.key.to_ascii_lowercase().as_str()),
                    command: false,
                });
            }
        }

        for (start, end, name) in command_secrets(line) {
            if hits[first..].iter().any(|hit| start < hit.end && hit.start < end) {
                continue;
            }
            hits.push(Hit {
                line: number,
                start,
                end,
                column: column(line, start),
                rule: "inline-credential",
                kind: "credential".to_string(),
                env: env_name(&name, "API_TOKEN"),
                key: Some(name),
                replaceable: false,
                command: true,
            });
        }
    }
    hits
}

fn is_config(path: &Path) -> bool {
    // Kiro's older hooks are JSON files named `*.kiro.hook`.
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("json" | "jsonc" | "toml" | "hook" | "yaml" | "yml")
    )
}

/// `path` relative to `root`, written with `/`.
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Whether `relative`, a path under the root, is one of the agent files gglint reads.
fn is_agent_file(relative: &Path) -> bool {
    agent_files::is_agent_file(&slashed(relative))
}

/// Where an agent file named by its path belongs: the folder it's in and its path under that
/// folder. A path under the current directory is taken from there, as a hook runs at the top
/// of the repository; any other is read from its end, the shortest tail that's an agent file,
/// so `/repo/.cursor/mcp.json` is `.cursor/mcp.json` in `/repo`. `None` for any other file, as
/// a hook tool such as lint-staged passes every file.
fn agent_file_in(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let current = std::env::current_dir().ok();
    let from_here = match &current {
        Some(current) if path.is_absolute() => path.strip_prefix(current).ok(),
        _ if path.is_relative() => Some(path),
        _ => None,
    };
    if let Some(relative) = from_here.filter(|relative| is_agent_file(relative)) {
        return Some((PathBuf::from("."), relative.to_path_buf()));
    }
    let components: Vec<_> = path.components().collect();
    (1..=components.len()).find_map(|length| {
        let split = components.len() - length;
        let relative: PathBuf = components[split..].iter().collect();
        is_agent_file(&relative).then(|| {
            let base: PathBuf = components[..split].iter().collect();
            (
                if base.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    base
                },
                relative,
            )
        })
    })
}

/// Folders a repository keeps others' code or build output in, which no walk enters: a skill
/// can install its own dependencies inside an agent folder.
const NOT_AGENT_FOLDERS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "vendor",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
];

/// The files under `directory`, relative to `root`, at any depth, without following links to
/// folders. `skip` folders aren't entered.
fn walk(root: &Path, directory: &Path, skip: &[&str], files: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root.join(directory)) else {
        return;
    };
    for entry in entries.flatten() {
        let (Ok(kind), Some(name)) = (entry.file_type(), entry.file_name().to_str().map(str::to_string)) else {
            continue;
        };
        // Named with `/` on every system, as the agent table and git name files: a path joined
        // with `\` on Windows wouldn't print the same, or be the same file in the set.
        let relative = match directory.to_str() {
            Some("") => PathBuf::from(name),
            Some(directory) => PathBuf::from(format!("{directory}/{name}")),
            None => continue,
        };
        if kind.is_dir() {
            if !skip.iter().any(|name| entry.file_name() == *name) {
                walk(root, &relative, skip, files);
            }
        } else {
            files.insert(relative);
        }
    }
}

/// The agent files git tracks under `root`, relative to it: read from git's index, which is
/// far faster than walking the folders, and leaves out what `.gitignore` does. The index file
/// is read directly where it can be, as starting git takes longer than reading it. `None`
/// outside a repository.
fn tracked_agent_files(root: &Path) -> Option<Vec<PathBuf>> {
    if let Some(tracked) = git_index::tracked_files(root, agent_files::is_agent_file) {
        return Some(tracked.into_iter().map(PathBuf::from).collect());
    }
    let output = Command::new("git")
        .args(["ls-files", "-z", "--cached"])
        .current_dir(root)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then(|| {
        output
            .stdout
            .split(|&byte| byte == 0)
            .filter_map(|name| std::str::from_utf8(name).ok())
            .filter(|name| !name.is_empty() && agent_files::is_agent_file(name))
            .map(PathBuf::from)
            .collect()
    })
}

/// The agent files that exist under `root`, relative to it: the ones git tracks, at any depth,
/// and every agent file at the root, tracked or not, as a personal file is meant not to be.
/// Outside git, every agent file found walking the folders.
fn known_files(root: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    match tracked_agent_files(root) {
        Some(tracked) => found.extend(tracked),
        None => walk(root, Path::new(""), NOT_AGENT_FOLDERS, &mut found),
    }
    found.extend(
        agent_files::root_files()
            .chain(agent_files::anywhere_names())
            .map(PathBuf::from),
    );
    for (folder, _) in agent_files::folder_paths() {
        walk(root, Path::new(&folder), NOT_AGENT_FOLDERS, &mut found);
    }
    found.retain(|relative| is_agent_file(relative) && root.join(relative).is_file());
    found
}

/// The files with changes staged in git, relative to `root`, which can be below the top of
/// the repository.
fn staged_files(root: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let output = Command::new("git")
        .args([
            "diff",
            "--cached",
            "--name-only",
            "--relative",
            "--diff-filter=ACMR",
            "-z",
        ])
        .current_dir(root)
        .output()
        .map_err(|error| format!("can't run git to list the staged files: {error}"))?;
    if !output.status.success() {
        return Err("`git diff --cached` failed; is this a git repository?".to_string());
    }
    Ok(output
        .stdout
        .split(|&byte| byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| PathBuf::from(String::from_utf8_lossy(name).into_owned()))
        .collect())
}

/// `git cat-file --batch` in `root`, for `read_staged`: started before the staged files are
/// listed, so starting the two git processes overlaps.
fn start_cat_file(root: &Path) -> std::io::Result<Child> {
    Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}

/// The text of each of `relatives` as it's staged in git, read by `cat_file`: what the next commit
/// gets, which can differ from the file on disk. One `git cat-file` for them all, as starting
/// git once per file is most of a hook's time. `None` for a file that's too big to be agent
/// configuration, isn't text, or isn't staged.
fn read_staged(cat_file: std::io::Result<Child>, relatives: &[PathBuf]) -> Vec<Option<String>> {
    use std::io::{BufRead, Read, Write};

    let Ok(mut child) = cat_file else {
        return relatives.iter().map(|_| None).collect();
    };
    // git reads a name a line, so one with a newline in it can't be asked for.
    let names: Vec<String> = relatives
        .iter()
        .map(|relative| format!(":./{}", slashed(relative).replace('\n', "")))
        .collect();
    let mut stdin = child.stdin.take().expect("piped");
    let writer = std::thread::spawn(move || {
        for name in names {
            if writeln!(stdin, "{name}").is_err() {
                break;
            }
        }
    });
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped"));
    let texts = relatives
        .iter()
        .map(|_| {
            let mut header = String::new();
            stdout.read_line(&mut header).ok()?;
            // `<object> <type> <size>`, or `<name> missing`.
            let size: u64 = header.trim_end().rsplit(' ').next()?.parse().ok()?;
            let mut content = vec![0; usize::try_from(size).ok()? + 1];
            stdout.read_exact(&mut content).ok()?;
            content.pop();
            (size <= MAX_FILE_SIZE)
                .then(|| String::from_utf8(content).ok())
                .flatten()
        })
        .collect();
    let _ = writer.join();
    let _ = child.wait();
    texts
}

/// The text of the file at `path`, unless it's too big to be agent configuration.
fn read_on_disk(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_SIZE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Whether `relative` is in git's index under `root`: committed, or staged to be. `None`
/// outside a repository, or without git.
fn in_git_index(root: &Path, relative: &Path) -> Option<bool> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "--"])
        .arg(relative)
        .current_dir(root)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(!output.stdout.is_empty())
}

/// The `local-file` finding for a personal agent file: an error once it's in git, a warning
/// while git doesn't ignore it, and nothing once it's ignored.
fn check_local_file(root: &Path, path: &Path, relative: &Path, description: &str, check: &mut ScanResult) {
    let Some(in_index) = in_git_index(root, relative) else {
        return;
    };
    let name = slashed(relative);
    let (severity, message, fix) = if in_index {
        (
            Severity::Error,
            format!("this file is in git, but it's {description}, meant for one person's machine"),
            format!(
                "run `git rm --cached {name}` and add it to .gitignore (and to .dockerignore if you build images from this folder); if it was ever pushed, rotate what's in it"
            ),
        )
    } else if !ignored_by_git(root, relative) {
        (
            Severity::Warning,
            format!("git doesn't ignore this file, so it can be committed by accident; it's {description}"),
            "add it to .gitignore (and to .dockerignore if you build images from this folder); `gglint secrets --fix` adds it to .gitignore".to_string(),
        )
    } else {
        return;
    };
    check.ignore.push(relative.to_path_buf());
    check.diagnostics.push(Diagnostic {
        rule: "local-file",
        severity,
        path: path.to_path_buf(),
        relative_path: relative.to_path_buf(),
        location: Location { line: 1, column: 1 },
        message,
        fix: Some(fix),
        related: Vec::new(),
    });
}

/// The secrets in each of `files`, scanned on every core: a large repository's agent files
/// are megabytes of text. With `staged`, `texts` holds each file's text as staged in git;
/// otherwise each file is read from disk. `None` for a file that can't be read or isn't text.
fn scan_in_parallel(
    files: &[(PathBuf, PathBuf, PathBuf)],
    texts: &mut [Option<String>],
    staged: bool,
) -> Vec<Option<Vec<Hit>>> {
    let scan = |(path, _, _): &(PathBuf, PathBuf, PathBuf), text: &mut Option<String>| {
        let text = if staged { text.take() } else { read_on_disk(path) }?;
        // A NUL byte near the start is a binary file, such as an image in a skill's folder.
        if text.as_bytes()[..text.len().min(8192)].contains(&0) {
            return None;
        }
        Some(scan_text(&text, is_config(path)))
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let chunk = files.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = files
            .chunks(chunk)
            .zip(texts.chunks_mut(chunk))
            .map(|(files, texts)| {
                scope.spawn(move || {
                    files
                        .iter()
                        .zip(texts)
                        .map(|(file, text)| scan(file, text))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a scan doesn't panic"))
            .collect()
    })
}

/// Scans the files in `scope` under `root`.
pub fn scan_files(root: &Path, scope: &Scope) -> Result<ScanResult, String> {
    let cat_file = matches!(scope, Scope::Staged).then(|| start_cat_file(root));
    // Each file, as opened from here, under the folder it belongs to, and that folder.
    let files: Vec<(PathBuf, PathBuf, PathBuf)> = match scope {
        Scope::Known => known_files(root)
            .into_iter()
            .map(|relative| (root.join(&relative), relative, root.to_path_buf()))
            .collect(),
        Scope::Staged => staged_files(root)?
            .into_iter()
            .filter(|relative| is_agent_file(relative))
            .map(|relative| (root.join(&relative), relative, root.to_path_buf()))
            .collect(),
        Scope::Files(paths) => paths
            .iter()
            .filter_map(|path| agent_file_in(path).map(|(base, relative)| (path.clone(), relative, base)))
            .collect(),
    };

    let staged = cat_file.is_some();
    let mut texts: Vec<Option<String>> = match cat_file {
        Some(cat_file) => {
            let relatives: Vec<PathBuf> = files.iter().map(|(_, relative, _)| relative.clone()).collect();
            read_staged(cat_file, &relatives)
        }
        None => files.iter().map(|_| None).collect(),
    };
    let scans = scan_in_parallel(&files, &mut texts, staged);

    let mut check = ScanResult::default();
    for ((path, relative_path, root), hits) in files.into_iter().zip(scans) {
        let root = root.as_path();
        let local = agent_files::personal_file(&slashed(&relative_path));
        if let Some(description) = local {
            check_local_file(root, &path, &relative_path, description, &mut check);
        }
        let Some(hits) = hits else {
            continue;
        };
        check.files += 1;
        let harness = Harness::of_mcp_file(&slashed(&relative_path));
        // Asked once per file with a finding: it runs git.
        let ignored = !hits.is_empty() && ignored_by_git(root, &relative_path);
        for hit in hits {
            let reference = harness
                .filter(|_| hit.replaceable)
                .and_then(|harness| harness.env_reference(&hit.env));
            let mut message = match &hit.key {
                Some(key) => format!("{} in \"{key}\" is written out in the file", hit.kind),
                None => format!("{} is written out in the file", hit.kind),
            };
            if ignored {
                message.push_str(" (the file is gitignored, so it isn't committed)");
            }
            let fix = match (&reference, harness) {
                _ if hit.command => {
                    let saved = match settings_owner(&slashed(&relative_path)) {
                        Some(owner) if owner.harness == Some(Harness::ClaudeCode) => {
                            "if Claude Code saved the command as allowed, remove it with /permissions; ".to_string()
                        }
                        Some(owner) => format!(
                            "if {} saved the command as allowed, delete it from this file; ",
                            owner.name
                        ),
                        None => String::new(),
                    };
                    format!(
                        "take it out of the command and pass it from your environment, as ${}; {saved}rotate it, as it stays in git history once committed",
                        hit.env
                    )
                }
                (Some(reference), _) => format!(
                    "use {reference} and set {} in your environment; rotate it, as it stays in git history once committed",
                    hit.env
                ),
                // Codex has no `${VAR}` in a value: it names the variable in another key.
                (None, Some(Harness::Codex)) => format!(
                    "in Codex, use `bearer_token_env_var = \"{0}\"` for a Bearer token, or `env_http_headers = {{ Header = \"{0}\" }}` for another header, and set {0} in your environment; rotate it",
                    hit.env
                ),
                // An agent with no way gglint knows of to read a variable in this file: telling
                // it to read one would have it write what the agent ignores, or refuses, as Kilo
                // Code skips its whole file over `{env:VAR}`. The person's own config can hold it.
                (None, Some(harness)) if harness.env_reference(&hit.env).is_none() => {
                    let name = harness.display_name();
                    let bearer = harness
                        .bearer_token_key()
                        .filter(|_| hit.key.as_deref().is_some_and(|key| key.eq_ignore_ascii_case("Authorization")))
                        .map(|key| format!(", or name the variable holding the Bearer token in `{key}`"))
                        .unwrap_or_default();
                    format!(
                        "{name} reads no environment variable in this file that gglint knows of, so keep the server in your own {name} config, out of the repository{bearer}; rotate it, as it stays in git history once committed"
                    )
                }
                (None, _) => "read it from an environment variable instead, and rotate it, as it stays in git history once committed"
                    .to_string(),
            };
            if let Some(replacement) = reference {
                check.fixes.push(PendingFix {
                    path: path.clone(),
                    relative_path: relative_path.clone(),
                    line: hit.line,
                    start: hit.start,
                    end: hit.end,
                    replacement,
                });
            }
            check.diagnostics.push(Diagnostic {
                rule: hit.rule,
                // A file git ignores isn't committed, so the secret stays on this machine.
                severity: if ignored { Severity::Warning } else { Severity::Error },
                path: path.clone(),
                relative_path: relative_path.clone(),
                location: Location {
                    line: hit.line,
                    column: hit.column,
                },
                message,
                fix: Some(fix),
                related: Vec::new(),
            });
        }
    }
    Ok(check)
}

/// Adds each personal agent file in `check.ignore` to the `.gitignore` at `root`, unless it's
/// there already, and returns the ones added. It doesn't take a file out of git: that's
/// `git rm --cached`, which the finding names.
pub fn ignore_local_files(root: &Path, check: &ScanResult) -> Result<Vec<PathBuf>, String> {
    if check.ignore.is_empty() {
        return Ok(Vec::new());
    }
    let path = root.join(".gitignore");
    let mut text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("can't read {}: {error}", path.display())),
    };
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let present: BTreeSet<String> = text.lines().map(|line| line.trim().to_string()).collect();
    let mut added = Vec::new();
    for relative in &check.ignore {
        let line = slashed(relative);
        if present.contains(&line) || present.contains(&format!("/{line}")) || added.contains(relative) {
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(newline);
        }
        text.push_str(&line);
        text.push_str(newline);
        added.push(relative.clone());
    }
    if !added.is_empty() {
        std::fs::write(&path, text).map_err(|error| format!("can't write {}: {error}", path.display()))?;
    }
    Ok(added)
}

/// Replaces each secret `check` can with a reference to an environment variable, and returns
/// the files changed with how many secrets each had.
pub fn apply_fixes(check: &ScanResult) -> Result<Vec<(PathBuf, usize)>, String> {
    let mut changed = Vec::new();
    let paths: BTreeSet<&PathBuf> = check.fixes.iter().map(|fix| &fix.path).collect();
    for path in paths {
        let text = std::fs::read_to_string(path).map_err(|error| format!("can't read {}: {error}", path.display()))?;
        let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
        let mut fixes: Vec<&PendingFix> = check.fixes.iter().filter(|fix| &fix.path == path).collect();
        // Right to left, so a replacement doesn't move the ones still to do in its line.
        fixes.sort_by_key(|fix| (fix.line, std::cmp::Reverse(fix.start)));
        let mut count = 0;
        for fix in fixes {
            let Some(line) = lines.get_mut(fix.line - 1) else {
                continue;
            };
            if line.get(fix.start..fix.end).is_none() {
                continue;
            }
            line.replace_range(fix.start..fix.end, &fix.replacement);
            count += 1;
        }
        if count > 0 {
            std::fs::write(path, lines.concat()).map_err(|error| format!("can't write {}: {error}", path.display()))?;
            changed.push((path.clone(), count));
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text that has the mix of a real credential and is nothing else.
    fn fake(length: usize) -> String {
        let alphabet = b"aB3dE6gH9jK2mN5pQ8sT1vW4yZ7";
        (0..length).map(|i| alphabet[i % alphabet.len()] as char).collect()
    }

    #[test]
    fn finds_a_github_token_and_keeps_its_value_out_of_the_hit() {
        let token = format!("ghp_{}", fake(36));
        let text = format!("{{\n  \"env\": {{ \"GITHUB_PERSONAL_ACCESS_TOKEN\": \"{token}\" }}\n}}\n");
        let hits = scan_text(&text, true);
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!((hit.line, hit.rule), (2, "inline-secret"));
        assert_eq!(hit.kind, "GitHub token");
        assert_eq!(hit.key.as_deref(), Some("GITHUB_PERSONAL_ACCESS_TOKEN"));
        assert_eq!(hit.env, "GITHUB_PERSONAL_ACCESS_TOKEN");
        assert!(hit.replaceable);
        assert!(!format!("{hit:?}").contains(&token));
    }

    #[test]
    fn finds_a_literal_authorization_header_but_not_a_reference() {
        let literal = format!("  \"Authorization\": \"Bearer {}\"\n", fake(30));
        let hits = scan_text(&literal, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rule, "inline-credential");
        assert_eq!(hits[0].env, "AUTH_TOKEN");
        // The replacement starts after "Bearer ", so the scheme is kept.
        assert_eq!(&literal[hits[0].start..hits[0].start + 3], fake(30)[..3].to_string());

        // Every agent's way of reading it from elsewhere, after a scheme too.
        for reference in [
            "Bearer ${GITHUB_TOKEN}",
            "Bearer ${env:GITHUB_TOKEN}",
            "Bearer {env:GITHUB_TOKEN}",
            "Bearer ${{ secrets.GITHUB_TOKEN }}",
            "Bearer $GITHUB_PERSONAL_ACCESS_TOKEN",
            "Basic $BASIC_AUTH_CREDENTIALS",
            "Token $(op-read-github-token)",
            "$(op-read-github-token)",
        ] {
            let text = format!("\"Authorization\": \"{reference}\"");
            assert!(scan_text(&text, true).is_empty(), "{reference}");
        }

        // A `$` inside the credential is part of it.
        let literal = format!("\"Authorization\": \"Bearer {}$X{}\"", fake(12), fake(12));
        assert_eq!(scan_text(&literal, true).len(), 1);
    }

    #[test]
    fn leaves_names_of_variables_and_placeholders_alone() {
        for text in [
            "bearer_token_env_var = \"GITHUB_TOKEN\"",
            "\"max_tokens\": 4096",
            "\"tokenFile\": \"secrets/token.txt\"",
            "\"api_key\": \"your-api-key-here\"",
            "\"password\": \"<password>\"",
            "\"token\": \"short\"",
            "\"token\": \"lowercaseonlyword\"",
            "\"GITHUB_TOKEN\": \"$GITHUB_TOKEN\"",
            "the token is ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "AKIAIOSFODNN7EXAMPLE",
            // From real repositories: a variable's name as a placeholder, and documentation.
            "\"OPENAI_API_KEY\": \"OPENAI_API_KEY_HERE\"",
            "Never commit keys (`sk-...`, PEM `-----BEGIN ... PRIVATE KEY-----`, etc.)",
        ] {
            assert!(scan_text(text, true).is_empty(), "{text}");
        }
    }

    #[test]
    fn leaves_examples_in_agent_skills_alone() {
        // From skills in real repositories: placeholders and a setting named for credentials.
        for text in [
            "Authorization: Bearer cal_live_abc123xyz...",
            "   export CAL_API_KEY=\"cal_live_abc123...\"",
            "  -H \"Authorization: Bearer token123\" \\",
            " * @example `N8N_SKIP_CREDENTIAL_OVERWRITE=zohoOAuth2Api,salesforceOAuth2Api`",
        ] {
            assert!(scan_text(text, false).is_empty(), "{text}");
        }
        // A password written out is still one, whatever it looks like. Each is put together
        // here, so that a secret scanner reading this file doesn't report it as a real one.
        for text in [
            format!("N8N_EVAL_PASSWORD={}", ["Playwright", "Test123"].concat()),
            format!("PGPASSWORD={} psql", ["Zx9abc", "123Qw7Lm"].concat()),
            format!("DB_PASSWORD={}", ["Secret", "123"].concat()),
            format!("mysql -p{}", ["Password", "2024"].concat()),
            format!("export SKIP_AUTH_TOKEN={}", ["Zx9Qw7", "LmKp2Vb"].concat()),
            format!(
                "  -H \"Authorization: Bearer {}\" \\",
                ["Zx9Qw7LmKp", "2VbRt5Yc3Nd"].concat()
            ),
        ] {
            assert_eq!(scan_text(&text, false).len(), 1, "{text}");
        }
        for text in [
            format!("\"API_TOKEN\": \"{}\"", ["Abc123", "Xyz789Qwe"].concat()),
            format!(
                "\"DATABASE_URL\": \"postgres://admin:{}@db.prod.internal\"",
                ["Kq7abc", "123vXp"].concat()
            ),
        ] {
            assert_eq!(scan_text(&text, true).len(), 1, "{text}");
        }
    }

    #[test]
    fn finds_other_well_known_formats() {
        let cases = [
            (format!("sk-ant-{}", fake(40)), "Anthropic API key"),
            (format!("sk-{}", fake(40)), "API key"),
            (format!("AKIA{}", "ABCDEFGH23456789"), "AWS access key ID"),
            (format!("xoxb-{}", fake(24)), "Slack token"),
            (format!("AIza{}", fake(35)), "Google API key"),
            (format!("glpat-{}", fake(20)), "GitLab token"),
            ("-----BEGIN RSA PRIVATE KEY-----".to_string(), "private key"),
            ("'-----BEGIN EC PRIVATE KEY-----',".to_string(), "private key"),
            ("\"-----BEGIN PRIVATE KEY-----\\nMIIEvQ\"".to_string(), "private key"),
        ];
        for (text, kind) in cases {
            let hits = scan_text(&format!("key: {text}"), false);
            assert_eq!(hits.len(), 1, "{kind}");
            assert_eq!(hits[0].kind, kind);
        }
    }

    #[test]
    fn a_token_inside_a_word_isnt_one() {
        let text = format!("task-{}", fake(30));
        assert!(scan_text(&text, false).is_empty());
    }

    #[test]
    fn instruction_files_get_only_the_well_known_formats() {
        let text = "Set the token with \"token\": \"Abc12345Def\"\n";
        assert!(scan_text(text, false).is_empty());
    }

    #[test]
    fn finds_a_password_in_a_url_wherever_it_is() {
        for (line, config) in [
            (
                "\"args\": [\"-y\", \"@modelcontextprotocol/server-postgres\", \"postgresql://admin:Pr0dDbPass2024@db.internal/app\"]",
                true,
            ),
            ("\"DATABASE_URL\": \"mysql://root:Pr0dDbPass2024@db/app\"", true),
        ] {
            let hits = scan_text(line, config);
            assert_eq!(hits.len(), 1, "{line}");
            assert_eq!(&line[hits[0].start..hits[0].end], "Pr0dDbPass2024", "{line}");
            assert_eq!(hits[0].rule, "inline-credential");
        }
        // In prose too. Put together here, so that a secret scanner reading this file doesn't
        // report it as a real one.
        let password = ["Kq7abc", "123vXp"].concat();
        let line = format!("Connect with mongodb+srv://app:{password}@cluster0.k2x9q.mongodb.net/db");
        let hits = scan_text(&line, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(line[hits[0].start..hits[0].end], password);
    }

    #[test]
    fn a_password_in_a_variables_url_is_replaced_by_a_password_variable() {
        let hits = scan_text("\"DATABASE_URL\": \"mysql://root:Pr0dDbPass2024@db/app\"", true);
        assert_eq!(hits[0].env, "DATABASE_PASSWORD");
        assert!(hits[0].replaceable);

        let hits = scan_text("\"args\": [\"postgresql://admin:Pr0dDbPass2024@db/app\"]", true);
        assert!(!hits[0].replaceable);
    }

    #[test]
    fn leaves_urls_without_a_real_password_alone() {
        for url in [
            "postgresql://admin:${DB_PASSWORD}@db/app",
            "postgresql://admin:$DB_PASSWORD@db/app",
            "postgresql://admin:{env:DB_PASSWORD}@db/app",
            "postgresql://postgres:Dev12345@localhost:5432/dev",
            "postgresql://postgres:Dev12345@127.0.0.1/dev",
            "postgresql://postgres:Dev12345@[::1]:5432/dev",
            "postgresql://postgres:Dev12345@",
            "postgresql://user:password@db.example.com/app",
            "postgresql://username:<password>@host/db",
            "postgresql://user:your-password@host/db",
            "postgresql://app2024:app2024@db/app",
            "redis://cache.internal:6379",
            "https://github.com/org/repo",
            "ssh://git@github.com/org/repo.git",
            "git@github.com:org/repo.git",
        ] {
            assert!(scan_text(url, false).is_empty(), "{url}");
            assert!(
                scan_text(&format!("\"DATABASE_URL\": \"{url}\""), true).is_empty(),
                "{url}"
            );
        }
        // A host kept for examples, where no one runs a server.
        let password = ["sup3r", "-s3cret"].concat();
        for host in ["db.example.com:25060", "api.staging.example.org", "db.app.test"] {
            let url = format!("postgres://myuser:{password}@{host}/app");
            assert!(scan_text(&url, false).is_empty(), "{url}");
        }
    }

    #[test]
    fn finds_secrets_inside_commands() {
        for (line, secret) in [
            (
                r#""Bash(curl -H \"Authorization: Bearer 9f8e7d6c5b4a39281706f5e4d3c2b1a0\" https://api.example.org/v1)","#,
                "9f8e7d6c5b4a39281706f5e4d3c2b1a0",
            ),
            (
                r#""Bash(curl -H 'X-Api-Key: Zx81Kq0Lm2Np' https://api.example.org)","#,
                "Zx81Kq0Lm2Np",
            ),
            (
                r#""Bash(PGPASSWORD=Pr0dDbPass2024 psql -h db.internal -U admin)","#,
                "Pr0dDbPass2024",
            ),
            (r#""Bash(export OPENAI_TOKEN='Zx81Kq0Lm2Np' && run)","#, "Zx81Kq0Lm2Np"),
            (
                r#""Bash(sshpass -p 'Sup3rS3cret!' ssh deploy@10.0.0.5)","#,
                "Sup3rS3cret!",
            ),
            (r#""Bash(mysql -u root -pPr0dDbPass2024 app)","#, "Pr0dDbPass2024"),
            ("deploy --api-token Zx81Kq0Lm2Np --env prod", "Zx81Kq0Lm2Np"),
            ("deploy --password=Pr0dDbPass2024", "Pr0dDbPass2024"),
            (r#""args": ["--api-key", "Zx81Kq0Lm2Np"]"#, "Zx81Kq0Lm2Np"),
        ] {
            for config in [true, false] {
                let hits = scan_text(line, config);
                assert_eq!(hits.len(), 1, "{line} (config: {config})");
                assert_eq!(&line[hits[0].start..hits[0].end], secret, "{line}");
                assert!(hits[0].command && !hits[0].replaceable, "{line}");
            }
        }
    }

    #[test]
    fn leaves_commands_without_a_real_secret_alone() {
        for line in [
            r#""Bash(curl -H \"Authorization: Bearer $API_TOKEN\" https://api.example.org)""#,
            r#""Bash(curl -H \"Authorization: Bearer ${API_TOKEN}\" https://x)""#,
            "Authorization: Bearer <token>",
            r#""Bash(PGPASSWORD=$PGPASSWORD psql)""#,
            "export GITHUB_TOKEN=\"$(gh auth token)\"",
            "password=os.environ[\"DB_PASSWORD\"]",
            "API_KEY=process.env.OPENAI_KEY node app.js",
            "deploy --token MY_DEPLOY_TOKEN",
            "deploy --password-file secrets/db.txt",
            "deploy --token-env DEPLOY_TOKEN",
            "Password: required",
            "sshpass -p \"$SSH_PASS\" ssh host",
            "mysql -p -u root",
            "run --max-tokens 4096",
            // From real repositories: a file's path, code, and words.
            "export GOOGLE_APPLICATION_CREDENTIALS=./service-account-key.json",
            "export GOOGLE_APPLICATION_CREDENTIALS=\"/path/to/key.json\"",
            "### 7. Authorization: Ownership, Admin, and Moderation",
            "accessToken: publicAccessToken,",
            "the type is `Partial<{email: string, password: string}>`",
            "\"Bash(PGPASSWORD=app-reader psql -h localhost -U app-reader)\"",
        ] {
            assert!(scan_text(line, false).is_empty(), "{line}");
            assert!(scan_text(line, true).is_empty(), "{line}");
        }
        // In Markdown, from a real repository. In a config file it's a value under `token`.
        assert!(scan_text("token: \"use-public-token\",", false).is_empty());
    }

    #[test]
    fn leaves_code_and_settings_about_credentials_alone() {
        // From agent skills in real repositories: code that names a credential or reads one,
        // a template, a date, a design token and a type, under a credential's name.
        for line in [
            "    parser.add_argument(\"--password\", required=True, help=\"Domain user password\")",
            "    parser.add_argument(\"--api-key\", default=URLSCAN_API_KEY)",
            "    print(\"[!] Set VAULT_TOKEN env var or use --token\", file=sys.stderr)",
            "      webhookSecret: process.env.RESEND_WEBHOOK_SECRET!,",
            "      clientSecret: intent.client_secret!,",
            "    hasApiToken: !!creds.apiToken,",
            "def sign_data(data: bytes, private_key: Ed25519PrivateKey) -> bytes:",
            "    api_key=\"base64-api-key\",",
            "- azure-mgmt-authorization: https://pypi.org/project/azure-mgmt-authorization/",
            "  token_reviewer_jwt=@/var/run/secrets/kubernetes.io/serviceaccount/token \\",
            "  connection_url=\"postgresql://{{username}}:{{password}}@db.corp.local:5432/app\" \\",
            "    connection_url=f\"postgresql://{{{{username}}}}:{{{{password}}}}@\"",
            "    domain=\"corp.local\", password_last_set=\"2022-06-15T10:00:00\",",
            "gpg --armor --export-secret-keys ci-signing@company.com > signing-key.priv",
            "    vault.hashicorp.com/agent-inject-secret-db-creds: \"database/creds/readonly\"",
            "| Private Key | `-----BEGIN PRIVATE KEY-----` | PEM format |",
        ] {
            assert!(scan_text(line, false).is_empty(), "{line}");
        }
        for line in [
            "        \"authorization_ref\": \"AUTH-ANALYSIS-OFFLINE-01\",",
            "    \"token\": \"--ly-h1-xl\",",
            "    \"token_expires_at\": \"2026-01-20T14:00:00Z\",",
        ] {
            assert!(scan_text(line, true).is_empty(), "{line}");
        }
        // A token that starts with its name's word is still one.
        let line = format!("\"secret\": \"secret_{}\"", fake(43));
        assert_eq!(scan_text(&line, true).len(), 1);
    }

    #[test]
    fn a_line_marked_as_allowed_is_left_alone() {
        let line = format!("    password: \"{}\",", ["Zx9abc", "123Qw7Lm"].concat());
        assert_eq!(scan_text(&line, false).len(), 1);
        for marker in ["// pragma: allowlist secret", "# gitleaks:allow", "# trufflehog:ignore"] {
            assert!(scan_text(&format!("{line} {marker}"), false).is_empty(), "{marker}");
        }
    }

    #[test]
    fn a_secret_word_at_the_end_of_a_glued_name_counts() {
        assert!(names_a_credential("PGPASSWORD"));
        assert!(names_a_credential("ACCESSTOKEN"));
        assert!(!names_a_credential("TOKENIZER"));
        assert!(!names_a_credential("max_tokens"));

        let hits = scan_text("\"env\": { \"PGPASSWORD\": \"Pr0dDbPass2024\" }", true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].key.as_deref(), Some("PGPASSWORD"));
    }

    #[test]
    fn a_known_token_doesnt_hide_another_secret_in_its_line() {
        let line = format!(
            "\"env\": {{\"GITHUB_TOKEN\": \"ghp_{}\", \"DB_PASSWORD\": \"Pr0dDbPass2024\"}}",
            fake(36)
        );
        let keys: Vec<_> = scan_text(&line, true).into_iter().map(|hit| hit.key).collect();
        assert_eq!(
            keys,
            [Some("GITHUB_TOKEN".to_string()), Some("DB_PASSWORD".to_string())]
        );
    }

    #[test]
    fn the_working_directory_isnt_a_password() {
        for key in ["PWD", "OLDPWD"] {
            let text = format!("\"{key}\": \"/home/user/project\"");
            assert!(scan_text(&text, true).is_empty(), "{key}");
        }
        assert_eq!(scan_text("\"DB_PWD\": \"Pr0dDbPass2024\"", true).len(), 1);
    }

    #[test]
    fn a_name_that_starts_with_sk_isnt_an_api_key() {
        assert!(scan_text("Use the sk-image-generation-pipeline-v2 skill.", false).is_empty());
        for key in [
            format!("sk-proj-{}", fake(40)),
            // DeepSeek's: lowercase hex.
            "sk-1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d".to_string(),
        ] {
            assert_eq!(scan_text(&format!("key: {key}"), false).len(), 1, "{key}");
        }
    }

    #[test]
    fn replaces_every_secret_in_a_line_from_the_right() {
        let a = format!("ghp_{}", fake(36));
        let b = format!("ghp_{}", fake(40));
        let dir = std::env::temp_dir().join(format!("gglint-secrets-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".cursor")).unwrap();
        let file = dir.join(".cursor/mcp.json");
        std::fs::write(&file, format!("{{\"TOKEN_A\": \"{a}\", \"TOKEN_B\": \"{b}\"}}\n")).unwrap();

        let check = scan_files(&dir, &Scope::Known).unwrap();
        assert_eq!(check.diagnostics.len(), 2);
        let changed = apply_fixes(&check).unwrap();
        assert_eq!(changed.len(), 1);

        let fixed = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            fixed,
            "{\"TOKEN_A\": \"${env:TOKEN_A}\", \"TOKEN_B\": \"${env:TOKEN_B}\"}\n"
        );
        assert!(scan_files(&dir, &Scope::Known).unwrap().diagnostics.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
