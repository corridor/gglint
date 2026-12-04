//! `gglint slim`: how much a coding agent sends with every request before you type anything,
//! what of that is yours to change, and what you haven't used lately.
//!
//! The agent is started once with a one-word prompt and its model base URL pointed at a
//! listener on 127.0.0.1. The listener keeps the request and answers it with an error, so the
//! agent stops and **nothing reaches the model**: measuring costs no usage. `parts` splits the
//! request into what the agent adds and what your setup adds, and `usage` reads the agent's
//! own session logs to see which skills and MCP servers you've used.

pub mod desktop;
pub mod fix;
pub mod parts;
pub mod render;
pub mod usage;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

/// An agent `gglint slim` can measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub fn parse(name: &str) -> Option<Agent> {
        match name {
            "claude" | "claude-code" => Some(Agent::Claude),
            "codex" => Some(Agent::Codex),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }
}

/// How long to keep listening after the first request, for the agent's retries.
const SETTLE_SECONDS: u64 = 2;

/// Where to find `agent`: its command on `PATH`, or else the copy inside its desktop app,
/// which most people have instead. Claude's desktop app keeps Claude Code under
/// `~/Library/Application Support/Claude/claude-code/<version>/`, and ChatGPT's keeps Codex in
/// `ChatGPT.app`. Both share their settings, skills and session history with the command.
pub fn find(agent: Agent) -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(agent.program()))
            .find(|candidate| candidate.is_file())
    });
    on_path.or_else(|| {
        let home = home();
        match agent {
            Agent::Codex => [
                PathBuf::from("/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex"),
                home.join("Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex"),
            ]
            .into_iter()
            .find(|p| p.is_file()),
            Agent::Claude => {
                let root = home.join("Library/Application Support/Claude/claude-code");
                let mut versions: Vec<PathBuf> = std::fs::read_dir(&root)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .collect();
                // Newest first: 2.1.328 before 2.1.295.
                let key = |p: &PathBuf| -> Vec<u64> {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.split('.').filter_map(|x| x.parse().ok()).collect())
                        .unwrap_or_default()
                };
                versions.sort_by_key(|p| std::cmp::Reverse(key(p)));
                versions.into_iter().find_map(|version| {
                    std::fs::read_dir(&version)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|build| build.path().join("claude.app/Contents/MacOS/claude"))
                        .find(|p| p.is_file())
                })
            }
        }
    })
}

/// The prompt sent to measure: as short as a prompt gets.
pub const PROMPT: &str = "ok";

/// Where an agent's requests really go, and the path its base URL ends in.
pub fn upstream(agent: Agent, codex_chatgpt: bool) -> (&'static str, &'static str) {
    match agent {
        Agent::Claude => ("https://api.anthropic.com", ""),
        Agent::Codex if codex_chatgpt => ("https://chatgpt.com", "/backend-api/codex"),
        Agent::Codex => ("https://api.openai.com", "/v1"),
    }
}

/// Whether Codex signs in with a ChatGPT account rather than an API key.
pub fn codex_uses_chatgpt(codex_home: &Path) -> bool {
    std::fs::read(codex_home.join("auth.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|auth| match auth.get("auth_mode").and_then(Value::as_str) {
            Some(mode) => mode == "chatgpt",
            None => auth.get("tokens").is_some_and(|t| !t.is_null()),
        })
}

/// Codex's settings folder: `CODEX_HOME`, or `~/.codex`.
pub fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".codex"))
}

/// Claude Code's user settings, where `--fix` turns skills off. The desktop app's Code tab
/// reads the same file.
pub fn claude_settings() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".claude"))
        .join("settings.json")
}

/// The program and arguments that start `agent` once with its requests sent to `base`, the
/// listener's address followed by the path from `upstream`.
pub fn command(agent: Agent, base: &str) -> (Vec<String>, Vec<(String, String)>) {
    match agent {
        // Claude Code's request never reaches Anthropic, so it needs no sign-in: a placeholder
        // key lets it run whether or not you've signed in, as the desktop app does it its own
        // way.
        // `--no-session-persistence`: a measurement isn't a session of yours, so it isn't kept
        // in your history.
        Agent::Claude => (
            vec!["-p".into(), "--no-session-persistence".into(), PROMPT.into()],
            vec![
                ("ANTHROPIC_BASE_URL".into(), base.to_string()),
                (
                    "ANTHROPIC_API_KEY".into(),
                    "gglint-slim-measures-without-sending".into(),
                ),
            ],
        ),
        Agent::Codex => (
            vec![
                "-c".into(),
                format!(
                    "model_providers.gglint_slim={{name=\"OpenAI\",base_url=\"{base}\",\
                     wire_api=\"responses\",requires_openai_auth=true}}"
                ),
                "-c".into(),
                "model_provider=\"gglint_slim\"".into(),
                "exec".into(),
                "--skip-git-repo-check".into(),
                PROMPT.into(),
            ],
            Vec::new(),
        ),
    }
}

/// The requests the listener kept, shared with its threads.
type Kept = Arc<Mutex<Vec<Captured>>>;

