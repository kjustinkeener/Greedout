//! OpenCode session adapter.
//!
//! OpenCode (CLI and desktop) keeps every conversation in ONE shared SQLite DB,
//! `~/.local/share/opencode/opencode.db` (WAL). A Greedout session is one
//! `session_v2` row, with its turns in `session_message` and assistant text parts in
//! `session_part`. As with Cursor, each session is represented to the file-per-session
//! plumbing by a SYNTHETIC path under the OpenCode data dir --
//! `opencode-<sessionId>.opencode` -- that never exists on disk; every read goes to the
//! DB by the id in that path.
//!
//! The DB is copied to a temp file (sidecars first) and opened READ-ONLY, so a live,
//! WAL-locked OpenCode install is never touched or blocked.
//!
//! Token semantics (verified against a live DB, OpenCode 2.6.4):
//!   * Each completed assistant turn (`session_message.type='assistant'`) carries
//!     real per-turn `tokens {input, output, reasoning, cache:{read, write}}`, the
//!     `model {id, providerID, variant}` that produced it, and the provider's own
//!     `cost`. Empty/errored assistant rows have no `tokens` and are skipped.
//!   * Compaction rows (`type='compaction'`) are real summarization model calls with
//!     their own `tokens`/`cost`/`model`; they are counted as billed turns too.
//!   * `output` excludes `reasoning` (CodeBurn's OpenCode parser adds reasoning to
//!     output at the output rate), so this adapter bills `output + reasoning`.
//!   * ctx (gauge numerator) = the newest billed turn's prompt total:
//!     `input + cache.read + cache.write`. This is a real live context-fill snapshot.
//!   * cost = the row's own `cost` when nonzero, else tokens priced through
//!     `scan::model_info` (free `-free` models price at $0).
//!   * User prompts are `type='user'` rows with `data.text`; assistant prose lives in
//!     `session_part` rows of type `text` (reasoning and tool parts are not chat text).
//!
//! Focus: the desktop app persists window state in its renderer-state SQLite DB
//! (`%APPDATA%\rune-opencode.stable\opencode.sqlite`, table `state`), where
//! `opencode.window.<id>.dat`'s `lastActiveUrl` names the active session and its
//! `updated_at` is the selection time. When that state is absent we fall back to the
//! most-recently-updated session row, mirroring Cursor's no-selection-marker path.

use crate::config::{opencode_db_path, opencode_dir, Config};
use crate::scan::{
    downsample, last_component, model_info, parse_model_version, token_cost, Sample, Session,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

/// The `opencode-<id>.opencode` synthetic path for a session id. Never exists on
/// disk; it only carries the id through the file-per-session plumbing.
fn synthetic_path(id: &str) -> PathBuf {
    opencode_dir().join(format!("opencode-{id}.opencode"))
}

/// Recover a session id from its synthetic path: strip the `opencode-` prefix and
/// the `.opencode` extension.
pub(crate) fn id_from_path(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    stem.strip_prefix("opencode-").map(str::to_string).unwrap_or(stem)
}

// --- read-only DB access over a temp copy ---

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{}", path.to_string_lossy(), suffix))
}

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

fn mtime_ms(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?;
    Some(
        m.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    )
}

/// (mtime_ms, size) of a DB and its `-wal`, so a WAL-only write (which leaves the
/// main file's mtime alone) still invalidates the snapshot.
type Fingerprint = (u64, u64, u64, u64);

fn fingerprint_of(src: &Path) -> Option<Fingerprint> {
    std::fs::metadata(src).ok()?; // absent => not installed
    let (m1, s1) = file_stat(src);
    let (m2, s2) = file_stat(&sidecar(src, "-wal"));
    Some((m1, s1, m2, s2))
}

