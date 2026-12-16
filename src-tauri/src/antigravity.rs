//! Google Antigravity (Gemini) session adapter.
//!
//! Antigravity keeps ONE FOLDER PER CONVERSATION under
//! `%USERPROFILE%\.gemini\antigravity\brain\<conversation-uuid>\`, and the transcript
//! is a real JSONL file at
//! `…\<conversation-uuid>\.system_generated\logs\transcript.jsonl`. So unlike Cursor
//! there is no synthetic path: a session's `path` IS its transcript file, and the
//! conversation id is the folder two levels up (see `id_from_path`).
//!
//! Titles and workspace folders live in a SEPARATE global SQLite DB,
//! `…\antigravity\conversation_summaries.db` (table `conversation_summaries`, WAL).
//! It is copied to a temp file (with any `-wal`/`-shm`) and opened read-only, so a
//! live Antigravity install is never locked or written.
//!
//! Token semantics (verified against a live transcript 2026-12-15):
//!   * Every MODEL turn (`type: PLANNER_RESPONSE`) carries REAL usage:
//!     `input_tokens` (the UNCACHED prompt), `cache_read_tokens` (the cached prefix),
//!     `output_tokens`, and `model` (an internal codename like `gemini-4-neon-low`).
//!     Spend is therefore computed from actual usage, not a chars/4 guess.
//!   * ctx (gauge numerator) = the newest model turn's `input_tokens +
//!     cache_read_tokens`, i.e. the full prompt of the last request == the context
//!     fill. Antigravity persists no separate "context used" figure.
//!   * `GENERIC` lines are tool chatter (no tokens); `USER_INPUT` lines are the user's
//!     turns (wrapped in `<USER_REQUEST>…</USER_REQUEST>` plus metadata blocks).
//!
//! Focus: Antigravity writes no selection marker to disk, but sets its top-level window
//! title to the active conversation's title (truncated with `...` when long). On Windows,
//! `focused_session_id()` reads the `antigravity.exe` window title and matches it against
//! `conversation_summaries.db`, falling back to the most-recently-written transcript when
//! no window title matches (e.g. home screen or non-Windows).

use crate::config::{antigravity_dir, Config};
use crate::scan::{
    downsample, iso_to_millis, last_component, model_info, parse_model_version, Sample, Session,
};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

// --- transcript parsing ---

/// One transcript line reduced to what the gauge and the chat views need.
struct Turn {
    /// True for user turns (`type: USER_INPUT`), false for model turns.
    is_user: bool,
    /// Visible text: the user's request, or the assistant's prose (may be empty when
    /// the turn is only tool calls).
    text: String,
    ts: Option<i64>,
    /// Model id, model turns only.
    model: Option<String>,
    in_tok: u64,
    cache_read_tok: u64,
    out_tok: u64,
}

/// Pull the `<USER_REQUEST>` block out of a user turn, dropping the
/// `<ADDITIONAL_METADATA>` / `<USER_SETTINGS_CHANGE>` / tool-reminder wrappers that
/// Antigravity appends. Falls back to the whole string when no such block exists.
fn clean_user_text(raw: &str) -> String {
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let rest = &raw[start + "<USER_REQUEST>".len()..];
        if let Some(end) = rest.find("</USER_REQUEST>") {
            return rest[..end].trim().to_string();
        }
    }
    raw.trim().to_string()
}

fn u64_field(v: &serde_json::Value, key: &str) -> u64 {
    v.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0)
}

/// Parse one JSONL line into a `Turn`, or None if it isn't a user/model turn we care
/// about. Cheap substring pre-filter happens in the caller before this parses.
fn parse_line(line: &str) -> Option<Turn> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let ttype = v.get("type").and_then(serde_json::Value::as_str).unwrap_or("");
    let is_user = ttype == "USER_INPUT";
    let is_model = ttype == "PLANNER_RESPONSE";
    if !is_user && !is_model {
        return None;
    }
    let raw = v.get("content").and_then(serde_json::Value::as_str).unwrap_or("");
    let text = if is_user { clean_user_text(raw) } else { raw.trim().to_string() };
    Some(Turn {
        is_user,
        text,
        ts: v.get("created_at").and_then(serde_json::Value::as_str).and_then(iso_to_millis),
        model: if is_model {
            v.get("model").and_then(serde_json::Value::as_str).map(str::to_string)
        } else {
            None
        },
        in_tok: u64_field(&v, "input_tokens"),
        cache_read_tok: u64_field(&v, "cache_read_tokens"),
        out_tok: u64_field(&v, "output_tokens"),
    })
}