/// A request the listener kept.
struct Captured {
    path: String,
    body: Vec<u8>,
}

/// Starts a listener that keeps every request. The one that would reach the model (a `POST`)
/// is answered with an error, so nothing is sent to it; read-only requests, such as Codex's
/// model list, go on to `upstream`, because the agent decides what to send from their answers.
///
/// Each read-only answer is held for `hold` first. Codex loads the plugins of a ChatGPT
/// account in the background, and answered at once its first request goes out before their
/// skills are in it, unlike a real request, sent after you've typed.
fn listen(upstream: &'static str, hold: Duration) -> Result<(u16, Kept), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("can't listen on 127.0.0.1: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let kept = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::clone(&kept);
    let client: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let store = Arc::clone(&store);
            let client = client.clone();
            std::thread::spawn(move || {
                let mut writer = match stream.try_clone() {
                    Ok(writer) => writer,
                    Err(_) => return,
                };
                let mut reader = BufReader::new(stream);
                while let Some(request) = read_request(&mut reader) {
                    let (status, headers, answer) = if request.method == "GET" {
                        std::thread::sleep(hold);
                        pass_on(&client, upstream, &request)
                    } else {
                        let refused = br#"{"type":"error","error":{"type":"invalid_request_error","message":"gglint slim measured this request and did not send it on"}}"#;
                        (
                            400,
                            vec![("content-type".to_string(), "application/json".to_string())],
                            refused.to_vec(),
                        )
                    };
                    let close = request.close;
                    store.lock().unwrap().push(Captured {
                        path: request.path,
                        body: request.body,
                    });
                    let mut head = format!("HTTP/1.1 {status} \r\nContent-Length: {}\r\n", answer.len());
                    for (name, value) in headers {
                        head += &format!("{name}: {value}\r\n");
                    }
                    head += "\r\n";
                    if writer
                        .write_all(head.as_bytes())
                        .and_then(|_| writer.write_all(&answer))
                        .is_err()
                        || close
                    {
                        break;
                    }
                }
            });
        }
    });
    Ok((port, kept))
}

/// Sends a read-only request on to the real API, with its own headers, and returns the answer.
fn pass_on(client: &ureq::Agent, upstream: &str, request: &Request) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut builder = ureq::http::Request::builder()
        .method("GET")
        .uri(format!("{upstream}{}", request.path));
    for (name, value) in &request.headers {
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "host" | "connection" | "content-length" | "transfer-encoding"
        ) {
            builder = builder.header(name.as_str(), value.as_str());
        }
    }
    let answer = builder
        .body(())
        .map_err(|e| e.to_string())
        .and_then(|r| client.run(r).map_err(|e| e.to_string()));
    match answer {
        Ok(response) => {
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter(|(name, _)| matches!(name.as_str(), "content-type" | "content-encoding" | "etag"))
                .map(|(name, value)| (name.to_string(), String::from_utf8_lossy(value.as_bytes()).to_string()))
                .collect();
            let mut body = Vec::new();
            let _ = response.into_body().into_reader().read_to_end(&mut body);
            (status, headers, body)
        }
        Err(_) => (502, Vec::new(), Vec::new()),
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    close: bool,
}

/// One request, or `None` once the client is done.
fn read_request(reader: &mut impl BufRead) -> Option<Request> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut words = line.split_whitespace();
    let method = words.next()?.to_string();
    let path = words.next()?.to_string();
    let (mut length, mut chunked, mut close) = (0usize, false, false);
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
        let lower = header.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        } else if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        } else if lower.starts_with("connection:") && lower.contains("close") {
            close = true;
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).ok()?;
            let size = usize::from_str_radix(size.trim().split(';').next()?, 16).ok()?;
            if size == 0 {
                let mut end = String::new();
                reader.read_line(&mut end).ok()?;
                break;
            }
            let start = body.len();
            body.resize(start + size, 0);
            reader.read_exact(&mut body[start..]).ok()?;
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf).ok()?;
        }
    } else {
        body.resize(length, 0);
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request {
        method,
        path,
        headers,
        body,
        close,
    })
}

/// Starts `agent` in `dir` once and returns the main request it tried to send, as JSON.
pub fn measure(agent: Agent, dir: &Path) -> Result<Value, String> {
    measure_with(agent, dir, &[])
}

/// `measure`, with settings overridden for this run only (Codex's `-c key=value`, Claude
/// Code's `--settings JSON`), to see
/// what a change would save before making it.
pub fn measure_with(agent: Agent, dir: &Path, overrides: &[String]) -> Result<Value, String> {
    if agent == Agent::Claude {
        return run(agent, dir, overrides, Duration::ZERO);
    }
    // Codex loads the plugins of a ChatGPT account (`*-remote` marketplaces) in the background,
    // so a run can still beat them. A request that leaves out such a marketplace with skills on
    // disk is measured again, waiting longer, and the larger request kept.
    let first = run(agent, dir, overrides, Duration::from_secs(4))?;
    let text = first.to_string();
    let cache = codex_home().join("plugins").join("cache");
    let missing = std::fs::read_dir(&cache).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_string();
        name.ends_with("-remote") && has_skill(&entry.path(), 6) && !text.contains(&format!("/plugins/cache/{name}"))
    });
    if !missing {
        return Ok(first);
    }
    match run(agent, dir, overrides, Duration::from_secs(10)) {
        Ok(second) if second.to_string().len() > text.len() => Ok(second),
        _ => Ok(first),
    }
}