/// Copy `src` (plus any `-wal`/`-shm` sidecars, sidecars first) to a unique temp
/// file and fold the copied WAL in, dropping WAL mode so later reads can open the
/// copy READ-ONLY. `None` when the source is absent or the copy fails.
fn build_snapshot(src: &Path, tag: &str, ext: &str) -> Option<PathBuf> {
    std::fs::metadata(src).ok()?;
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dst = std::env::temp_dir().join(format!("{tag}-{}-{n}.{ext}", std::process::id()));
    let mut extras = Vec::new();
    for suffix in ["-wal", "-shm"] {
        let s = sidecar(src, suffix);
        if s.exists() {
            let d = sidecar(&dst, suffix);
            if std::fs::copy(&s, &d).is_ok() {
                extras.push(d);
            }
        }
    }
    if std::fs::copy(src, &dst).is_err() {
        for e in extras {
            let _ = std::fs::remove_file(e);
        }
        return None;
    }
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
    Some(dst)
}

struct Snapshot {
    path: PathBuf,
    fp: Fingerprint,
}

fn db_fingerprint() -> Option<Fingerprint> {
    fingerprint_of(&opencode_db_path())
}

/// A stable snapshot of the live DB, rebuilt only when its fingerprint changes.
static SNAP: Mutex<Option<Snapshot>> = Mutex::new(None);