/// Read a conversation's transcript into ordered turns. Empty when the file is absent
/// or unreadable (an interrupted conversation may have no transcript yet).
fn turns_of(path: &Path) -> Vec<Turn> {
    let Ok(raw) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut out = Vec::new();
    for line in raw.lines() {
        // Pre-filter before parsing: tool chatter (`GENERIC`) is the bulk of a
        // transcript and carries neither text we show nor any token counts.
        if !(line.contains("USER_INPUT") || line.contains("PLANNER_RESPONSE")) {
            continue;
        }
        if let Some(t) = parse_line(line) {
            out.push(t);
        }
    }
    out
}

// --- paths ---

/// The transcript file for a conversation id:
/// `brain\<id>\.system_generated\logs\transcript.jsonl`.
pub fn transcript_path(id: &str) -> PathBuf {
    antigravity_dir()
        .join("brain")
        .join(id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl")
}

/// The conversation id encoded in a transcript path: the folder that holds
/// `.system_generated`. Falls back to the file stem if the layout is unexpected.
pub(crate) fn id_from_path(path: &Path) -> String {
    match path.parent().and_then(Path::parent).and_then(Path::parent) {
        Some(dir) if !dir.as_os_str().is_empty() => {
            dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
        }
        _ => path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
    }
}

/// Read the complete lines in `buf`, which starts at byte `base` of a transcript, as
/// cache events: each `PLANNER_RESPONSE` with usage is one billed turn (priced from its
/// own tokens and model), each `USER_INPUT` opens an exchange. `carried` is the model
/// from earlier reads of the same transcript.
pub(crate) fn cache_parse(buf: &[u8], base: u64, carried: Option<&str>, id: &str) -> crate::cache::Parsed {
    use crate::cache::{Ev, Parsed};
    let mut out = Parsed::default();
    let mut model = carried.map(str::to_string);
    let mut pos = base;
    for raw in buf.split(|b| *b == b'\n') {
        let start = pos;
        pos += raw.len() as u64 + 1;
        if raw.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(raw);
        // Same pre-filter as `turns_of`: tool chatter carries neither text nor tokens.
        if !(line.contains("PLANNER_RESPONSE") || line.contains("USER_INPUT")) {
            continue;
        }
        let Some(t) = parse_line(&line) else { continue };
        if t.is_user {
            out.evs.push(Ev::Prompt { off: Some(start), ts: t.ts.unwrap_or(0) });
            continue;
        }
        if let Some(m) = &t.model {
            model = Some(m.clone());
        }
        if t.in_tok == 0 && t.cache_read_tok == 0 && t.out_tok == 0 {
            continue;
        }
        let mi = model_info(t.model.as_deref().unwrap_or(""));
        let cost = (t.in_tok as f64) * mi.price_in / 1e6
            + (t.cache_read_tok as f64) * mi.price_cache_read / 1e6
            + (t.out_tok as f64) * mi.price_out / 1e6;
        out.ctx = Some(t.in_tok + t.cache_read_tok);
        out.ctx_reset = false;
        out.evs.push(Ev::Turn {
            id: None,
            ts: t.ts.unwrap_or(0),
            cost,
            model: model.clone(),
            start: Some(start),
            end: Some(pos),
            spawns: None,
            bubble: None,
        });
    }
    out.model = model;
    let meta = meta_for(id);
    out.title = meta.title;
    out.cwd = meta.folder;
    out
}

fn file_mtime_ms(p: &Path) -> Option<u64> {
    let m = std::fs::metadata(p).ok()?;
    Some(
        m.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    )
}

/// Every Antigravity conversation with a transcript, as `(transcript_path, mtime_secs)`
/// for the poll pool. Recency is the transcript's own mtime (bumped on every turn), so
/// a live conversation rises to the top of the pool.
pub fn candidates() -> Vec<(PathBuf, u64)> {
    let brain = antigravity_dir().join("brain");
    let Ok(rd) = std::fs::read_dir(&brain) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        // `brain` also holds non-conversation folders (e.g. `tempmediaStorage`), so the
        // transcript's existence is what makes a folder a session.
        let path = entry.path().join(".system_generated").join("logs").join("transcript.jsonl");
        let Some(ms) = file_mtime_ms(&path) else { continue };
        out.push((path, ms / 1000));
    }
    out
}