/// Whether a `SKILL.md` is in `dir`, at most `depth` folders down.
fn has_skill(dir: &Path, depth: usize) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            depth > 0 && has_skill(&path, depth - 1)
        } else {
            entry.file_name() == "SKILL.md"
        }
    })
}

/// One run of the agent, with read-only answers held for `hold`.
fn run(agent: Agent, dir: &Path, overrides: &[String], hold: Duration) -> Result<Value, String> {
    let (upstream, path) = upstream(agent, codex_uses_chatgpt(&codex_home()));
    let (port, kept) = listen(upstream, hold)?;
    let base = format!("http://127.0.0.1:{port}{path}");
    let (mut args, env) = command(agent, &base);
    match agent {
        Agent::Codex => {
            for (index, value) in overrides.iter().enumerate() {
                args.insert(index * 2, "-c".to_string());
                args.insert(index * 2 + 1, value.clone());
            }
        }
        // Claude Code takes extra settings as one JSON object, laid over your own.
        Agent::Claude => {
            if let Some(settings) = overrides.last() {
                args.insert(0, "--settings".to_string());
                args.insert(1, settings.clone());
            }
        }
    }
    let program = find(agent).ok_or_else(|| {
        format!(
            "can't find {}: install its desktop app or its `{}` command",
            agent.display_name(),
            agent.program()
        )
    })?;
    let mut child = Command::new(&program)
        .args(&args)
        .envs(env)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't start {}: {e}", program.display()))?;
    let mut stderr = child.stderr.take();
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.read_to_string(&mut text);
        }
        text
    });
    let started = Instant::now();
    let found = |kept: &Kept| main_request(&kept.lock().unwrap());
    let mut first: Option<Instant> = None;
    loop {
        // An agent can retry a refused request, so its retries are kept for a few seconds too,
        // and the largest is measured.
        if first.is_none() && found(&kept).is_some() {
            first = Some(Instant::now());
        }
        if first.is_some_and(|t| t.elapsed() > Duration::from_secs(SETTLE_SECONDS)) {
            let _ = child.kill();
            break;
        }
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if started.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.wait();
    let errors = errors.join().unwrap_or_default();
    found(&kept).ok_or_else(|| {
        let tail: Vec<&str> = errors.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(4)..].join("\n  ");
        format!(
            "{} didn't send a request to measure{}",
            agent.display_name(),
            if tail.is_empty() {
                String::new()
            } else {
                format!(":\n  {tail}")
            }
        )
    })
}

/// The largest request with a conversation in it: Claude Code sends small side requests too.
fn main_request(kept: &[Captured]) -> Option<Value> {
    kept.iter()
        .filter(|c| c.path.contains("/messages") || c.path.contains("/responses"))
        .filter_map(|c| {
            let body = decompress(&c.body);
            serde_json::from_slice::<Value>(&body).ok().map(|v| (body.len(), v))
        })
        .filter(|(_, v)| v.get("messages").is_some() || v.get("input").is_some())
        .max_by_key(|(len, _)| *len)
        .map(|(_, v)| v)
}

/// A zstd-compressed body (Codex compresses its requests to ChatGPT), decompressed.
fn decompress(body: &[u8]) -> Vec<u8> {
    if !body.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return body.to_vec();
    }
    let mut out = Vec::new();
    match ruzstd::decoding::StreamingDecoder::new(body) {
        Ok(mut decoder) => match decoder.read_to_end(&mut out) {
            Ok(_) => out,
            Err(_) => body.to_vec(),
        },
        Err(_) => body.to_vec(),
    }
}

/// The user's home directory.
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// The context window of the model a request is for, in tokens, as the agent uses it: for
/// Codex, its model list's `context_window` less the share it keeps back. Claude Code's
/// models have 200K unless their name says `[1m]`.
pub fn context_window(agent: Agent, request: &Value) -> Option<usize> {
    let model = request.get("model")?.as_str()?;
    match agent {
        Agent::Claude => Some(if model.contains("[1m]") { 1_000_000 } else { 200_000 }),
        Agent::Codex => {
            let cache: Value =
                serde_json::from_slice(&std::fs::read(codex_home().join("models_cache.json")).ok()?).ok()?;
            let entry = cache
                .get("models")?
                .as_array()?
                .iter()
                .find(|m| m.get("slug").and_then(Value::as_str) == Some(model))?;
            let window = entry.get("context_window")?.as_u64()?;
            let percent = entry
                .get("effective_context_window_percent")
                .and_then(Value::as_u64)
                .unwrap_or(100);
            Some((window * percent / 100) as usize)
        }
    }
}

/// The UTC time now, as `2026-11-25T10-36-44`, for file names.
pub fn stamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}-{:02}-{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}
