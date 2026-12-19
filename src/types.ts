// Mirror of the Rust `Session` payload emitted on the "sessions" event.
export interface Session {
  id: string;
  project: string; // short project name (last path component)
  projectPath: string; // full decoded path, for tooltip
  projectRoot: string; // directory of the project this session groups under
  subPath: string; // path from the project down to the session's dir; "" if none
  title: string; // customTitle, or custom label override
  subtitle: string; // lastPrompt, truncated
  ctx: number | null; // context tokens; null if no assistant usage yet
  target: number; // gauge budget: the model's sweet-spot token count
  limit: number; // the model's hard enforced context window
  model: string; // short model name (Opus / Sonnet / Haiku / …)
  modelVersion: string; // version from raw id (e.g. "4.8"); empty if unknown
  pct: number | null; // ctx / target, 0..1
  live: boolean; // mtime within ~2x poll = actively responding
  mtime: number; // unix seconds
  sizeBytes: number; // transcript .jsonl size on disk
  costUsd: number; // cumulative estimated spend so far, USD
  focused: boolean; // open in the Claude app right now (transient; bold + pinned top)
  compact?: Compact | null; // set for ~3 turns after a /compact; drives the compact strip
}

// A recent compaction on a session (within 3 post-compact turns). The gauge strip
// shows pre->post size; the full summary text is fetched lazily on click.
export interface Compact {
  pre: number; // context tokens just before the compaction
  post: number; // context tokens just after
  turnsSince: number; // assistant turns since the boundary, 0..3
  tsMs: number; // boundary timestamp, epoch ms
  hasSummary: boolean; // true (Claude): click opens the reader; false (Codex): summary encrypted, inert strip
}

// The full compaction summary, fetched on demand for the reader window.
export interface CompactSummary {
  pre: number;
  post: number;
  tsMs: number;
  text: string; // the isCompactSummary message content (plain string)
}

// One time-sample of a session, accumulated client-side for the history graph.
export interface Sample {
  t: number; // wall-clock ms when sampled
  ctx: number | null; // context tokens at that moment
  cost: number; // cumulative spend (USD) at that moment
}

// One billed assistant turn, for the Daily Spend window. Deduped across all
// transcripts by the backend, so summing costs never double-counts resumes.
export interface SpendEvent {
  t: number; // turn timestamp, epoch ms
  cost: number; // this turn's estimated USD cost
  session: string; // session id it was first seen in
  project: string; // readable project name (leaf)
  projectPath: string; // full project path (decoded dir for Claude, cwd for Codex)
  harness: string; // "claude-code" or "codex"
  title: string; // session title (custom title/label), "" if none yet
  mtime: number; // session's overall last-activity time (transcript mtime), epoch ms
}

// One aggregated bucket for the Daily Spend overview: total cost for a local day
// and a project leaf. Drives the months/days bar charts without loading per-turn
// events. Deduped + summed by the backend.
export interface SpendSummary {
  day: string; // local calendar day, "YYYY-MM-DD"
  project: string; // readable project name (leaf); "" if none
  cost: number; // summed estimated USD cost for this day + project
}

// Mirror of the Rust `limits::LimitWindow`: one plan-limit window (5-hour, weekly or monthly).
export interface LimitWindow {
  pct: number | null; // estimated share used, 0..1+; null until calibrated from /usage
  cost: number; // USD spent inside the window
  budget: number; // USD the estimate treats as 100%; 0 until calibrated
  elapsed: number | null; // fraction of the window elapsed, 0..1; null when its start is unknown
  resetsAt: number | null; // window end, epoch ms
}

export interface Limits {
  fiveHour: LimitWindow;
  weekly: LimitWindow;
  monthly?: LimitWindow; // OpenCode Go billing-cycle limit; absent for other harnesses
}

// What the history graph reports while a line is hovered; the focus panel swaps
// its big spend readout for these values.
export interface HistHover {
  line: "ctx" | "cost" | "floor";
  label: string; // small label above the number, e.g. "context"
  value: string; // the big number, preformatted
  time: string; // clock time of the hovered sample
  pct: number | null; // context share of target, for the gauge color
}

export interface Snapshot {
  sessions: Session[];
}

// Mirror of the Rust `baseline::Node`: one rectangle in the baseline treemap.
export interface BaselineNode {
  name: string;
  tokens: number;
  kind: "core" | "mcp" | "measured" | "deferred" | "messages";
  detail: string;
  /** Stable id of a Chat message block, for the click-to-open full-content panel. */
  gid?: number;
  /** ISO wall-clock of a Chat block/turn, for the "when" shown on sequential rects. */
  ts?: string;
  /** Cumulative spend (USD) for a browse-level tile (harness/project/session). */
  cost?: number;
  children: BaselineNode[];
}