/// Read the window title of the active (or first visible) `antigravity.exe` top-level
/// window on Windows. Prefers the foreground window when it belongs to Antigravity so
/// switching chats updates immediately, and falls back to `EnumWindows` so focus stays
/// accurate even when Greedout or another app is foreground.
#[cfg(windows)]
fn antigravity_window_title() -> Option<String> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn EnumWindows(cb: extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn GetWindowTextW(hwnd: isize, buf: *mut u16, max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    }
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(h: isize, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    unsafe fn title_if_antigravity(hwnd: isize) -> Option<String> {
        if hwnd == 0 || IsWindowVisible(hwnd) == 0 {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h == 0 {
            return None;
        }
        let mut exe_buf = [0u16; 260];
        let mut size = exe_buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, exe_buf.as_mut_ptr(), &mut size);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        let exe_path = std::ffi::OsString::from_wide(&exe_buf[..size as usize]);
        let exe_name = std::path::Path::new(&exe_path)
            .file_name()?
            .to_string_lossy()
            .to_lowercase();
        if exe_name != "antigravity.exe" {
            return None;
        }
        let mut title_buf = [0u16; 512];
        let len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
        if len <= 0 {
            return None;
        }
        let title = std::ffi::OsString::from_wide(&title_buf[..len as usize])
            .to_string_lossy()
            .trim()
            .to_string();
        if title.is_empty() { None } else { Some(title) }
    }

    unsafe {
        if let Some(t) = title_if_antigravity(GetForegroundWindow()) {
            return Some(t);
        }
        let mut found: Option<String> = None;
        extern "system" fn cb(hwnd: isize, lparam: isize) -> i32 {
            let slot = unsafe { &mut *(lparam as *mut Option<String>) };
            if let Some(t) = unsafe { title_if_antigravity(hwnd) } {
                *slot = Some(t);
                return 0; // stop enumerating
            }
            1
        }
        EnumWindows(cb, (&mut found as *mut Option<String>) as isize);
        found
    }
}

#[cfg(not(windows))]
fn antigravity_window_title() -> Option<String> {
    None
}

/// Match an Antigravity window title against `conversation_summaries.db` titles,
/// restricting to conversations that have a transcript and breaking ties by longest
/// matching title then newest transcript mtime.
///
/// Antigravity formats its window title as `<title> - <workspace> - Antigravity` (or
/// `<title> - Antigravity`), truncating the whole string with `...` when long (e.g.
/// `"TidyStax - Destiny-AMP - ..."` or `"Deploy New Greedout Versi..."`).
fn match_title(
    win_title: &str,
    meta: &HashMap<String, Meta>,
    mtimes: &HashMap<String, u64>,
) -> Option<(String, u64)> {
    let trimmed = win_title.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed.strip_suffix(" - Antigravity").unwrap_or(trimmed).trim();
    let (raw, is_truncated) = if let Some(p) = stripped.strip_suffix("...") {
        (p.trim_end(), true)
    } else if let Some(p) = stripped.strip_suffix('…') {
        (p.trim_end(), true)
    } else {
        (stripped, false)
    };
    if raw.is_empty() {
        return None;
    }
    let mut best: Option<(String, usize, u64)> = None;
    for (id, m) in meta {
        let Some(title) = m.title.as_deref() else { continue };
        let Some(&ms) = mtimes.get(id) else { continue };
        let matched = title == raw
            || raw.strip_prefix(title).is_some_and(|rest| rest.starts_with(" - "))
            || (is_truncated && title.starts_with(raw));
        if !matched {
            continue;
        }
        let len = title.len();
        if best
            .as_ref()
            .map_or(true, |(_, best_len, best_ms)| (len, ms) > (*best_len, *best_ms))
        {
            best = Some((id.clone(), len, ms));
        }
    }
    best.map(|(id, _, ms)| (id, ms))
}

/// Antigravity's focused conversation, as `(id, last-turn ms)`.
///
/// Matches the `antigravity.exe` window title against `conversation_summaries.db` so
/// switching chats updates focus immediately; falls back to the most-recently-written
/// transcript when no window title matches.
pub fn focused_session_id() -> Option<(String, u64)> {
    let cands = candidates();
    if let Some(win_title) = antigravity_window_title() {
        let mtimes: HashMap<String, u64> =
            cands.iter().map(|(p, s)| (id_from_path(p), s.saturating_mul(1000))).collect();
        if let Some(hit) = match_title(&win_title, &meta_map(), &mtimes) {
            return Some(hit);
        }
    }
    cands
        .into_iter()
        .max_by_key(|(_, s)| *s)
        .map(|(p, s)| (id_from_path(&p), s.saturating_mul(1000)))
}

// --- read-only access to conversation_summaries.db (titles + workspaces) ---

fn db_path() -> PathBuf {
    antigravity_dir().join("conversation_summaries.db")
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{}", path.to_string_lossy(), suffix))
}

/// (mtime_ms, size) of the DB and its `-wal`, so a WAL-only write (which leaves the
/// main file's mtime alone) still invalidates the snapshot.
type Fingerprint = (u64, u64, u64, u64);

fn file_stat(p: &Path) -> (u64, u64) {
    match std::fs::metadata(p) {
        Ok(m) => {
            let ms = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            (ms, m.len())
        }
        Err(_) => (0, 0),
    }
}

fn db_fingerprint() -> Option<Fingerprint> {
    let src = db_path();
    std::fs::metadata(&src).ok()?; // absent => Antigravity not installed
    let (m1, s1) = file_stat(&src);
    let (m2, s2) = file_stat(&sidecar(&src, "-wal"));
    Some((m1, s1, m2, s2))
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Snapshot {
    path: PathBuf,
    fp: Fingerprint,
}

/// A stable snapshot of the summaries DB, rebuilt only when its fingerprint changes and
/// shared across a whole poll (candidates + one read per conversation + focus). The
/// copy folds the WAL in and drops WAL mode so later reads can open it READ-ONLY.
static SNAP: Mutex<Option<Snapshot>> = Mutex::new(None);

fn snapshot_path() -> Option<PathBuf> {
    let fp = db_fingerprint()?;
    let mut guard = SNAP.lock().ok()?;
    if let Some(s) = guard.as_ref() {
        if s.fp == fp && s.path.exists() {
            return Some(s.path.clone());
        }
    }
    let src = db_path();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dst = std::env::temp_dir().join(format!("greedout-antigravity-{}-{n}.db", std::process::id()));
    // Sidecars first: the freshest rows live in the live WAL, and copying it before the
    // main file minimizes a torn snapshot.
    let mut extras = Vec::new();
    for suffix in ["-wal", "-shm"] {
        let s = sidecar(&src, suffix);
        if s.exists() {
            let d = sidecar(&dst, suffix);
            if std::fs::copy(&s, &d).is_ok() {
                extras.push(d);
            }
        }
    }
    std::fs::copy(&src, &dst).ok()?;
    let built = match Connection::open_with_flags(&dst, OpenFlags::SQLITE_OPEN_READ_WRITE) {
        Ok(conn) => {
            let _ = conn.busy_timeout(Duration::from_millis(1000));
            let _ = conn.pragma_update(None, "wal_checkpoint", "TRUNCATE");
            let _ = conn.pragma_update(None, "journal_mode", "DELETE");
            true
        }
        Err(_) => false,
    };
    for e in extras {
        let _ = std::fs::remove_file(e);
    }
    if !built {
        let _ = std::fs::remove_file(&dst);
        return None;
    }
    if let Some(old) = guard.take() {
        let _ = std::fs::remove_file(&old.path);
    }
    *guard = Some(Snapshot { path: dst.clone(), fp });
    Some(dst)
}

fn with_db<T>(f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
    let path = snapshot_path()?;
    match Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => {
            let _ = conn.busy_timeout(Duration::from_millis(1000));
            f(&conn).ok()
        }
        Err(_) => None,
    }
}

// --- conversation -> title / workspace folder ---

/// Percent-decode a byte string (`%3A` -> `:`); `workspace_uris` stores file URIs whose
/// drive colon and spaces are percent-encoded.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file:///c%3A/claude-local/App` -> `C:\claude-local\App`. None if not a local file URI.
fn file_uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let decoded = percent_decode(rest);
    if decoded.is_empty() {
        return None;
    }
    let mut path = decoded.replace('/', "\\");
    if path.as_bytes().get(1) == Some(&b':') {
        if let Some(first) = path.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
    }
    Some(path)
}

