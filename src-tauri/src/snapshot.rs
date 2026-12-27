//! Read-only temp copies of other tools' live SQLite DBs.
//!
//! A copy is shared by reference count and deleted when its last holder drops it:
//! Windows refuses to delete a file a SQLite connection has open, so deleting at the
//! moment a newer copy replaces it would leak the old one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use sysinfo::{Pid, ProcessesToUpdate, System};

/// File names are `<tag>-<pid>-<n>.<ext>`; the startup sweep only touches these tags.
const TAGS: [&str; 4] = [
    "greedout-opencode-state",
    "greedout-opencode",
    "greedout-cursor",
    "greedout-antigravity",
];

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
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

/// (mtime_ms, size) of a DB and its `-wal`, so a WAL-only write (which leaves the
/// main file's mtime alone) still invalidates the copy.
pub(crate) type Fingerprint = (u64, u64, u64, u64);

pub(crate) fn fingerprint_of(src: &Path) -> Option<Fingerprint> {
    std::fs::metadata(src).ok()?; // absent => not installed
    let (m1, s1) = file_stat(src);
    let (m2, s2) = file_stat(&sidecar(src, "-wal"));
    Some((m1, s1, m2, s2))
}

struct TempDb {
    path: PathBuf,
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Copy `src` (plus any `-wal`/`-shm` sidecars, sidecars first to minimize a torn
/// copy) to a unique temp file and fold the copied WAL in, dropping WAL mode so later
/// reads can open the copy READ-ONLY. `None` when the copy fails.
fn build(src: &Path, tag: &str, ext: &str) -> Option<TempDb> {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dst = TempDb {
        path: std::env::temp_dir().join(format!("{tag}-{}-{n}.{ext}", std::process::id())),
    };
    let mut extras = Vec::new();
    for suffix in ["-wal", "-shm"] {
        let s = sidecar(src, suffix);
        if s.exists() {
            let d = sidecar(&dst.path, suffix);
            if std::fs::copy(&s, &d).is_ok() {
                extras.push(d);
            }
        }
    }
    let built = std::fs::copy(src, &dst.path).is_ok()
        && match Connection::open_with_flags(&dst.path, OpenFlags::SQLITE_OPEN_READ_WRITE) {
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
    built.then_some(dst)
}

/// The current copy of one source DB, rebuilt only when the source's fingerprint moves.
pub struct SnapshotCache {
    tag: &'static str,
    ext: &'static str,
    current: Mutex<Option<(Fingerprint, Arc<TempDb>)>>,
}

impl SnapshotCache {
    pub const fn new(tag: &'static str, ext: &'static str) -> Self {
        Self { tag, ext, current: Mutex::new(None) }
    }

    fn get(&self, src: &Path) -> Option<Arc<TempDb>> {
        let fp = fingerprint_of(src)?;
        // Held across the copy so a concurrent caller reuses the result.
        let mut guard = self.current.lock().ok()?;
        if let Some((have, db)) = guard.as_ref() {
            if *have == fp && db.path.exists() {
                return Some(db.clone());
            }
        }
        let db = Arc::new(build(src, self.tag, self.ext)?);
        *guard = Some((fp, db.clone()));
        Some(db)
    }

    /// Run `f` on a read-only copy of `src`. `None` on any IO/SQL failure.
    pub fn with_db<T>(
        &self,
        src: &Path,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Option<T> {
        // Declared before `conn` so it outlives it: the file is deleted only after
        // the connection has closed.
        let db = self.get(src)?;
        let conn = Connection::open_with_flags(&db.path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let _ = conn.busy_timeout(Duration::from_millis(1000));
        f(&conn).ok()
    }
}

/// The PID in a copy's file name (or its sidecar's); `None` for any other file.
fn owner_pid(name: &str) -> Option<u32> {
    let rest = TAGS.iter().find_map(|t| name.strip_prefix(t)?.strip_prefix('-'))?;
    let (stem, ext) = rest.split_once('.')?;
    let (pid, n) = stem.split_once('-')?;
    let ext = ["-wal", "-shm", "-journal"]
        .iter()
        .find_map(|s| ext.strip_suffix(s))
        .unwrap_or(ext);
    if !matches!(ext, "db" | "sqlite" | "vscdb") {
        return None;
    }
    n.parse::<u64>().ok()?;
    pid.parse().ok()
}

fn sweep(dir: &Path, alive: impl Fn(u32) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(pid) = entry.file_name().to_str().and_then(owner_pid) {
            if !alive(pid) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Delete copies left behind by processes that have exited. A running instance's
/// files (debug and release can run together) are left alone.
pub fn sweep_dead() {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sweep(&std::env::temp_dir(), |pid| sys.process(Pid::from_u32(pid)).is_some());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("greedout-snaptest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn count(conn: &Connection) -> rusqlite::Result<i64> {
        conn.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
    }

    #[test]
    fn superseded_copy_is_deleted_after_its_open_reader_closes() {
        let dir = scratch("reader");
        let src = dir.join("src.db");
        let live = Connection::open(&src).unwrap();
        live.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);").unwrap();
        let cache = SnapshotCache::new("greedout-snaptest", "db");

        let old = cache
            .with_db(&src, |reader| {
                let old = PathBuf::from(reader.path().unwrap());
                // Grow the source so its fingerprint moves, then rebuild under the reader.
                live.execute("INSERT INTO t VALUES (zeroblob(100000))", [])?;
                assert_eq!(cache.with_db(&src, count), Some(2));
                #[cfg(windows)]
                assert!(std::fs::remove_file(&old).is_err(), "open copy must refuse deletion");
                assert_eq!(count(reader)?, 1);
                Ok(old)
            })
            .unwrap();
        assert!(!old.exists(), "superseded copy leaked");

        let current = cache.get(&src).unwrap().path.clone();
        drop(cache);
        assert!(!current.exists());
        drop(live);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sweep_removes_only_dead_owners_copies() {
        let dir = scratch("sweep");
        let dead = [
            "greedout-opencode-11-0.db",
            "greedout-opencode-11-0.db-wal",
            "greedout-opencode-state-11-1.sqlite",
            "greedout-cursor-11-2.vscdb-shm",
            "greedout-antigravity-11-3.db-journal",
        ];
        let kept = [
            "greedout-opencode-22-0.db",
            "greedout-opencode-state-22-1.sqlite",
            "greedout-cache-11",
            "greedout-opencode-11-0.log",
            "other-11-0.db",
        ];
        for f in dead.iter().chain(&kept) {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        sweep(&dir, |pid| pid == 22);
        for f in dead {
            assert!(!dir.join(f).exists(), "{f} should be removed");
        }
        for f in kept {
            assert!(dir.join(f).exists(), "{f} should be kept");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