// Mirror of the Rust `baseline::Report`.
export interface BaselineReport {
  ok: boolean;
  message: string;
  needsContext: boolean; // session has no /context snapshot yet
  total: number; // total context tokens at the snapshot
  max: number; // hard context window
  capturedAt: string; // ISO timestamp of the snapshot
  costRate: number; // estimated USD per context token (session model cache-read price)
  costIn: number; // USD per token, input rate (user prompts, tool results)
  costOut: number; // USD per token, output rate (agent text, thinking, tool calls)
  nodes: BaselineNode[];
}

// Mirror of the Rust `baseline::ContextSession`: a session that already has a
// `/context` snapshot, offered on the empty-state screen.
export interface ContextSession {
  id: string;
  title: string;
  project: string;
  subtitle: string; // last prompt, to disambiguate same-folder sessions
  capturedAt: string; // ISO timestamp of the newest /context run
}

// --- Cross-session browse (opt-in index; mirrors browse.rs) ---

// One harness/provider aggregate (Claude Code today).
export interface HarnessAgg {
  harness: string;
  label: string;
  projectCount: number;
  sessionCount: number;
  totalBytes: number;
  totalTokens: number;
  totalCost: number;
}

// One project (directory) aggregate within a harness.
export interface ProjectAgg {
  harness: string;
  project: string;
  projectPath: string;
  sessionCount: number;
  totalBytes: number;
  totalTokens: number;
  totalCost: number;
}

// One browsed session's cached metadata.
export interface SessionMeta {
  id: string;
  harness: string;
  project: string;
  projectPath: string;
  title: string;
  mtime: number; // unix ms
  sizeBytes: number;
  ctx: number | null;
  costUsd: number;
  model: string;
  turnCount: number;
  hasContextUsage: boolean;
}

// How much the Explorer has to show, and whether a sync is being followed.
export interface IndexProgress {
  done: number;
  total: number;
}

export interface BrowseStatus {
  indexed: number;
  scanning: boolean;
}

// Payload of the "browse-progress" event during a cache sync.
export interface BrowseProgress {
  phase: "sync" | "done" | "canceled";
  done: number;
  total: number;
}

export interface SearchProgress {
  phase: "search" | "done" | "canceled";
  done: number;
  total: number;
  hits: number;
}

export interface SearchHit {
  id: string;
  title: string;
  project: string;
  projectPath: string;
  sizeBytes: number;
  mtime: number;
  firstMs: number; // first transcript turn (session start)
  lastMs: number; // last transcript turn (last activity)
  score: number;
  snippet: string;
  harness: string; // "claude-code" | "codex"
}

// Mirror of the Rust `Config` (note the `N` key for max sessions).
export interface Config {
  poll_seconds: number; // refresh interval
  target_tokens: number; // fallback gauge budget when the model is unknown
  last_turn_max: number; // turn cost (USD) at which the "Last:" amount is full red
  follow_focus: boolean; // pin the session open in the Claude app to the top
  gauge_per_harness: boolean; // one large gauge per harness vs one total
  show_in_tray: boolean;
  show_in_taskbar: boolean;
  minimize_to_tray: boolean;
  close_to_tray: boolean;
  debug_logging: boolean;
  always_on_top: boolean;
  opacity: number; // window background opacity 0.3..1.0
  ui_scale: number; // UI zoom factor 0.5..3.0
  dim_hours: number; // age (h) at which a row reaches full dim; full <=1h, linear between
  theme: string; // color palette id; "auto" follows the OS (see THEMES in theme.ts)
  show_statusbar: boolean; // bottom status bar: per-core CPU + memory usage
  show_prompt: boolean; // show each session's latest prompt under its title
  clickable_titles: boolean; // main-window session/project titles open the Explorer
  check_updates: boolean; // ask GitHub for a newer version at launch
  agent_control: boolean; // serve the local agent (MCP) control pipe
  tips_shown?: boolean; // the Save on Token Costs page has opened itself once; absent until then
  font_ui: string;
  font_num: string;
  font_mono: string;
  font_weight: number;
  size_ui: number;
  size_num: number;
  size_mono: number;
  font_sets: UserFontSet[]; // offer the Context Explorer (menu + clickable titles)
}

// Mirror of the Rust `stats::SysStats`, emitted on the "sysstats" event.
export interface SysStats {
  cpus: number[]; // per-core CPU usage, 0..100
  memUsed: number; // bytes
  memTotal: number; // bytes
  memPct: number; // used / total, 0..1
}

// A user-defined theme and its palette. The Rust `themes::UserTheme` /
// `UserThemeColors` structs serialize to exactly this shape, which is the same
// shape the theme emitter (src/lib/themeCss.ts) already defines as ThemeData /
// ThemeColors. Re-exported here (rather than redeclared) so the mirror of the
// Rust payload cannot drift from the emitter's own contract.
export type { ThemeData as UserTheme, ThemeColors as UserThemeColors } from "./lib/themeCss";

/** A font set the user saved. Flat, so it spreads straight onto the prefs. */
export interface UserFontSet {
  id: string;
  label: string;
  font_ui: string;
  font_num: string;
  font_mono: string;
  font_weight: number;
  size_ui: number;
  size_num: number;
  size_mono: number;
}