/// What the summaries DB says about one conversation.
#[derive(Default, Clone)]
struct Meta {
    title: Option<String>,
    folder: Option<String>,
}

/// conversation_id -> (title, workspace folder), cached per DB fingerprint. Rows with
/// no workspace (or a non-file URI) keep the friendly "Antigravity" bucket.
static META: Mutex<Option<(Fingerprint, HashMap<String, Meta>)>> = Mutex::new(None);

fn meta_map() -> HashMap<String, Meta> {
    let fp = db_fingerprint();
    if let (Some(fp), Ok(guard)) = (fp, META.lock()) {
        if let Some((cached_fp, map)) = guard.as_ref() {
            if *cached_fp == fp {
                return map.clone();
            }
        }
    }
    let map = with_db(|conn| {
        let mut stmt = conn
            .prepare("SELECT conversation_id, title, workspace_uris FROM conversation_summaries")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut out: HashMap<String, Meta> = HashMap::new();
        for row in rows.flatten() {
            let (id, title, uris) = row;
            if id.is_empty() {
                continue;
            }
            let folder = uris
                .as_deref()
                .and_then(|u| serde_json::from_str::<Vec<String>>(u).ok())
                .and_then(|v| v.into_iter().next())
                .and_then(|u| file_uri_to_path(&u));
            let title = title.filter(|t| !t.trim().is_empty());
            out.insert(id, Meta { title, folder });
        }
        Ok(out)
    })
    .unwrap_or_default();
    if let (Some(fp), Ok(mut guard)) = (fp, META.lock()) {
        *guard = Some((fp, map.clone()));
    }
    map
}