fn snapshot_path() -> Option<PathBuf> {
    let fp = db_fingerprint()?;
    let mut guard = SNAP.lock().ok()?;
    if let Some(s) = guard.as_ref() {
        if s.fp == fp && s.path.exists() {
            return Some(s.path.clone());
        }
    }
    let tmp = build_snapshot(&opencode_db_path(), "greedout-opencode", "db")?;
    if let Some(old) = guard.take() {
        let _ = std::fs::remove_file(&old.path);
    }
    *guard = Some(Snapshot { path: tmp.clone(), fp });
    Some(tmp)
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

/// The DB's mtime in epoch ms: the max of the main file and its `-wal`, since a
/// long-lived WAL writer can park the newest turns in the sidecar. `None` when the
/// DB is absent. The cache uses this as the coarse "OpenCode data changed" gate.
pub fn db_file_mtime_ms() -> Option<i64> {
    let src = opencode_db_path();
    std::fs::metadata(&src).ok()?;
    let main = mtime_ms(&src).unwrap_or(0);
    let wal = mtime_ms(&sidecar(&src, "-wal")).unwrap_or(0);
    Some(main.max(wal))
}

// --- message / part parsing ---

#[derive(Clone, Copy, PartialEq)]
enum MsgKind {
    User,
    Assistant,
    Compaction,
}

#[derive(Clone, Copy, Default)]
struct Tokens {
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Tokens {
    fn is_zero(&self) -> bool {
        self.input == 0
            && self.output == 0
            && self.reasoning == 0
            && self.cache_read == 0
            && self.cache_write == 0
    }

    /// Full prompt of the request: uncached input plus cache read/write.
    fn prompt_total(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

/// Parse `data.tokens` from an assistant or compaction message. `None` when the
/// row carries no tokens object (an empty or errored turn).
fn parse_tokens(v: &Value) -> Option<Tokens> {
    let t = v.get("tokens")?;
    if !t.is_object() {
        return None;
    }
    let n = |obj: &Value, key: &str| obj.get(key).and_then(Value::as_u64).unwrap_or(0);
    let cache = t.get("cache");
    Some(Tokens {
        input: n(t, "input"),
        output: n(t, "output"),
        reasoning: n(t, "reasoning"),
        cache_read: cache.and_then(|c| c.get("read")).and_then(Value::as_u64).unwrap_or(0),
        cache_write: cache.and_then(|c| c.get("write")).and_then(Value::as_u64).unwrap_or(0),
    })
}

/// Parse `session_v2.model`, a JSON object like `{"id":"deepseek-v4.1-flash",...}`,
/// into the bare model id. Accepts a plain or JSON-string id too.
fn parse_model_json(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        let v: Value = serde_json::from_str(trimmed).ok()?;
        return v.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    }
    if trimmed.starts_with('"') {
        return serde_json::from_str::<String>(trimmed).ok().filter(|s| !s.is_empty());
    }
    Some(trimmed.to_string())
}

/// A session row's metadata from `session_v2`.
struct SessionRow {
    title: Option<String>,
    directory: Option<String>,
    model: Option<String>,
    time_created: i64,
}

fn fetch_session(conn: &Connection, id: &str) -> rusqlite::Result<Option<SessionRow>> {
    use rusqlite::OptionalExtension;
    conn.query_row(
        "SELECT title, directory, model, time_created
         FROM session_v2 WHERE id = ?1",
        [id],
        |r| {
            let title: Option<String> = r.get(0)?;
            let directory: Option<String> = r.get(1)?;
            let model_raw: Option<String> = r.get(2)?;
            Ok(SessionRow {
                title: title.filter(|t| !t.trim().is_empty()),
                directory,
                model: model_raw.as_deref().and_then(parse_model_json),
                time_created: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
            })
        },
    )
    .optional()
}

/// One conversation message reduced to what the gauge and chat views need.
struct Turn {
    id: String,
    kind: MsgKind,
    ts_ms: i64,
    model: Option<String>,
    tokens: Tokens,
    logged_cost: f64,
    /// User prompt text, assistant prose (joined text parts), or compaction summary.
    text: String,
}

/// message id -> joined text parts, in message/part order.
fn fetch_text_parts(conn: &Connection, session_id: &str) -> rusqlite::Result<HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT p.message_id, p.data
         FROM session_part p JOIN session_message m ON m.id = p.message_id
         WHERE p.session_id = ?1 AND p.type = 'text'
         ORDER BY m.seq ASC, p.ordinal ASC",
    )?;
    let rows = stmt.query_map([session_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out: HashMap<String, String> = HashMap::new();
    for (mid, data) in rows.flatten() {
        let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
        let Some(text) = v.get("text").and_then(Value::as_str) else { continue };
        if text.trim().is_empty() {
            continue;
        }
        let entry = out.entry(mid).or_default();
        if !entry.is_empty() {
            entry.push_str("\n\n");
        }
        entry.push_str(text);
    }
    Ok(out)
}

/// Ordered user/assistant/compaction messages of one session. Empty/errored
/// assistant rows (no `tokens`) are skipped; user rows and every billed assistant or
/// compaction turn are kept.
fn fetch_turns(conn: &Connection, session_id: &str) -> rusqlite::Result<Vec<Turn>> {
    let parts = fetch_text_parts(conn, session_id)?;
    let mut stmt = conn.prepare(
        "SELECT id, type, time_created, data FROM session_message
         WHERE session_id = ?1 AND type IN ('user','assistant','compaction')
         ORDER BY seq ASC, time_created ASC",
    )?;
    let rows = stmt.query_map([session_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for (msg_id, kind, ts_row, data) in rows.flatten() {
        let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
        let ts_ms = v
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(Value::as_i64)
            .filter(|t| *t > 0)
            .unwrap_or(ts_row);
        match kind.as_str() {
            "user" => {
                let text = v.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                out.push(Turn {
                    id: msg_id,
                    kind: MsgKind::User,
                    ts_ms,
                    model: None,
                    tokens: Tokens::default(),
                    logged_cost: 0.0,
                    text,
                });
            }
            "assistant" | "compaction" => {
                let Some(tokens) = parse_tokens(&v) else { continue };
                let logged_cost = v.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
                if tokens.is_zero() && logged_cost <= 0.0 {
                    continue;
                }
                let model = v
                    .get("model")
                    .and_then(|m| m.get("id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let compaction = kind == "compaction";
                let text = if compaction {
                    v.get("summary").and_then(Value::as_str).unwrap_or("").to_string()
                } else {
                    parts.get(&msg_id).cloned().unwrap_or_default()
                };
                out.push(Turn {
                    id: msg_id,
                    kind: if compaction { MsgKind::Compaction } else { MsgKind::Assistant },
                    ts_ms,
                    model,
                    tokens,
                    logged_cost,
                    text,
                });
            }
            _ => {}
        }
    }
    Ok(out)
}

/// USD cost of one billed turn. The provider's own logged cost wins when nonzero;
/// otherwise price the real token counts through `model_info`. OpenCode reports
/// reasoning separately from output, so both bill at the output rate.
fn turn_cost(model: Option<&str>, t: &Turn) -> f64 {
    if t.logged_cost > 0.0 {
        return t.logged_cost;
    }
    let billable_out = t.tokens.output + t.tokens.reasoning;
    token_cost(
        model.unwrap_or(""),
        t.tokens.input,
        billable_out,
        t.tokens.cache_write,
        t.tokens.cache_read,
    )
}

/// Normalize a session directory path to the platform's native spelling so it
/// matches the cwds the other harnesses report (`C:/x/y` -> `C:\x\y` on Windows).
fn native_dir(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    #[cfg(windows)]
    {
        let mut p = s.replace('/', "\\");
        if p.as_bytes().get(1) == Some(&b':') {
            if let Some(first) = p.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
        }
        Some(p)
    }
    #[cfg(not(windows))]
    {
        Some(s.to_string())
    }
}

/// Everything the gauge needs from one session: latest assistant model, live ctx,
/// cumulative spend, and timestamps. Read from `session_v2` plus its messages.
struct Facts {
    title: Option<String>,
    directory: Option<String>,
    model: Option<String>,
    ctx: Option<u64>,
    cost_usd: f64,
    first_ms: Option<i64>,
}

fn facts_of(row: &SessionRow, turns: &[Turn]) -> Facts {
    let mut model = row.model.clone();
    let mut ctx = None;
    let mut cost_usd = 0.0;
    let mut first_ms = None;
    for t in turns {
        if t.ts_ms > 0 && first_ms.is_none() {
            first_ms = Some(t.ts_ms);
        }
        if t.kind == MsgKind::User {
            continue;
        }
        if let Some(m) = &t.model {
            model = Some(m.clone());
        }
        let used_model = t.model.as_deref().or(row.model.as_deref());
        cost_usd += turn_cost(used_model, t);
        ctx = Some(t.tokens.prompt_total());
    }
    if first_ms.is_none() && row.time_created > 0 {
        first_ms = Some(row.time_created);
    }
    Facts {
        title: row.title.clone(),
        directory: row.directory.as_deref().and_then(native_dir),
        model,
        ctx,
        cost_usd,
        first_ms,
    }
}

fn info(id: &str) -> Option<Facts> {
    with_db(|conn| {
        let Some(row) = fetch_session(conn, id)? else { return Ok(None) };
        let turns = fetch_turns(conn, id)?;
        Ok(Some(facts_of(&row, &turns)))
    })
    .flatten()
}

// --- public adapter surface (mirrors cursor.rs) ---

/// Every root OpenCode session, as `(id, mtime_secs, stamp_ms)` for the cache sync.
/// Child sessions (`parent_id` set) are skipped; recency is `time_updated` ms.
pub(crate) fn candidates_stamped() -> Vec<(String, u64, i64)> {
    let fallback_ms = db_file_mtime_ms().unwrap_or(0);
    with_db(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, time_updated, time_created FROM session_v2
             WHERE parent_id IS NULL ORDER BY time_updated DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for (id, updated, created) in rows.flatten() {
            if id.is_empty() {
                continue;
            }
            let stamp_ms = updated.or(created).filter(|v| *v > 0).unwrap_or(fallback_ms);
            out.push((id, stamp_ms.max(0) as u64 / 1000, stamp_ms.max(0)));
        }
        Ok(out)
    })
    .unwrap_or_default()
}

/// Every root OpenCode session, as a `(synthetic_path, mtime_secs)` pair for the
/// poll pool. Recency is the session's own `time_updated` (bumped every turn).
pub fn candidates() -> Vec<(PathBuf, u64)> {
    candidates_stamped()
        .into_iter()
        .map(|(id, mtime, _stamp)| (synthetic_path(&id), mtime))
        .collect()
}

/// One session as the cache stores it, from a single DB pass.
pub(crate) struct CacheTurn {
    pub id: String,
    pub user: bool,
    pub ts: i64,
    pub cost: f64,
    pub model: Option<String>,
}

pub(crate) struct CacheSession {
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub ctx: Option<u64>,
    pub turns: Vec<CacheTurn>,
}

/// A session's full message list (user prompts + billed assistant/compaction turns)
/// priced the way `build_session` prices them. `None` if the session is absent.
pub(crate) fn cache_session(id: &str) -> Option<CacheSession> {
    with_db(|conn| {
        let Some(row) = fetch_session(conn, id)? else { return Ok(None) };
        let turns = fetch_turns(conn, id)?;
        let facts = facts_of(&row, &turns);
        let cache_turns = turns
            .iter()
            .map(|t| {
                let user = t.kind == MsgKind::User;
                let used_model = t.model.as_deref().or(row.model.as_deref());
                let model = if user {
                    None
                } else {
                    used_model.filter(|m| !m.is_empty()).map(str::to_string)
                };
                CacheTurn {
                    id: t.id.clone(),
                    user,
                    ts: t.ts_ms,
                    cost: if user { 0.0 } else { turn_cost(used_model, t) },
                    model,
                }
            })
            .collect();
        Ok(Some(CacheSession {
            title: facts.title,
            cwd: facts.directory,
            model: facts.model,
            ctx: facts.ctx,
            turns: cache_turns,
        }))
    })
    .flatten()
}

/// Build one OpenCode session row for the poll list. `focused` is the session id the
/// caller resolved as frontmost (via the OS foreground gate in scan.rs), or None.
pub fn build_session(path: &Path, mtime: u64, now: u64, cfg: &Config, focused: Option<&str>) -> Session {
    let id = id_from_path(path);
    let facts = info(&id);
    let (title, directory, model, ctx, cost_usd) = match &facts {
        Some(f) => (
            f.title.clone(),
            f.directory.clone(),
            f.model.clone(),
            f.ctx,
            f.cost_usd,
        ),
        None => (None, None, None, None, 0.0),
    };
    let (project, project_path) = match directory.filter(|d| !d.is_empty()) {
        Some(dir) => (last_component(&dir), dir),
        None => ("OpenCode".to_string(), String::new()),
    };

    let mi = model.as_deref().map(model_info);
    let target = cfg.target_tokens;
    let limit = mi.as_ref().map(|i| i.context_max).unwrap_or(target);
    let model_label = mi.as_ref().map(|i| i.label.to_string()).unwrap_or_default();
    let model_version = model.as_deref().map(parse_model_version).unwrap_or_default();

    let title = title.unwrap_or_else(|| project.clone());
    let pct = ctx.map(|c| c as f64 / target.max(1) as f64);
    let live = now.saturating_sub(mtime) as f64 <= (cfg.poll_seconds * 2.0).max(1.0);
    let is_focused = focused == Some(id.as_str());

    Session {
        id,
        project,
        project_root: project_path.clone(),
        sub_path: String::new(),
        project_path,
        title,
        subtitle: String::new(),
        ctx,
        target,
        limit,
        model: model_label,
        model_version,
        pct,
        live,
        mtime,
        size_bytes: 0,
        cost_usd,
        focused: is_focused,
        compact: None,
    }
}

// --- desktop renderer state (focused session) ---

fn desktop_state_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OPENCODE_DESKTOP_STATE_DB") {
        if !p.is_empty() {
            let p = PathBuf::from(p);
            return p.exists().then_some(p);
        }
    }
    let cfg = dirs::config_dir()?;
    let stable = cfg.join("rune-opencode.stable").join("opencode.sqlite");
    if stable.exists() {
        return Some(stable);
    }
    let mut others = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&cfg) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("rune-opencode") {
                let p = e.path().join("opencode.sqlite");
                if p.exists() {
                    others.push(p);
                }
            }
        }
    }
    others.sort();
    others.into_iter().next()
}

static DESKTOP_SNAP: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Read the desktop renderer-state DB through its own cached temp snapshot (it is
/// also WAL and held open by the app, so a direct read-only open blocks on the live
/// writer's lock; the snapshot is rebuilt only when the state DB's fingerprint moves).
fn desktop_with_db<T>(f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
    let src = desktop_state_path()?;
    let fp = fingerprint_of(&src)?;
    let path = {
        let mut guard = DESKTOP_SNAP.lock().ok()?;
        let cached = match guard.as_ref() {
            Some(s) if s.fp == fp && s.path.exists() => Some(s.path.clone()),
            _ => None,
        };
        match cached {
            Some(p) => p,
            None => {
                let tmp = build_snapshot(&src, "greedout-opencode-state", "sqlite")?;
                if let Some(old) = guard.take() {
                    let _ = std::fs::remove_file(&old.path);
                }
                *guard = Some(Snapshot { path: tmp.clone(), fp });
                tmp
            }
        }
    };
    match Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => {
            let _ = conn.busy_timeout(Duration::from_millis(1000));
            f(&conn).ok()
        }
        Err(_) => None,
    }
}

/// Extract the session id from a persisted `lastActiveUrl` value, e.g.
/// `"/server/c2lkZWNhcg/session/ses_abc"` -> `ses_abc`.
fn parse_last_active_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let decoded = if trimmed.starts_with('"') {
        serde_json::from_str::<String>(trimmed).unwrap_or_else(|_| trimmed.to_string())
    } else {
        trimmed.to_string()
    };
    let rest = decoded.split("/session/").nth(1)?;
    let id = rest.split(['/', '?', '#']).next()?.trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// First session tab in a persisted `tabs` JSON array.
fn parse_tabs(value: &str) -> Option<String> {
    let v: Value = serde_json::from_str(value).ok()?;
    for item in v.as_array()? {
        if item.get("type").and_then(Value::as_str) == Some("session") {
            if let Some(id) = item
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn session_exists(id: &str) -> bool {
    use rusqlite::OptionalExtension;
    with_db(|conn| {
        conn.query_row("SELECT 1 FROM session_v2 WHERE id = ?1 LIMIT 1", [id], |r| r.get::<_, i64>(0))
            .optional()
            .map(|o| o.is_some())
    })
    .unwrap_or(false)
}

fn desktop_active_session() -> Option<(String, u64)> {
    let rows = desktop_with_db(|conn| {
        let mut stmt = conn.prepare(
            "SELECT key, value, updated_at FROM state
             WHERE name LIKE 'opencode.window.%.dat' AND key IN ('lastActiveUrl', 'tabs')
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?;
    let mut tab_candidate: Option<(String, i64)> = None;
    for (key, value, updated_at) in rows {
        let Some(sid) = (if key == "lastActiveUrl" {
            parse_last_active_url(&value)
        } else {
            parse_tabs(&value)
        }) else {
            continue;
        };
        if key == "lastActiveUrl" {
            if session_exists(&sid) {
                return Some((sid, updated_at.max(0) as u64));
            }
        } else if tab_candidate.as_ref().map(|(_, t)| updated_at > *t).unwrap_or(true) {
            tab_candidate = Some((sid, updated_at));
        }
    }
    if let Some((sid, ts)) = tab_candidate {
        if session_exists(&sid) {
            return Some((sid, ts.max(0) as u64));
        }
    }
    None
}

fn newest_session() -> Option<(String, u64)> {
    use rusqlite::OptionalExtension;
    with_db(|conn| {
        conn.query_row(
            "SELECT id, time_updated, time_created FROM session_v2
             WHERE parent_id IS NULL ORDER BY time_updated DESC LIMIT 1",
            [],
            |r| {
                let id: String = r.get(0)?;
                let updated: Option<i64> = r.get(1)?;
                let created: Option<i64> = r.get(2)?;
                Ok((id, updated.or(created).unwrap_or(0)))
            },
        )
        .optional()
    })
    .flatten()
    .map(|(id, ts)| (id, ts.max(0) as u64))
}

/// OpenCode's focused session, as `(session id, selection ms)`.
///
/// When the desktop renderer has persisted an active session URL, that is the exact
/// session the user is looking at, stamped with the state row's `updated_at`; when
/// it hasn't (CLI-only install, or no state yet) fall back to the most-recently-
/// updated session row, like Cursor's no-selection-marker path.
pub fn focused_session_id() -> Option<(String, u64)> {
    desktop_active_session().or_else(newest_session)
}

// --- history / chat / context explorer ---

/// Over-time curve for one session: one point per billed assistant/compaction turn,
/// carrying cumulative spend and that turn's prompt total (its context fill).
pub fn history(id: &str) -> Vec<Sample> {
    with_db(|conn| {
        let Some(row) = fetch_session(conn, id)? else { return Ok(Vec::new()) };
        let turns = fetch_turns(conn, id)?;
        let mut cost = 0.0;
        let mut out = Vec::new();
        for t in &turns {
            if t.kind == MsgKind::User || t.ts_ms <= 0 {
                continue;
            }
            let used_model = t.model.as_deref().or(row.model.as_deref());
            cost += turn_cost(used_model, t);
            out.push(Sample { t: t.ts_ms, ctx: t.tokens.prompt_total(), cost });
        }
        Ok(downsample(out, 200))
    })
    .unwrap_or_default()
}

/// Chat text of one session for browse search, in the same `ChatDoc` shape as the
/// Claude/Codex readers. Reads the DB by the id in `path`; `raw` is ignored (the
/// synthetic file has no bytes).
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
    let Some((row, turns)) = with_db(|conn| {
        let Some(row) = fetch_session(conn, &id)? else { return Ok(None) };
        let turns = fetch_turns(conn, &id)?;
        Ok(Some((row, turns)))
    })
    .flatten() else {
        return doc;
    };
    doc.title = row.title.clone();
    doc.cwd = row.directory.as_deref().and_then(native_dir);
    for t in &turns {
        if t.ts_ms > 0 {
            let iso = millis_to_iso(t.ts_ms);
            if doc.first_ts.is_none() {
                doc.first_ts = Some(iso.clone());
            }
            doc.last_ts = Some(iso);
        }
        if t.text.trim().is_empty() {
            continue;
        }
        if t.kind == MsgKind::User && doc.first_user.is_none() {
            doc.first_user = Some(t.text.clone());
        }
        doc.text.push_str(&t.text);
        doc.text.push('\n');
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

/// Ordered `(is_user, text, ts_ms)` for a session's non-empty user prompts and
/// assistant prose (compaction summaries and reasoning/tool parts excluded), feeding
/// the Context Explorer's estimated Messages tree.
pub(crate) fn chat_blocks(id: &str) -> Vec<(bool, String, Option<i64>)> {
    with_db(|conn| {
        Ok(fetch_turns(conn, id)?
            .into_iter()
            .filter(|t| t.kind != MsgKind::Compaction && !t.text.trim().is_empty())
            .map(|t| (t.kind == MsgKind::User, t.text, Some(t.ts_ms)))
            .collect())
    })
    .unwrap_or_default()
}

/// The session's live context fill, window, model and first-turn time for the
/// Context Explorer analysis: `(ctx_tokens, ctx_limit, model, first_turn_ms)`.
pub(crate) fn baseline_meter(
    id: &str,
) -> Option<(Option<u64>, Option<u64>, Option<String>, Option<i64>)> {
    let f = info(id)?;
    let limit = f.model.as_deref().map(|m| model_info(m).context_max);
    Some((f.ctx, limit, f.model, f.first_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free_tokens() -> Tokens {
        Tokens { input: 1000, output: 100, reasoning: 50, cache_read: 2000, cache_write: 0 }
    }

    #[test]
    fn id_round_trips_through_synthetic_path() {
        let id = "ses_d6fd047e2ffdcC8Hy3GtE3oftJ";
        let p = synthetic_path(id);
        assert_eq!(id_from_path(&p), id);
        assert!(p.starts_with(opencode_dir()));
        assert_eq!(id_from_path(Path::new("C:/x/tiny.opencode")), "tiny");
    }

    #[test]
    fn parse_tokens_reads_nested_cache_and_prompt_total() {
        let v: Value = serde_json::from_str(
            r#"{"tokens":{"input":5039,"output":125,"reasoning":71,"cache":{"read":2816,"write":7}}}"#,
        )
        .unwrap();
        let t = parse_tokens(&v).expect("tokens");
        assert_eq!(t.input, 5039);
        assert_eq!(t.output, 125);
        assert_eq!(t.reasoning, 71);
        assert_eq!(t.cache_read, 2816);
        assert_eq!(t.cache_write, 7);
        assert_eq!(t.prompt_total(), 5039 + 2816 + 7);
        // An errored assistant row with no tokens object is skipped.
        let none: Value = serde_json::from_str(r#"{"content":[],"finish":"error"}"#).unwrap();
        assert!(parse_tokens(&none).is_none());
    }

    #[test]
    fn parse_model_json_accepts_object_and_plain_ids() {
        assert_eq!(
            parse_model_json(r#"{"id":"deepseek-v4.1-flash","providerID":"opencode-go"}"#).as_deref(),
            Some("deepseek-v4.1-flash")
        );
        assert_eq!(parse_model_json("\"deepseek-v4.1-flash\"").as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(parse_model_json("deepseek-v4.1-flash").as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(parse_model_json(""), None);
    }

    #[test]
    fn turn_cost_prices_paid_tokens_and_zeros_free_models() {
        let t = Turn {
            id: "m".into(),
            kind: MsgKind::Assistant,
            ts_ms: 1,
            model: None,
            tokens: free_tokens(),
            logged_cost: 0.0,
            text: String::new(),
        };
        // Paid DeepSeek: 1000*0.15 + (100+50)*0.6 + 2000*0.003 per MTok.
        let paid = turn_cost(Some("deepseek-v4.1-flash"), &t);
        let want = (1000.0 * 0.15 + 150.0 * 0.6 + 2000.0 * 0.003) / 1_000_000.0;
        assert!((paid - want).abs() < 1e-12, "paid {paid}, want {want}");
        // Free model: explicit $0 row, not the Opus fallback.
        assert_eq!(turn_cost(Some("deepseek-v4.1-flash-free"), &t), 0.0);
        // A provider-logged nonzero cost wins over our table.
        let logged = Turn {
            id: "m2".into(),
            kind: MsgKind::Assistant,
            ts_ms: 1,
            model: None,
            tokens: free_tokens(),
            logged_cost: 0.42,
            text: String::new(),
        };
        assert_eq!(turn_cost(Some("some-other-model"), &logged), 0.42);
    }

    #[test]
    fn parse_last_active_url_finds_session_id() {
        assert_eq!(
            parse_last_active_url("\"/server/c2lkZWNhcg/session/ses_abc123\"").as_deref(),
            Some("ses_abc123")
        );
        assert_eq!(
            parse_last_active_url("/server/x/session/ses_abc123/message/msg_1").as_deref(),
            Some("ses_abc123")
        );
        assert_eq!(parse_last_active_url("\"/server/x/home\""), None);
        assert_eq!(parse_last_active_url(""), None);
    }

    #[test]
    fn parse_tabs_picks_first_session_tab() {
        let tabs = r#"[{"type":"session","server":"sidecar","sessionId":"ses_one"},{"type":"session","server":"sidecar","sessionId":"ses_two"}]"#;
        assert_eq!(parse_tabs(tabs).as_deref(), Some("ses_one"));
        assert_eq!(parse_tabs(r#"[{"type":"draft"}]"#), None);
        assert_eq!(parse_tabs("not json"), None);
    }

    #[test]
    fn native_dir_normalizes_windows_separators() {
        #[cfg(windows)]
        assert_eq!(native_dir("c:/claude-local/Greedout").as_deref(), Some(r"C:\claude-local\Greedout"));
        #[cfg(not(windows))]
        assert_eq!(native_dir("/home/me/proj").as_deref(), Some("/home/me/proj"));
        assert_eq!(native_dir("   "), None);
    }

    #[test]
    fn millis_to_iso_round_trips_known_instant() {
        let iso = millis_to_iso(1_789_423_799_103);
        assert_eq!(crate::scan::iso_to_millis(&iso), Some(1_789_423_799_103));
    }

    // Exercises the real local DB when present (skips cleanly on machines without
    // OpenCode), verifying candidate paths, real session reads, and cache parity.
    #[test]
    fn real_db_lists_sessions_and_facts_when_present() {
        if std::fs::metadata(opencode_db_path()).is_err() {
            return;
        }
        let stamped = candidates_stamped();
        for (id, mtime, _stamp) in &stamped {
            assert!(!id.is_empty());
            assert!(*mtime > 0);
            if let Some(chat) = cache_session(id) {
                if let Some(ctx) = chat.ctx {
                    assert!(ctx > 0);
                }
            }
            if let Some(f) = info(id) {
                if let Some(m) = &f.model {
                    assert!(!model_info(m).label.is_empty());
                }
                assert!(f.cost_usd >= 0.0 && f.cost_usd.is_finite());
            }
        }
        let cands = candidates();
        assert!(cands.iter().all(|(p, _)| p.starts_with(opencode_dir())));
    }
}
