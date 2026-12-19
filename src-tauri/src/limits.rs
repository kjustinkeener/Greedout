//! Plan-limit dials: how much of the 5-hour and weekly allowance is used, against
//! how far through each window we are.
//!
//! Transcripts never record the real percentage, so usage is estimated: spend
//! inside the window divided by a dollar budget. The budget is learned from the
//! user's own `/usage` reports (copied, then read by clicking the dials): each
//! report pairs a real percentage with the local spend at that moment, and the
//! budget is fitted across the saved pairs. Until one exists the dials show
//! elapsed time only.
//!
//! Per-turn costs come from the conversation cache, which re-reads only the
//! transcript lines added since the last run.

use crate::config;
use crate::cache::{self, Windows, D7_MS, H5_MS};
use crate::scan;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Saved calibration pairs per window, and how long one stays useful.
const KEEP_PAIRS: usize = 10;
const PAIR_TTL_MS: i64 = 30 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    /// Estimated share used: window spend / budget, 0..1+. None until calibrated.
    pub pct: Option<f64>,
    /// Spend inside the window, USD.
    pub cost: f64,
    /// The budget the estimate divides by, USD; 0 until calibrated.
    pub budget: f64,
    /// Fraction of the window elapsed, 0..1; None when the window start is unknown.
    pub elapsed: Option<f64>,
    /// Window end, epoch ms.
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub five_hour: LimitWindow,
    pub weekly: LimitWindow,
    /// Third window for plans with a monthly cap (OpenCode Go); None elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly: Option<LimitWindow>,
}

/// One `/usage` reading: the real share used, and local spend over the same window
/// up to the moment the report was made.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pair {
    cost: f64,
    pct: f64,
    at: i64,
    /// The window's end, epoch ms; 0 on readings saved before this was kept.
    #[serde(default)]
    reset: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Calib {
    five: Vec<Pair>,
    week: Vec<Pair>,
    /// Latest reset instants read off a report, epoch ms. The weekly one is a fixed
    /// anchor rolled forward in whole weeks; the 5-hour one pins the live window.
    five_reset: i64,
    week_reset: i64,
}

fn calib_path() -> PathBuf {
    config::app_dir().join("limit_calibration.json")
}