fn meta_for(id: &str) -> Meta {
    meta_map().get(id).cloned().unwrap_or_default()
}

/// `(project, project_path)`: the conversation's workspace folder basename + full path
/// when known, else the friendly "Antigravity" bucket with an empty path.
fn project_for(id: &str) -> (String, String) {
    match meta_for(id).folder {
        Some(folder) if !folder.is_empty() => {
            (last_component(&folder), folder.clone())
        }
        _ => ("Antigravity".to_string(), String::new()),
    }
}

// --- derived session facts ---

/// Everything the gauge needs from one transcript: the model, the live context fill
/// (newest model turn's full prompt), and the cumulative spend over all model turns.
struct Facts {
    model: Option<String>,
    ctx: Option<u64>,
    cost_usd: f64,
    first_ts: Option<i64>,
    last_ts: Option<i64>,
}

fn facts_of(turns: &[Turn]) -> Facts {
    let mut f = Facts { model: None, ctx: None, cost_usd: 0.0, first_ts: None, last_ts: None };
    for t in turns {
        if let Some(ts) = t.ts {
            f.first_ts.get_or_insert(ts);
            f.last_ts = Some(ts);
        }
        if t.is_user || t.in_tok == 0 && t.cache_read_tok == 0 && t.out_tok == 0 {
            continue;
        }
        if let Some(m) = &t.model {
            f.model = Some(m.clone());
        }
        let mi = model_info(t.model.as_deref().unwrap_or(""));
        // `input_tokens` is the UNCACHED prompt; the cached prefix bills at the
        // cache-read rate. Both together are the request's whole prompt == ctx fill.
        f.ctx = Some(t.in_tok + t.cache_read_tok);
        f.cost_usd += (t.in_tok as f64) * mi.price_in / 1e6
            + (t.cache_read_tok as f64) * mi.price_cache_read / 1e6
            + (t.out_tok as f64) * mi.price_out / 1e6;
    }
    f
}

