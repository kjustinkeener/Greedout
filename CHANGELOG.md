# Changelog

All notable changes to Greedout are recorded here. This project follows
[Semantic Versioning](https://semver.org). Releases at or before v0.2.3 are
documented in the GitHub Releases notes and the `v*` git tags.

## [Unreleased]

## [0.8.1] - 2026-12-27

### Fixed
- Temp copies of the OpenCode, Cursor and Antigravity databases no longer pile up in the temp folder, and copies left by earlier runs are removed at startup.

## [0.8.0] - 2026-12-23

### Added
- OpenCode sessions: live context fill, spend, history browsing, search and Context Explorer, with subagent sessions folded into their parent.
- OpenCode Go plan usage in the limit dials: 5-hour, weekly and monthly.

### Changed
- Limit hover percentages below 10% show one decimal.

### Fixed
- A focused Codex session shows the 5-hour dial beside the weekly one when Codex reports that window.
- A session that returns to the live list reloads its history graph, and a failed history load is retried.

## [0.7.2] - 2026-12-15

### Fixed
- Match Antigravity's full `<title> - <workspace> - Antigravity` window title format (and truncated variants like `<title> - <workspace> - ...`) when tracking the active Antigravity chat.

## [0.7.1] - 2026-12-15

### Fixed
- Switching between chats in Google Antigravity now updates Greedout's focused session immediately by matching the Antigravity window title against `conversation_summaries.db`.

## [0.7.0] - 2026-12-15

### Added
- Support for Google Antigravity sessions: scans transcripts under `~/.gemini/antigravity` (or `ANTIGRAVITY_HOME`) for live context fill, token spend, history browsing, search, daily spend, and focus tracking.
- Harness badges in search hits and the lane chooser now distinguish Antigravity and Cursor alongside Claude and Codex.

## [0.6.0] - 2026-12-04

### Added
- The focus panel shows the last turn's cost ("Last:") under the spend figure, colored by its size and full red at $1.50. The threshold is "Last-turn red ($)" in Settings (`last_turn_max` in the config).
- When a Codex session is focused, the panel shows a weekly plan-usage dial read from Codex's own session logs.

### Changed
- The Save on Token Costs window puts the second sentence of its intro on its own line.
- Debug builds use their own data folder, control pipe and screenshots (`.greedout-dev`), so running a development build leaves the installed app's data alone.

### Fixed
- Following the focused Codex thread works when its route events are spread across several desktop app logs.
- The plan-limit dials stay in place between polls.

## [0.5.1] - 2026-11-06

### Changed
- A config without `tips_shown` now counts as not yet shown, so the Save on Token Costs window also opens once for existing installs. The first config written no longer contains `tips_shown`; Greedout records it as true once the window has opened.

## [0.5.0] - 2026-11-06

### Added
- A "Save on Token Costs" window (in the menu) explains how /compact and /clear cut spend, with charts, the gauge dial at three sizes and a copyable prompt that sets up a context-size reminder hook. It opens by itself once, on the first launch after a fresh install (`tips_shown` in the config; set it to false to see it open again). Translated into all 13 languages.
- An agent control surface: a per-user pipe and MCP server that let a local AI agent read live state and chat history and drive the app. Off by default; turn it on with "Enable agent control (MCP Server)" in Settings.

### Changed
- Greedout now installs into and keeps its data in `~\.greedout` instead of `%LOCALAPPDATA%\Greedout`. On the first run, existing settings, labels, themes and the indexed history move across and the old install folder is removed.
- The menu button fills the title bar height like the minimize and close buttons, and the titles of the sub-windows are brighter and larger.
- The Context Explorer's debug trace no longer writes to the webview console; it goes only to the debug log.

## [0.4.12] - 2026-11-04

### Added
- The star thank-you card has a close button.

### Fixed
- The star card no longer counts time the window spends hidden in the tray or minimized.

## [0.4.11] - 2026-11-04

### Changed
- The star card waits 10 minutes of use per launch before appearing, and stays hidden while an update is offered.

## [0.4.10] - 2026-11-04

### Changed
- The star card text is brighter.

## [0.4.9] - 2026-11-03

### Added
- A card above the dials asks once for a GitHub star. Saying you gave one unlocks
  nine Star Supporter themes in the theme browser. It can be snoozed or silenced.

## [0.4.8] - 2026-11-01

### Added
- A progress meter beside the Explorer search box shows how much chat text the
  search index has covered.
- The dial calibration and usage-clearing strings are translated into the 13 other
  languages.

### Changed
- The database file is now `cache.sqlite`. It rebuilds once on the next launch.
- The Context Explorer reads from the same cache as the limit dials and Daily
  Spend, so it opens instantly and its own scan is gone. Chat search is indexed in
  the background as transcripts grow, and sessions the index has not reached yet are
  still searched from disk.
- The Explorer's separate database, its opt-in step and its rescan button are
  removed.

## [0.4.7] - 2026-11-01

### Added
- 5-hour and weekly limit dials beside the context gauge, calibrated from a copied
  `/usage` report. Hover a dial for its usage and window shares, colored like the
  main gauge; right-click either dial to clear the saved usage readings.
- One ledger database now serves the limit dials and Daily Spend, covering Claude
  Code, Codex and Cursor.

### Changed
- The speedo percentage and context size take the same color as the spend figure.
- Startup is much faster: the first scan builds two sessions, then sizes the list
  from the free space in the window and pulls only the rows that fit. A poll costs
  about 30 ms, down from about 300 ms, and the first one about 140 ms, down from
  almost 6 s.
- Transcript scanning is faster: sessions resume their cost from the ledger, idle
  sessions reuse their last tail read, and the focus and transcript lookups skip
  per-file work.

## [0.4.6] - 2026-10-21

### Fixed
- The gauge pins the session you have focused again after the Claude desktop app
  moved its session data. Greedout now looks in every known location, preferring
  the newest, so older Claude versions keep working too.

## [0.4.5] - 2026-10-13

### Changed
- No functional changes. Version bump to exercise the in-app update path from
  v0.4.4, which now relaunches with `--wait-pid` and logs update timings.

## [0.4.4] - 2026-10-12

### Fixed
- The installed copy now records its own version on every launch, so the
  downgrade card no longer shows a stale version after an update.
- The installer's "already running" message now says Greedout or the installer
  is running.
- Startup cleanup no longer deletes a staged update that is still fresh, so a
  second launch cannot break an update in progress.

### Changed
- The updater and the installer hand-off relaunch with `--wait-pid`, so the new
  copy waits for the old one to exit. Update phase timings are logged to
  `update-timing.log`.

## [0.4.3] - 2026-10-12

### Fixed
- Update and reinstall step aside from locked exes, and uninstall only stops
  Greedout's own processes.

### Added
- Installed-copy guards, a staged swap and a downgrade card in the installer and
  updater.

## [0.4.2] - 2026-10-03

### Fixed
- The gauge no longer goes blank when one session id exists under two project
  folders; duplicates are collapsed to the newest file.
- Releases include `update.json` again and are published as drafts first, so
  in-app auto-update works.

## [0.4.1] - 2026-09-23

### Fixed
- Nested Linux release artifacts are published correctly.

## [0.4.0] - 2026-09-23

### Added
- Linux packages (AppImage and deb) and desktop support.

## [0.3.2] - 2026-09-16

### Fixed
- Context Explorer search is debounced off time-to-first-hit.

### Changed
- Settings toggles are split into window and Greedout groups.

## [0.3.1] - 2026-09-15

### Fixed
- Update banner layout in the narrow window.

## [0.3.0] - 2026-09-15

### Added
- Freshness and project grouping for Cursor in the Context Explorer and Daily
  Spend.

## [0.2.9] - 2026-09-14

### Added
- Cursor is now a supported harness, alongside Claude Code and Codex. Greedout
  reads Cursor's global chat database and shows each Cursor conversation as a live
  gauge: the context fill is Cursor's own real context-window meter, and spend is
  an estimate (Cursor does not persist per-turn token counts on current builds).
  Cursor conversations also appear in Browse, the Context Explorer and chat search,
  and each conversation is filed under its real workspace folder when Cursor has one
  open (conversations with no folder group under a "Cursor" bucket).
- When a Cursor window is frontmost, Greedout pins the conversation you last ran a
  turn in as the focused gauge, the same OS-foreground arbitration already used to
  choose between Claude Code and Codex.

### Changed
- Grok pricing and context window updated to grok-4.6 ($2/M input, $6/M output,
  500K window).

## [0.2.8] - 2026-09-12

### Added
- In-app theme editor. Duplicate a built-in theme or clone one of your own, then
  edit its background, token colors, gauge gradient, translucent surfaces and
  spend text with a live preview, and save it as a named custom theme. Custom
  themes group under "My Themes" at the top of the picker, persist to a sidecar
  file, and paint on cold start with no dark flash. Names that collide with a
  built-in or another custom theme are blocked.
- Every secondary window (Context Explorer, Daily Spend, Settings, About, the
  theme and font pickers) is now borderless and transparent like the main
  window: it rests at the Opacity level and snaps opaque on hover, easing back
  over two seconds. Context Explorer and Daily Spend gained a branded title bar
  with minimize, maximize/restore and close buttons.
- Context Explorer can size the browse-level tiles (harness, project and session
  lists) by measured spend, with a bytes/$ toggle in the toolbar, and a
  Best/Recent sort beside the search match count.

### Changed
- The CPU status-bar bars now follow the active theme, drawn as a bottom slice of
  the gauge gradient, and recolor instantly on a theme switch.
- The Context Explorer search toolbar was reworked: the rerun button moved inside
  the search box and the project filter pills moved to their own line.
- The Settings theme button shows a custom theme's name rather than its slug.
- Title-bar maximize buttons use proper maximize and restore-down glyphs that
  track whether the window is maximized.

## [0.2.7] - 2026-09-12

### Added
- The recent-compaction strip now appears for Codex sessions too. Codex writes no
  post-compact size in the boundary record and encrypts the summary, so the strip
  fills in one turn later (once the post size exists) and its trailing label reads
  "summary encrypted" instead of a reader link, but the pre and post sizes and the
  time since the compaction are shown the same as for Claude Code.

### Changed
- The full project path is now a tooltip on the project name only, instead of on
  the whole session row or panel. The session-title and project tooltips are
  labeled ("Session: ..." and "Project: ..."), each keeping its rename or explore
  hint on a second line. The Codex "summary encrypted" strip has an explanatory
  tooltip.

## [0.2.6] - 2026-09-12

### Added
- Recent-compaction strip on the focused gauge: right after a `/compact`, a
  full-width band under the readout shows the pre and post context size and how
  long ago it happened, and stays for the next three prompts. Click it to open a
  reader window with the full compaction summary text. Claude Code only; Codex
  compaction summaries are encrypted on disk and have no strip.

## [0.2.5] - 2026-09-12

### Added
- Live search in the Context Explorer: results update as you type once the
  query reaches three characters (the trigram index floor), instead of only on
  Enter. Shorter queries still search on Enter through the disk-scan path.

### Changed
- The live-search debounce is adaptive: it ratchets up to the slowest search
  roundtrip seen so far (clamped to a usable range), so an instant index stays
  responsive while a cache that leans on the slower disk scan backs off on its
  own rather than relaunching on every keystroke.

## [0.2.4] - 2026-09-11

### Added
- Codex (OpenAI) session support alongside Claude Code. Codex sessions appear in
  the live gauges, Browse, Daily Spend, the Context Explorer, and search:
  - Real per-session context window with a compaction reset, and a neutral
    placeholder (not 0%) with cumulative spend preserved across the
    just-compacted gap.
  - Per-model pricing and full display names for the GPT-5 family (including mini
    and nano tiers) and newer releases.
  - An estimated Context Explorer breakdown with chat drill-in.
  - Cross-harness focus detection, including pinning the focused thread from the
    desktop app.
- Cross-harness chat search: search now covers Codex sessions as well as Claude,
  and each hit is badged with its harness.
- An FTS5 trigram search index for instant substring search, plus a parallel
  scan with raw pre-filtering to speed searching.
- Hover tooltips on every Settings control, translated into all 13 locales.
- Per-window geometry: every resizable child window remembers its size and
  position and is clamped back on screen when reopened.
- Pricing and labeling for Claude Fable 5.1.
- A real automated test suite (Rust backend unit tests and frontend vitest)
  wired into CI, so both suites gate every change. Backend coverage grew to 85
  tests, including the Context Explorer breakdown parser and previously untested
  scan, Codex, and browse helpers.

### Changed
- A single token budget drives the gauges for every session across both
  harnesses.
- Settings reworked: removed the max-sessions cap, added a per-harness gauge
  toggle and a clear-cache button, and themed the controls.
- Scan progress is now one shared component across the Daily Spend and Context
  Explorer windows, so the two no longer diverge. It shows three labeled phase
  bars (Locating sessions, Parsing transcripts, Saving) with a count and elapsed
  time per phase; the theme gauge gradient sweeps once across the three bars and
  elapsed switches to seconds past one second.
- Daily Spend groups lanes by full session path and badges each lane with its
  harness.
- The About window was redesigned to match the launcher: borderless with
  full-panel drag, an in-panel close, resized to fit, and a retranslated tagline
  in all 13 locales.
- README trimmed (dropped the stale "no release yet" clause and tightened the
  download paragraph).

### Fixed
- Clearing the cache no longer leaves the Daily Spend and Context Explorer
  windows unable to refresh: the schema-ready flag is reset when the database is
  removed, so the next scan rebuilds the tables. The Context Explorer also
  auto-rebuilds its index when it is enabled but empty after a clear.
- Two crashes when decoding oddly named paths: the Codex session-id and the
  project-folder decoders sliced byte offsets that could split a multibyte UTF-8
  character, so a single unusually named file or folder could abort a scan.
- A Daily Spend crash (each_key_duplicate) when two lanes shared a leaf name.
- Removed a scan log whose per-line timing and coverage were misleading (it only
  sampled one item in N).

### Notes
- The source tree is kept free of U+2014 (em dash) in committed content.
