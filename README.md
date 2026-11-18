# Greedout

[![CI](https://github.com/kjustinkeener/Greedout/actions/workflows/ci.yml/badge.svg)](https://github.com/kjustinkeener/Greedout/actions/workflows/ci.yml)

<img src="docs/img/greedout-overview.png" alt="Greedout showing context usage and spend for a coding session" width="420">

A dashboard showing your most recently active AI coding sessions as live
gauges: how full each one's context window is, what it has cost so far, and how that has
moved over the session. **Claude Code** is the harness it supports today.

It works by reading the harness's own transcript files from disk (for Claude Code, the
JSONL under `~/.claude/projects`). Nothing is injected into the harness, no proxy sits in
front of it, and the app never needs an API key. Nothing in the gauges, the history graph
or the cost model is specific to one vendor: a harness qualifies once it writes per-turn
token counts somewhere on disk.

> **Why it exists:** context and spend readouts usually live inside the harness, one
> session at a time, and go missing entirely when the harness has no terminal to print
> them in. Claude Code's `statusLine`, for instance, never fires in the Windows MSIX
> desktop app. Greedout reconstructs the readout from the outside, and along the way gets
> to show several sessions at once rather than only the one in front of you.

<p align="center">
  <img src="docs/img/main-window.png" alt="Greedout showing three sessions, the focused one with a speedometer at 68% of its context target and a running spend total." width="420">
</p>

## Features

- **Live context gauges** for the N most recent sessions, sized against the model's
  target window, with the focused session promoted to a larger panel and a speedometer.
- **Estimated spend** per session, priced per turn by the model that actually ran it.
- **History graph** of context and cumulative cost across a session's turns.
- **Context Explorer**: a treemap breakdown of what is actually occupying a session's
  context, drilling from category down to individual messages and tool blocks, plus
  full-text search across chat content.
- **Browse** every session and project on disk, zooming from harness to project to
  session, with tiles sized by transcript size.
- **68 themes**, a **font picker** with roughly 50 bundled faces across three slots,
  Ctrl+wheel zoom, an optional CPU/memory status bar, and a system tray icon.

<p align="center">
  <img src="docs/img/context-explorer.png" alt="The Context Explorer showing a project's sessions as a treemap, tiles sized by transcript size and colored from green to red, each labelled with context, turns, model and estimated spend." width="760">
</p>

<p align="center">
  <em>The Context Explorer, sizing every session in a project by what it occupies on disk.</em>
</p>

<p align="center">
  <img src="docs/img/themes.png" alt="The theme browser, showing dozens of themes as live preview cards grouped into families such as neon, warm, cool, greens and neutral." width="560">
</p>

<p align="center">
  <em>Each theme card is a live preview, not a swatch.</em>
</p>

## Platform support

**Windows 10 and 11, and 64-bit Linux.** Linux releases are provided as a Debian
package and an AppImage, with a desktop entry, icon, and system-tray integration.
Installed-font enumeration uses fontconfig on Linux. Detecting which Claude session
currently has focus remains Windows-only; Linux instead orders sessions by activity.

## Install

On Windows, Greedout ships as a single `greedout.exe` and installs itself. Run the
downloaded exe and it shows an install card instead of the gauge window; it copies
itself to `%USERPROFILE%\.greedout`, adds a Start Menu shortcut (a desktop one if
you tick the box), and registers itself under Installed apps so it uninstalls the
ordinary way.

On 64-bit Debian/Ubuntu and compatible distributions, download the `.deb` and install
it with `sudo apt install ./greedout_<version>_amd64.deb`. It registers Greedout in the
desktop launcher and can be removed with `sudo apt remove greedout`. On other 64-bit
Linux distributions, download the `.AppImage`, make it executable (`chmod +x
Greedout_<version>_amd64.AppImage`), and run it. AppImages are portable; remove the
file to uninstall.

Everything Greedout writes (its config, labels, log and the opt-in browse cache) stays
in its platform app-data directory; `~/.claude` is only ever read. Windows installs are
per-user and need no administrator prompt. Linux package removal leaves configuration
and cache data in place so reinstalling preserves preferences.

Download it from [fasterdb.com/software/greedout](https://fasterdb.com/software/greedout/)
or the [releases page](https://github.com/kjustinkeener/Greedout/releases), or build from
source, below.

## Build from source

Prerequisites:

- **Rust** (stable, 1.77 or newer) via [rustup](https://rustup.rs/)
- **Node.js** 24 or newer. Not optional: the translation check imports the catalogs as
  TypeScript and relies on Node stripping the types, which older releases do not do, and
  the bundler needs 20+. CI pins 24 for the same reason.
- The [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your
  platform. On Windows that means the **MSVC C++ build tools** and the **WebView2
  runtime** (already present on Windows 11 and up-to-date Windows 10). On Debian/Ubuntu
  Linux, install `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`,
  and `patchelf`.

Then, from the repo root:

```powershell
npm install
npm run tauri dev
```

To produce the Windows release executable:

```powershell
npm run release
```

That is `tauri build --no-bundle`. There is deliberately no MSI or NSIS target:
those install into Program Files, where replacing the running exe needs
administrator rights, which is exactly what the self-installer avoids.

On Linux, produce install artifacts with:

```bash
npx tauri build --bundles deb,appimage
```

### Cutting a release

Version lives in three files and they must agree, because the updater compares
them with the version in the published manifest: `package.json`,
`src-tauri/tauri.conf.json`, and `src-tauri/Cargo.toml` (then
`cargo update -p greedout --precise X.Y.Z` to match the lockfile).

Pushing a `vX.Y.Z` tag builds the exe, signs it, writes `update.json`, and opens
a **draft** release. Drafts are invisible to installed copies, which is the
point: verify before publishing.

```powershell
gh release download vX.Y.Z -p greedout.exe -p update.json -D $HOME\greedout-rel
cargo run --release --manifest-path tools/verify-release/Cargo.toml -- $HOME\greedout-rel
```

Both lines matter. `VERIFY_OK` says an installed copy will accept this build;
`tampered rejected: true` says the verifier is actually checking something. Then
publish, which is the moment existing installs start seeing it:

```powershell
gh release edit vX.Y.Z --draft=false --latest
```

`npm run check` runs `svelte-check` and the translation gate
(`scripts/check-locales.mjs`), which is the check that makes Node 24 mandatory.

For the Rust side, build the frontend first: the crate embeds `dist/`, so
`cargo check` from `src-tauri/` fails on a fresh clone until `npm run build` has
run once. CI does the same, in that order.

```powershell
npm run build
cargo check --locked --manifest-path src-tauri/Cargo.toml
```

## Configuration

Settings live in `%USERPROFILE%\.greedout\config.json`, created with defaults on first run.
Most of it is reachable from the Settings window, so hand-editing is rarely necessary.

The keys that matter most:

| Key | Default | Meaning |
|---|---|---|
| `n` | `5` | How many sessions to show |
| `poll_seconds` | `2` | How often to re-read transcripts |
| `target_tokens` | `200000` | Where the gauge redlines |
| `last_turn_max` | `1.5` | Turn cost (USD) at which the "Last:" amount is full red |
| `dim_hours` | `24` | Rows fade out over this many hours of inactivity |
| `follow_focus` | `true` | Pin whichever session has focus to the top |
| `theme` | `auto` | Theme id, or `auto` to follow the OS |
| `browse_enabled` | | Opt in to the disk cache the cross-session browse view uses |

Custom row labels live in `%USERPROFILE%\.greedout\labels.json`; double-click a row title to
rename it. Window position, size and zoom are remembered between runs. Versions up to 0.2.2
kept these files under `~/.claude/greedout`; they move to the folder above automatically on
first launch of a newer build.

## Privacy and network access

Greedout reads session transcripts (today, Claude Code's), which contain your prompts and
the model's replies, so it is worth being precise about where that data goes: **nowhere.** Everything
stays on the machine. There is no telemetry, no analytics, and no account.

The frontend is granted no filesystem, shell or HTTP permissions at all (see
`src-tauri/capabilities/default.json`); every disk read goes through an explicit Rust
command. The one exception is deliberate and narrow: clicking the website address on
the install card asks Rust to hand a link to your browser, and that command accepts
nothing but an `https` address with no whitespace in it.

Update checks are the app's only outbound connection. Once at launch, Greedout asks
GitHub whether a newer version exists and sends nothing beyond what any HTTPS request
inherently reveals: no session data, no identifiers, no usage. Turn off "Check for
updates at launch" in Settings and it never asks; the button in About still works when
you want to check by hand.

The two limit dials under the spend figure read the clipboard once, only when you click
them, to calibrate from a copied `/usage` report. Nothing is read in the background and
the report never leaves your machine; the saved readings live in
`limit_calibration.json` beside the config.

The updater connects to GitHub directly and ignores proxy settings, both the system
proxy in Windows Internet Options and `HTTP_PROXY`/`HTTPS_PROXY`. On a network that only
lets traffic out through a proxy the launch check fails silently and the button in About
says "Couldn't check for updates"; download the new exe from the releases page instead.

A downloaded update is verified against a signing key built into the app before a single
byte is written to disk. An update that fails that check is discarded and the running
copy is untouched.

## A note on the money figures

Costs are **estimates, not bills**. Each turn is priced from its own token counts at its
model's published per-token rate, so a session on a flat-rate plan still shows a figure:
what the same work would have cost through the API. Published prices are compiled into
the app and go stale when a vendor changes its rates.

## Licence

[MIT](LICENSE).

Bundled fonts and other third-party components carry their own licences; see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Greedout is an independent project. It is not affiliated with or endorsed by Anthropic.