/// Build one Antigravity conversation row for the poll list. `focused` is the id the
/// caller resolved as frontmost (via the OS foreground gate in scan.rs), or None.
pub fn build_session(path: &Path, mtime: u64, now: u64, cfg: &Config, focused: Option<&str>) -> Session {
    let id = id_from_path(path);
    let turns = turns_of(path);
    let f = facts_of(&turns);
    let meta = meta_for(&id);
    let (project, project_path) = project_for(&id);

    let model = f.model.clone();
    let mi = model.as_deref().map(model_info);
    // One user-set target drives the gauge budget across harnesses; the model still
    // sets the hard window and label.
    let target = cfg.target_tokens;
    let limit = mi.as_ref().map(|i| i.context_max).unwrap_or(target);
    let model_label = mi.map(|i| i.label.to_string()).unwrap_or_default();
    let model_version = model.as_deref().map(parse_model_version).unwrap_or_default();

    let title = meta.title.clone().unwrap_or_else(|| project.clone());
    let pct = f.ctx.map(|c| c as f64 / target.max(1) as f64);
    let live = now.saturating_sub(mtime) as f64 <= (cfg.poll_seconds * 2.0).max(1.0);
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let focused_hit = focused == Some(id.as_str());

    Session {
        id,
        project,
        project_root: project_path.clone(),
        sub_path: String::new(),
        project_path,
        title,
        subtitle: String::new(),
        ctx: f.ctx,
        target,
        limit,
        model: model_label,
        model_version,
        pct,
        live,
        mtime,
        size_bytes,
        cost_usd: f.cost_usd,
        focused: focused_hit,
        compact: None,
    }
}

/// Over-time curve for one conversation: one point per model turn, carrying the
/// cumulative spend and that turn's prompt size. Antigravity logs real per-turn usage,
/// so this is a genuine curve rather than a single snapshot.
pub fn history(id: &str) -> Vec<Sample> {
    let path = transcript_path(id);
    let turns = turns_of(&path);
    let mut out = Vec::new();
    let mut cost = 0.0;
    for t in &turns {
        if t.is_user {
            continue;
        }
        if t.in_tok == 0 && t.cache_read_tok == 0 && t.out_tok == 0 {
            continue;
        }
        let mi = model_info(t.model.as_deref().unwrap_or(""));
        cost += (t.in_tok as f64) * mi.price_in / 1e6
            + (t.cache_read_tok as f64) * mi.price_cache_read / 1e6
            + (t.out_tok as f64) * mi.price_out / 1e6;
        let Some(ts) = t.ts else { continue };
        out.push(Sample { t: ts, ctx: t.in_tok + t.cache_read_tok, cost });
    }
    downsample(out, 200)
}

/// Chat text of one conversation for the browse search, in the same `ChatDoc` shape as
/// the Claude/Codex readers. `raw` is ignored: the caller passes the transcript bytes,
/// but re-parsing them into turns keeps the user/assistant split honest.
pub fn read_chat_doc(path: &Path, _raw: &str) -> crate::browse::ChatDoc {
    let id = id_from_path(path);
    let mut doc = crate::browse::ChatDoc {
        text: String::new(),
        title: None,
        cwd: None,
        first_user: None,
        first_ts: None,
        last_ts: None,
    };
    let meta = meta_for(&id);
    doc.title = meta.title;
    doc.cwd = meta.folder;
    for t in turns_of(path) {
        if t.text.trim().is_empty() {
            continue;
        }
        if t.is_user {
            if doc.first_user.is_none() {
                doc.first_user = Some(t.text.clone());
            }
        }
        doc.text.push_str(&t.text);
        doc.text.push('\n');
        if let Some(ts) = t.ts {
            let iso = millis_to_iso(ts);
            if doc.first_ts.is_none() {
                doc.first_ts = Some(iso.clone());
            }
            doc.last_ts = Some(iso);
        }
    }
    doc
}

/// Epoch milliseconds to an ISO-8601 UTC instant (`YYYY-MM-DDTHH:MM:SS.mmmZ`),
/// the inverse of `scan::iso_to_millis`; ChatDoc timestamps are ISO strings.
pub(crate) fn millis_to_iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    // Civil date from days (inverse of the days-from-civil in iso_to_millis).
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y0 = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y0 + 1 } else { y0 };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        d,
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60,
        millis
    )
}