fn load_calib() -> Calib {
    std::fs::read_to_string(calib_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_calib(c: &Calib) -> Result<(), String> {
    let _ = std::fs::create_dir_all(config::app_dir());
    let text = serde_json::to_string_pretty(c).map_err(|e| e.to_string())?;
    std::fs::write(calib_path(), text).map_err(|e| format!("could not save calibration: {e}"))
}

/// Least-squares budget through the origin (cost = budget * pct), so readings at a
/// high percentage, where rounding matters least, count most. 0 when there is none.
fn fit_budget(pairs: &[Pair]) -> f64 {
    let (num, den) = pairs.iter().fold((0.0, 0.0), |(n, d), p| (n + p.cost * p.pct, d + p.pct * p.pct));
    if den > 0.0 {
        num / den
    } else {
        0.0
    }
}

static LATEST: Mutex<Option<Limits>> = Mutex::new(None);
static LATEST_CODEX: Mutex<Option<Limits>> = Mutex::new(None);
static LATEST_OPENCODE: Mutex<Option<Limits>> = Mutex::new(None);

pub fn latest() -> Limits {
    LATEST.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

pub fn latest_codex() -> Limits {
    LATEST_CODEX.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

pub fn latest_opencode() -> Limits {
    LATEST_OPENCODE.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

const OPENCODE_TIMEOUT: Duration = Duration::from_millis(1200);

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Civil date (year, month, day) for days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 },
        _ => 30,
    }
}

/// Previous instant one calendar month before `end_ms`: same time of day, with
/// the day clamped to the previous month's length. Used to infer the monthly
/// billing window's start from its reset instant.
fn one_month_before_ms(end_ms: i64) -> i64 {
    let day_ms = 24 * 3600 * 1000;
    let days = end_ms.div_euclid(day_ms);
    let time = end_ms.rem_euclid(day_ms);
    let (y, m, d) = civil_from_days(days);
    let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    let pd = d.min(days_in_month(py, pm));
    days_from_civil(py, pm, pd) * day_ms + time
}

/// One OpenCode Go window from `/api/experimental/usage/limits`. The endpoint
/// reports the real percentage, so no local calibration is needed. A `None` length
/// marks the monthly billing window, whose span comes from stepping one calendar
/// month back from its reset.
fn opencode_window(w: Option<&serde_json::Value>, len: Option<i64>, now: i64) -> LimitWindow {
    let Some(w) = w else { return LimitWindow::default() };
    let Some(raw_pct) = w.get("percent").and_then(|p| p.as_f64()).filter(|p| p.is_finite() && *p >= 0.0) else {
        return LimitWindow::default();
    };
    let raw_reset = w.get("resetsAt").and_then(|r| r.as_i64());
    // A window past its reset cannot tell us the next window's usage.
    if raw_reset.is_some_and(|end| end <= now) {
        return LimitWindow::default();
    }
    let reset = raw_reset.filter(|end| *end > 0);
    let pct = raw_pct / 100.0;
    let limited = w.get("limited").and_then(|l| l.as_bool()).unwrap_or(false);
    let elapsed = reset.map(|end| match len {
        Some(len) => ((now - (end - len)) as f64 / len as f64).clamp(0.0, 1.0),
        None => {
            let start = one_month_before_ms(end);
            let span = (end - start).max(1);
            ((now - start) as f64 / span as f64).clamp(0.0, 1.0)
        }
    });
    LimitWindow {
        pct: Some(if limited { pct.max(1.0) } else { pct }),
        cost: 0.0,
        budget: 0.0,
        elapsed,
        resets_at: reset,
    }
}

/// Parse the OpenCode desktop sidecar's usage response. `data.go.rolling` is the
/// 5-hour window, `data.go.weekly` the weekly one, and `data.go.monthly` the
/// billing-cycle one. `data` is null when not signed in, and `go` is null off the
/// Go plan.
fn parse_opencode_limits(body: &str, now: i64) -> Option<Limits> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let go = v.get("data")?.get("go")?;
    if !go.is_object() {
        return None;
    }
    let monthly = opencode_window(go.get("monthly"), None, now);
    let out = Limits {
        five_hour: opencode_window(go.get("rolling"), Some(H5_MS), now),
        weekly: opencode_window(go.get("weekly"), Some(D7_MS), now),
        monthly: monthly.pct.is_some().then_some(monthly),
    };
    (out.five_hour.pct.is_some() || out.weekly.pct.is_some() || out.monthly.is_some()).then_some(out)
}

fn fetch_opencode_limits(now: i64) -> Option<Limits> {
    let raw = std::fs::read_to_string(config::opencode_service_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let url = v.get("url").and_then(|u| u.as_str())?.trim_end_matches('/');
    let password = v.get("password").and_then(|p| p.as_str())?;
    if url.is_empty() || password.is_empty() {
        return None;
    }
    let token = base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"));
    let agent = ureq::AgentBuilder::new().timeout(OPENCODE_TIMEOUT).build();
    let resp = agent
        .get(&format!("{url}/api/experimental/usage/limits"))
        .set("Authorization", &format!("Basic {token}"))
        .call()
        .ok()?;
    let mut body = String::new();
    resp.into_reader().take(256_000).read_to_string(&mut body).ok()?;
    parse_opencode_limits(&body, now)
}

// Codex writes account-wide snapshots on token_count events. Identify windows by
// their duration, not primary/secondary: some plans only have a weekly window.
fn codex_reading(line: &str, now: i64) -> Option<(i64, Limits)> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v["type"] != "event_msg" || v["payload"]["type"] != "token_count" { return None; }
    let rates = &v["payload"]["rate_limits"];
    if !rates.is_object() { return None; }
    if rates["limit_id"].as_str().is_some_and(|id| id != "codex") { return None; }
    let at = scan::iso_to_millis(v["timestamp"].as_str()?)?;
    let mut out = Limits::default();
    for key in ["primary", "secondary"] {
        let w = &rates[key];
        let Some(minutes) = w["window_minutes"].as_i64() else { continue };
        let slot = match minutes { 300 => &mut out.five_hour, 10080 => &mut out.weekly, _ => continue };
        let Some(pct) = w["used_percent"].as_f64().filter(|p| p.is_finite() && *p >= 0.0) else { continue };
        let reset = w["resets_at"].as_i64().and_then(|s| s.checked_mul(1000));
        // An old reading cannot tell us the next window's usage.
        if reset.is_some_and(|end| end <= now) { continue; }
        slot.pct = Some(pct / 100.0);
        slot.resets_at = reset;
        slot.elapsed = reset.map(|end| ((now - (end - minutes * 60_000)) as f64 / (minutes * 60_000) as f64).clamp(0.0, 1.0));
    }
    Some((at, out))
}

fn codex_limits(now: i64) -> Limits {
    let mut paths = crate::codex::candidates();
    paths.sort_unstable_by(|a, b| b.1.cmp(&a.1));
    let mut best: Option<(i64, Limits)> = None;
    for (path, mtime) in paths {
        if best.as_ref().is_some_and(|(at, _)| (mtime as i64 + 1) * 1000 < *at) { break; }
        let Ok(mut file) = std::fs::File::open(path) else { continue };
        let Ok(meta) = file.metadata() else { continue };
        let start = meta.len().saturating_sub(1024 * 1024);
        if file.seek(SeekFrom::Start(start)).is_err() { continue; }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() { continue; }
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines().rev().filter(|l| l.contains("\"rate_limits\"")) {
            if let Some(reading) = codex_reading(line, now) {
                if best.as_ref().is_none_or(|(at, _)| reading.0 > *at) { best = Some(reading); }
                break;
            }
        }
    }
    best.map(|(_, limits)| limits).unwrap_or_default()
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Spend of the open windows, from the cache after it catches up with the
/// conversations. `calib` supplies the resets a `/usage` report pinned.
fn gather(now: i64, calib: &Calib) -> Windows {
    cache::windows(now, calib.five_reset, calib.week_reset).unwrap_or_default()
}

/// While the window of the newest `/usage` reading is still open, the dial starts
/// from that reading and moves by the spend since at the fitted budget, so it shows
/// the reported share right after a paste. Otherwise spend over the fitted budget.
fn window(cost: f64, pairs: &[Pair], end: Option<i64>, len: i64, now: i64) -> LimitWindow {
    let fitted = fit_budget(pairs);
    let anchor = pairs.last().filter(|p| end.is_some_and(|e| e == p.reset));
    let pct = match anchor {
        Some(a) if fitted > 0.0 => Some((a.pct + (cost - a.cost) / fitted).max(0.0)),
        _ => (fitted > 0.0).then(|| cost / fitted),
    };
    // The budget the shown share implies, so cost / budget always reads as the dial.
    let budget = pct.filter(|p| *p > 0.0).map_or(fitted, |p| cost / p);
    LimitWindow {
        pct,
        cost,
        budget,
        elapsed: end.map(|e| ((now - (e - len)) as f64 / len as f64).clamp(0.0, 1.0)),
        resets_at: end,
    }
}

/// Estimate both windows from local conversations and the saved calibration. The
/// cache decides where each window ends (a pinned reset, else the activity-based
/// 5-hour window, else a trailing week) and keeps its running spend.
fn estimate(now: i64) -> Limits {
    let calib = load_calib();
    estimate_from(&gather(now, &calib), &calib, now)
}

fn estimate_from(w: &Windows, calib: &Calib, now: i64) -> Limits {
    Limits {
        five_hour: window(w.five.cost, &calib.five, w.five.end, H5_MS, now),
        weekly: window(w.seven.cost, &calib.week, w.seven.end, D7_MS, now),
        monthly: None,
    }
}

/// What a `/usage` report says about one limit: share used (0..1) and window end.
struct Reading {
    pct: f64,
    reset: i64,
}

struct Report {
    at: Option<i64>,
    five: Option<Reading>,
    week: Option<Reading>,
}

/// Read the "Plan limits" lines of a copied `/usage` report:
/// `- session-0: 25% (resets 2026-11-01T06:19:59.632633+00:00)` for the 5-hour
/// limit and `- weekly_all-1: ...` for the weekly one. Other limit lines (per-model
/// weekly caps) are ignored.
fn parse_report(text: &str) -> Option<Report> {
    let at = text
        .lines()
        .find(|l| l.contains("usage report"))
        .and_then(|l| l.split_once('(').map(|(_, r)| r.trim_end_matches(')').trim()))
        .and_then(scan::iso_to_millis);
    let (mut five, mut week) = (None, None);
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("- ") else { continue };
        let Some((name, rest)) = rest.split_once(':') else { continue };
        let slot = if name.starts_with("session") {
            &mut five
        } else if name.starts_with("weekly_all") {
            &mut week
        } else {
            continue;
        };
        let Some((pct, rest)) = rest.trim().split_once('%') else { continue };
        let Ok(pct) = pct.trim().parse::<f64>() else { continue };
        let Some(reset) = rest
            .split_once("resets")
            .map(|(_, r)| r.trim().trim_end_matches(')').trim())
            .and_then(scan::iso_to_millis)
        else {
            continue;
        };
        *slot = Some(Reading { pct: pct / 100.0, reset });
    }
    (five.is_some() || week.is_some()).then_some(Report { at, five, week })
}

/// Fold a pasted `/usage` report into the saved calibration.
fn calibrate(text: &str, now: i64) -> Result<Calib, String> {
    let report = parse_report(text).ok_or("not a /usage report")?;
    let at = report.at.unwrap_or(now);
    if now - at > D7_MS {
        return Err("that /usage report is too old".into());
    }
    // Spend inside the report's window, up to the moment the report was made.
    let spent = |end: i64, len: i64| -> f64 { cache::spent(end - len, end.min(at + 1)) };
    let mut calib = load_calib();
    if let Some(r) = &report.five {
        calib.five_reset = r.reset;
        if r.pct > 0.0 {
            calib.five.push(Pair { cost: spent(r.reset, H5_MS), pct: r.pct, at, reset: r.reset });
        }
    }
    if let Some(r) = &report.week {
        calib.week_reset = r.reset;
        if r.pct > 0.0 {
            calib.week.push(Pair { cost: spent(r.reset, D7_MS), pct: r.pct, at, reset: r.reset });
        }
    }
    for pairs in [&mut calib.five, &mut calib.week] {
        pairs.retain(|p| now - p.at < PAIR_TTL_MS);
        // Pasting the same report again replaces its reading rather than adding a copy.
        pairs.reverse();
        let mut seen = HashSet::new();
        pairs.retain(|p| seen.insert(p.at));
        pairs.reverse();
        let extra = pairs.len().saturating_sub(KEEP_PAIRS);
        pairs.drain(..extra);
    }
    save_calib(&calib)?;
    Ok(calib)
}

fn publish(app: &tauri::AppHandle, out: &Limits) {
    use tauri::Emitter;
    if let Ok(mut g) = LATEST.lock() {
        *g = Some(out.clone());
    }
    let _ = app.emit("limits", out);
}

/// Read the clipboard once, on the user's click, and calibrate from it.
pub fn calibrate_from_clipboard(app: &tauri::AppHandle) -> Result<Limits, String> {
    let text = arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .map_err(|_| "could not read the clipboard".to_string())?;
    let now = now_ms();
    let started = std::time::Instant::now();
    // Catch the cache up first, so the report is compared with current spend.
    let _ = gather(now, &load_calib());
    let scanned = started.elapsed();
    calibrate(&text, now)?;
    let out = estimate(now);
    config::debug_log(&config::load_config(), &format!("limits calibrate: scan {scanned:?}, total {:?}", started.elapsed()));
    publish(app, &out);
    Ok(out)
}

/// Forget every saved `/usage` reading, so both dials are uncalibrated again until
/// the next report is pasted (one report calibrates both).
pub fn clear(app: &tauri::AppHandle) -> Result<Limits, String> {
    save_calib(&Calib::default())?;
    let out = estimate(now_ms());
    publish(app, &out);
    Ok(out)
}

/// Background loop: refresh the estimate (cheap, cached per file), publishing each
/// result as the "limits" event.
pub fn spawn(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        let out = estimate(now_ms());
        let codex = codex_limits(now_ms());
        if let Ok(mut g) = LATEST_CODEX.lock() { *g = Some(codex.clone()); }
        { use tauri::Emitter; let _ = app.emit("codex-limits", &codex); }
        let opencode = fetch_opencode_limits(now_ms()).unwrap_or_default();
        if let Ok(mut g) = LATEST_OPENCODE.lock() { *g = Some(opencode.clone()); }
        { use tauri::Emitter; let _ = app.emit("opencode-limits", &opencode); }
        config::debug_log(
            &config::load_config(),
            &format!(
                "limits opencode 5h pct={:?} el={:?} end={:?} | 7d pct={:?} el={:?} end={:?} | 1mo pct={:?} el={:?} end={:?}",
                opencode.five_hour.pct,
                opencode.five_hour.elapsed,
                opencode.five_hour.resets_at,
                opencode.weekly.pct,
                opencode.weekly.elapsed,
                opencode.weekly.resets_at,
                opencode.monthly.as_ref().and_then(|m| m.pct),
                opencode.monthly.as_ref().and_then(|m| m.elapsed),
                opencode.monthly.as_ref().and_then(|m| m.resets_at)
            ),
        );
        config::debug_log(
            &config::load_config(),
            &format!(
                "limits 5h pct={:?} cost={:.2} budget={:.2} end={:?} el={:?} | 7d pct={:?} cost={:.2} budget={:.2} end={:?} el={:?}",
                out.five_hour.pct,
                out.five_hour.cost,
                out.five_hour.budget,
                out.five_hour.resets_at,
                out.five_hour.elapsed,
                out.weekly.pct,
                out.weekly.cost,
                out.weekly.budget,
                out.weekly.resets_at,
                out.weekly.elapsed
            ),
        );
        publish(&app, &out);
        std::thread::sleep(Duration::from_secs(20));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_windows_follow_duration_and_expire() {
        let line = r#"{"timestamp":"2026-01-01T00:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":24,"window_minutes":10080,"resets_at":1767830400},"secondary":{"used_percent":50,"window_minutes":300,"resets_at":1767243600}}}}"#;
        let now = scan::iso_to_millis("2026-01-01T00:00:00Z").unwrap();
        let (_, result) = codex_reading(line, now).unwrap();
        assert_eq!(result.weekly.pct, Some(0.24));
        assert_eq!(result.five_hour.pct, Some(0.5));
        let (_, expired) = codex_reading(line, now + H5_MS).unwrap();
        assert_eq!(expired.five_hour.pct, None);
        assert_eq!(expired.weekly.pct, Some(0.24));
        assert!(codex_reading(&line.replace("\"codex\"", "\"other\""), now).is_none());
    }

    #[test]
    fn opencode_go_limits_read_percent_and_window_elapsed() {
        let now = 1_800_000_000_000i64;
        let rolling_end = now + H5_MS / 2;
        let weekly_end = now + D7_MS / 4 * 3;
        let monthly_end = now + 30 * 24 * 3600 * 1000;
        let body = serde_json::json!({
            "location": {},
            "data": {
                "workspace": {},
                "go": {
                    "rolling": {"percent": 3, "limited": false, "resetsAt": rolling_end},
                    "weekly": {"percent": 1, "limited": false, "resetsAt": weekly_end},
                    "monthly": {"percent": 4, "limited": false, "resetsAt": monthly_end}
                }
            },
            "budgets": []
        })
        .to_string();
        let limits = parse_opencode_limits(&body, now).expect("go limits");
        assert_eq!(limits.five_hour.pct, Some(0.03));
        assert_eq!(limits.weekly.pct, Some(0.01));
        assert_eq!(limits.five_hour.resets_at, Some(rolling_end));
        assert_eq!(limits.weekly.resets_at, Some(weekly_end));
        assert!((limits.five_hour.elapsed.unwrap() - 0.5).abs() < 1e-9);
        assert!((limits.weekly.elapsed.unwrap() - 0.25).abs() < 1e-9);
        let monthly = limits.monthly.expect("monthly");
        assert_eq!(monthly.pct, Some(0.04));
        assert_eq!(monthly.resets_at, Some(monthly_end));
        let start = one_month_before_ms(monthly_end);
        let want = ((now - start) as f64 / (monthly_end - start) as f64).clamp(0.0, 1.0);
        assert!((monthly.elapsed.unwrap() - want).abs() < 1e-9);

        assert!(parse_opencode_limits(r#"{"data":null}"#, now).is_none());
        assert!(parse_opencode_limits(r#"{"data":{"go":null}}"#, now).is_none());
        let expired = serde_json::json!({
            "data": {"go": {"rolling": {"percent": 3, "limited": false, "resetsAt": now}}}
        })
        .to_string();
        assert!(parse_opencode_limits(&expired, now).is_none());

        let limited = serde_json::json!({
            "data": {"go": {"rolling": {"percent": 99, "limited": true, "resetsAt": rolling_end}}}
        })
        .to_string();
        let limits = parse_opencode_limits(&limited, now).expect("limited");
        assert_eq!(limits.five_hour.pct, Some(1.0));
        assert_eq!(limits.weekly.pct, None);
        assert!(limits.monthly.is_none());
    }

    #[test]
    fn one_month_before_steps_back_a_calendar_month() {
        let ms = |s: &str| scan::iso_to_millis(s).unwrap();
        assert_eq!(
            one_month_before_ms(ms("2027-01-19T09:24:13.000Z")),
            ms("2026-12-19T09:24:13.000Z")
        );
        assert_eq!(
            one_month_before_ms(ms("2026-01-31T12:00:00.000Z")),
            ms("2025-12-31T12:00:00.000Z")
        );
        assert_eq!(
            one_month_before_ms(ms("2025-03-31T00:00:00.000Z")),
            ms("2025-02-28T00:00:00.000Z")
        );
        assert_eq!(
            one_month_before_ms(ms("2024-03-31T00:00:00.000Z")),
            ms("2024-02-29T00:00:00.000Z")
        );
    }

    const REPORT: &str = "Claude Code usage report (2026-11-01T04:37:03.116Z)\nClient: x\n\nPlan limits:\n- session-0: 25% (resets 2026-11-01T06:19:59.632633+00:00)\n- weekly_all-1: 39% (resets 2026-11-05T17:59:59.632650+00:00)\n- weekly_fable-2: 5% (resets 2026-11-05T17:59:59+00:00)\n";

    #[test]
    fn report_reads_both_limits_and_ignores_the_rest() {
        let r = parse_report(REPORT).unwrap();
        assert_eq!(r.at, scan::iso_to_millis("2026-11-01T04:37:03.116Z"));
        let (f, w) = (r.five.unwrap(), r.week.unwrap());
        assert!((f.pct - 0.25).abs() < 1e-9 && (w.pct - 0.39).abs() < 1e-9);
        assert_eq!(f.reset, scan::iso_to_millis("2026-11-01T06:19:59.632Z").unwrap());
        assert!(parse_report("hello").is_none());
    }

    #[test]
    fn budget_fit_weights_high_percentages() {
        assert_eq!(fit_budget(&[]), 0.0);
        let p = |cost, pct| Pair { cost, pct, at: 0, reset: 0 };
        assert!((fit_budget(&[p(12.5, 0.25)]) - 50.0).abs() < 1e-9);
        // A noisy low reading barely moves a clean high one.
        let b = fit_budget(&[p(50.0, 1.0), p(15.0, 0.25)]);
        assert!((b - 50.0).abs() < 2.0, "{b}");
    }

    #[test]
    fn dial_starts_at_the_newest_reading_while_its_window_is_open() {
        let p = |cost, pct, reset| Pair { cost, pct, at: 0, reset };
        // Older readings imply a $50 budget; the newest, $60.
        let pairs = [p(10.0, 0.2, 1), p(30.0, 0.5, 2)];
        let budget = fit_budget(&pairs);
        // Same window: exactly the reported share at the reported spend.
        let w = window(30.0, &pairs, Some(2), H5_MS, 0);
        assert!((w.pct.unwrap() - 0.5).abs() < 1e-9);
        // Then it moves by the fitted budget.
        let w = window(35.0, &pairs, Some(2), H5_MS, 0);
        assert!((w.pct.unwrap() - (0.5 + 5.0 / budget)).abs() < 1e-9);
        assert!((w.cost / w.budget - w.pct.unwrap()).abs() < 1e-9);
        // A different window falls back to spend over the fitted budget.
        let w = window(35.0, &pairs, Some(3), H5_MS, 0);
        assert!((w.pct.unwrap() - 35.0 / budget).abs() < 1e-9);
    }
}