/// Ordered `(is_user, text, ts_ms)` for a conversation's non-empty turns, feeding the
/// Context Explorer's Messages tree.
pub(crate) fn chat_blocks(id: &str) -> Vec<(bool, String, Option<i64>)> {
    turns_of(&transcript_path(id))
        .into_iter()
        .filter(|t| !t.text.trim().is_empty())
        .map(|t| (t.is_user, t.text, t.ts))
        .collect()
}

/// The conversation's live context fill, window and model for the Context Explorer
/// analysis: `(ctx_tokens, ctx_limit, model, first_turn_ms)`. None if it has no
/// transcript or no model turn yet.
pub(crate) fn baseline_meter(
    id: &str,
) -> Option<(Option<u64>, Option<u64>, Option<String>, Option<i64>)> {
    let turns = turns_of(&transcript_path(id));
    let f = facts_of(&turns);
    if f.ctx.is_none() {
        return None;
    }
    let limit = f.model.as_deref().map(|m| model_info(m).context_max);
    Some((f.ctx, limit, f.model, f.first_ts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_from_path_is_the_conversation_folder() {
        let p = Path::new("C:/u/.gemini/antigravity/brain/abc-123/.system_generated/logs/transcript.jsonl");
        assert_eq!(id_from_path(p), "abc-123");
    }

    #[test]
    fn clean_user_text_drops_the_wrappers() {
        let raw = "<USER_REQUEST>\nfix the bug\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnope\n</ADDITIONAL_METADATA>";
        assert_eq!(clean_user_text(raw), "fix the bug");
        assert_eq!(clean_user_text("bare text"), "bare text");
    }

    #[test]
    fn file_uri_to_path_uppercases_the_drive() {
        assert_eq!(file_uri_to_path("file:///c%3A/claude-local/App"), Some("C:\\claude-local\\App".to_string()));
        assert_eq!(file_uri_to_path("https://x/y"), None);
    }

    #[test]
    fn facts_sum_usage_and_take_the_last_prompt_as_ctx() {
        let turns = vec![
            Turn { is_user: true, text: "hi".into(), ts: Some(1), model: None, in_tok: 0, cache_read_tok: 0, out_tok: 0 },
            Turn { is_user: false, text: String::new(), ts: Some(2), model: Some("gemini-4-neon-low".into()), in_tok: 100, cache_read_tok: 0, out_tok: 10 },
            Turn { is_user: false, text: String::new(), ts: Some(3), model: Some("gemini-4-neon-low".into()), in_tok: 50, cache_read_tok: 500, out_tok: 20 },
        ];
        let f = facts_of(&turns);
        assert_eq!(f.ctx, Some(550));
        assert_eq!(f.model.as_deref(), Some("gemini-4-neon-low"));
        assert_eq!(f.first_ts, Some(1));
        assert_eq!(f.last_ts, Some(3));
        assert!(f.cost_usd > 0.0);
    }

    #[test]
    fn match_title_handles_exact_truncated_and_mtime_tiebreak() {
        let mut meta = HashMap::new();
        meta.insert("a".into(), Meta { title: Some("Game".into()), folder: None });
        meta.insert("b".into(), Meta { title: Some("TidyStax".into()), folder: None });
        meta.insert("c".into(), Meta { title: Some("LOD Game Optimization and Debug Display".into()), folder: None });
        meta.insert("d".into(), Meta { title: Some("LOD Game Optimization and Networking".into()), folder: None });
        let mut mtimes = HashMap::new();
        mtimes.insert("a".into(), 1_000);
        mtimes.insert("b".into(), 2_000);
        mtimes.insert("c".into(), 3_000);
        mtimes.insert("d".into(), 5_000);

        assert_eq!(match_title("Game - mmo-game - Antigravity", &meta, &mtimes), Some(("a".into(), 1_000)));
        assert_eq!(match_title("TidyStax - Destiny-AMP - ...", &meta, &mtimes), Some(("b".into(), 2_000)));
        assert_eq!(match_title("LOD Game Optimization and...", &meta, &mtimes), Some(("c".into(), 3_000)));
        assert_eq!(match_title("LOD Game Optimization and Debug...", &meta, &mtimes), Some(("c".into(), 3_000)));
        assert_eq!(match_title("Antigravity", &meta, &mtimes), None);
    }
}