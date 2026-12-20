<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { invoke } from "@tauri-apps/api/core";
  import type { Session, Sample, Limits } from "./types";
  import Row from "./lib/Row.svelte";
  import FocusPanel from "./lib/FocusPanel.svelte";
  import StatusBar from "./lib/StatusBar.svelte";
  import Brand from "./lib/Brand.svelte";
  import Icon from "./lib/Icon.svelte";
  import StarCard from "./lib/StarCard.svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
  import { LogicalSize } from "@tauri-apps/api/dpi";
  import { applyOpacity, applyTheme, type Theme } from "./lib/theme";
  import { t, watchLocale } from "./lib/i18n.svelte";
  import { openExplorer } from "./lib/explorerWindow";
  import { placeWindow } from "./lib/windowGeom";
  import type { Config } from "./types";

  let menuOpen = $state(false);

  const appWindow = getCurrentWindow();

  // Open the Settings panel in its own window (it can be taller than the gauge
  // window). Reuse the window if it's already open.
  async function openSettings() {
    menuOpen = false;
    const existing = await WebviewWindow.getByLabel("settings");
    if (existing) {
      // getByLabel can hand back a live window OR a stale handle for one that's
      // mid-teardown. show()+setFocus() reveals a real one; if it's a ghost the
      // calls reject, so force it closed and fall through to recreate.
      try {
        await existing.unminimize();
        await existing.show();
        await existing.setFocus();
        return;
      } catch {
        try {
          await existing.close();
        } catch {
          // already gone
        }
      }
    }
    await createSettingsWindow(true);
  }

  // Create the settings window. A close() still in flight can make this fail
  // asynchronously with "a webview with label `settings` already exists". The
  // error arrives via the tauri://error event (never thrown), so the window
  // silently never appears. Catch it, tear down the straggler, and retry once.
  async function createSettingsWindow(retry: boolean) {
    // Place it over the main window (a touch inset), not at the OS default spot.
    let pos: { x: number; y: number } | undefined;
    try {
      const sf = await appWindow.scaleFactor();
      const p = (await appWindow.outerPosition()).toLogical(sf);
      pos = { x: Math.round(p.x + 16), y: Math.round(p.y + 16) };
    } catch {
      // Position unavailable; let the OS place it.
    }
    // Honor the app's "Always on top" setting for this window too.
    const aot = (await invoke<Config>("get_config").catch(() => null))?.always_on_top ?? true;
    const w = new WebviewWindow("settings", {
      url: "settings.html",
      title: "Greedout Settings",
      width: 520,
      height: 420,
      minWidth: 440,
      minHeight: 240,
      // Borderless + transparent, like the main window: the panel supplies its
      // own title bar (Brand + Close), so no OS chrome.
      decorations: false,
      transparent: true,
      resizable: true,
      alwaysOnTop: aot,
      focus: true,
      ...(pos ? { x: pos.x, y: pos.y } : {}),
    });
    placeWindow(w, "settings");
    if (retry) {
      void w.once("tauri://error", async () => {
        const stale = await WebviewWindow.getByLabel("settings");
        if (stale) {
          try {
            await stale.close();
          } catch {
            // already gone
          }
        }
        // Let the teardown settle, then create without a further retry.
        setTimeout(() => void createSettingsWindow(false), 150);
      });
    }
  }

  // Open the About window (small, its own window like Settings). Reuse if open.
  async function openAbout() {
    menuOpen = false;
    const existing = await WebviewWindow.getByLabel("about");
    if (existing) {
      try {
        await existing.unminimize();
        await existing.show();
        await existing.setFocus();
        return;
      } catch {
        try {
          await existing.close();
        } catch {
          // already gone
        }
      }
    }
    let pos: { x: number; y: number } | undefined;
    try {
      const sf = await appWindow.scaleFactor();
      const p = (await appWindow.outerPosition()).toLogical(sf);
      pos = { x: Math.round(p.x + 16), y: Math.round(p.y + 16) };
    } catch {
      // Position unavailable; let the OS place it.
    }
    const aot = (await invoke<Config>("get_config").catch(() => null))?.always_on_top ?? true;
    const w = new WebviewWindow("about", {
      url: "about.html",
      title: "About Greedout",
      width: 380,
      height: 444,
      // Borderless, like Moonpool's About: the panel is one full-page drag region
      // (data-tauri-drag-region) with its own Close button, so no OS title bar.
      decorations: false,
      transparent: true,
      resizable: false,
      alwaysOnTop: aot,
      focus: true,
      ...(pos ? { x: pos.x, y: pos.y } : {}),
    });
    placeWindow(w, "about");
    void w.once("tauri://error", async () => {
      const stale = await WebviewWindow.getByLabel("about");
      if (stale) {
        try {
          await stale.close();
        } catch {
          // already gone
        }
      }
    });
  }

  // Open the compaction-summary reader for a session in its own window. Reuse the
  // window if already open (only the focused session shows a strip, so there is
  // effectively one reader at a time).
  async function openCompact(s: Session) {
    const q = new URLSearchParams({ id: s.id, title: `${s.title} · ${s.project}` });
    const url = `compact.html?${q.toString()}`;
    const existing = await WebviewWindow.getByLabel("compact");
    if (existing) {
      try {
        await existing.unminimize();
        await existing.show();
        await existing.setFocus();
        return;
      } catch {
        try {
          await existing.close();
        } catch {
          // already gone
        }
      }
    }
    let pos: { x: number; y: number } | undefined;
    try {
      const sf = await appWindow.scaleFactor();
      const p = (await appWindow.outerPosition()).toLogical(sf);
      pos = { x: Math.round(p.x + 24), y: Math.round(p.y + 24) };
    } catch {
      // Position unavailable; let the OS place it.
    }
    const aot = (await invoke<Config>("get_config").catch(() => null))?.always_on_top ?? true;
    const w = new WebviewWindow("compact", {
      url,
      title: "Compaction Summary",
      width: 560,
      height: 520,
      // Borderless + transparent like the other secondary windows.
      decorations: false,
      transparent: true,
      resizable: true,
      alwaysOnTop: aot,
      focus: true,
      ...(pos ? { x: pos.x, y: pos.y } : {}),
    });
    placeWindow(w, "compact");
    void w.once("tauri://error", async () => {
      const stale = await WebviewWindow.getByLabel("compact");
      if (stale) {
        try {
          await stale.close();
        } catch {
          // already gone
        }
      }
    });
  }

  // Open the baseline-context analysis in its own window (2x the gauge window,
  // separate from it) for the session open in the Claude app, or the most-recent
  // one if none is focused. Reuse the window if it's already open.
  async function openBaseline() {
    menuOpen = false;
    const s = sessions.find((x) => x.focused) ?? sessions[0];
    if (!s) return;
    const existing = await WebviewWindow.getByLabel("baseline");
    if (existing) {
      // Live window → reveal it at whatever size/position it was left at (it now
      // persists its geometry like the other windows). A ghost mid-teardown
      // rejects these, so force it closed and recreate.
      try {
        await existing.unminimize();
        await existing.show();
        await existing.setFocus();
        return;
      } catch {
        try {
          await existing.close();
        } catch {
          // already gone
        }
      }
    }
    await createBaselineWindow(s, true);
  }

  // Create the baseline window. A close() still in flight makes the constructor
  // fail asynchronously via tauri://error ("a webview with label `baseline`
  // already exists"), never thrown, so the window silently never appears.
  // Tear down the straggler and retry once.
  async function createBaselineWindow(s: Session, retry: boolean) {
    let pos: { x: number; y: number } | undefined;
    try {
      const sf = await appWindow.scaleFactor();
      const p = (await appWindow.outerPosition()).toLogical(sf);
      pos = { x: Math.round(p.x + 24), y: Math.round(p.y + 24) };
    } catch {
      // Position unavailable; let the OS place it.
    }
    const aot = (await invoke<Config>("get_config").catch(() => null))?.always_on_top ?? true;
    const q = new URLSearchParams({ id: s.id, title: `${s.title} · ${s.project}` });
    const w = new WebviewWindow("baseline", {
      url: `baseline.html?${q.toString()}`,
      title: "Context Explorer",
      width: 720,
      height: 560,
      // Borderless + transparent like the other secondary windows.
      decorations: false,
      transparent: true,
      resizable: true,
      alwaysOnTop: aot,
      focus: true,
      ...(pos ? { x: pos.x, y: pos.y } : {}),
    });
    placeWindow(w, "baseline");
    if (retry) {
      void w.once("tauri://error", async () => {
        const stale = await WebviewWindow.getByLabel("baseline");
        if (stale) {
          try {
            await stale.close();
          } catch {
            // already gone
          }
        }
        setTimeout(() => void createBaselineWindow(s, false), 150);
      });
    }
  }

  // Open the Daily Spend window (its own window, sized like the Explorer). It has
  // no per-session target, so it's a straight reuse-or-create like About. Reuse if
  // already open.
  async function openDailySpend() {
    menuOpen = false;
    const existing = await WebviewWindow.getByLabel("dailyspend");
    if (existing) {
      try {
        await existing.unminimize();
        await existing.show();
        await existing.setFocus();
        return;
      } catch {
        try {
          await existing.close();
        } catch {
          // already gone
        }
      }
    }
    await createDailySpendWindow(true);
  }

  async function createDailySpendWindow(retry: boolean) {
    let pos: { x: number; y: number } | undefined;
    try {
      const sf = await appWindow.scaleFactor();
      const p = (await appWindow.outerPosition()).toLogical(sf);
      pos = { x: Math.round(p.x + 24), y: Math.round(p.y + 24) };
    } catch {
      // Position unavailable; let the OS place it.
    }
    const aot = (await invoke<Config>("get_config").catch(() => null))?.always_on_top ?? true;
    const w = new WebviewWindow("dailyspend", {
      url: "dailyspend.html",
      title: "Daily Spend",
      width: 720,
      height: 560,
      minWidth: 420,
      minHeight: 320,
      // Borderless + transparent like the other secondary windows.
      decorations: false,
      transparent: true,
      resizable: true,
      alwaysOnTop: aot,
      focus: true,
      ...(pos ? { x: pos.x, y: pos.y } : {}),
    });
    placeWindow(w, "dailyspend");
    if (retry) {
      void w.once("tauri://error", async () => {
        const stale = await WebviewWindow.getByLabel("dailyspend");
        if (stale) {
          try {
            await stale.close();
          } catch {
            // already gone
          }
        }
        setTimeout(() => void createDailySpendWindow(false), 150);
      });
    }
  }

  // Open the usage-tips window (how /compact and /clear keep spend down). Reuse if open.
  async function openTips() {
    menuOpen = false;
    const existing = await WebviewWindow.getByLabel("tips");
    if (existing) {
      try {
        await existing.unminimize();
        await existing.show();
        await existing.setFocus();
        return;
      } catch {
        try {
          await existing.close();
        } catch {
          // already gone
        }
      }
    }
    let pos: { x: number; y: number } | undefined;
    try {
      const sf = await appWindow.scaleFactor();
      const p = (await appWindow.outerPosition()).toLogical(sf);
      pos = { x: Math.round(p.x + 24), y: Math.round(p.y + 24) };
    } catch {
      // Position unavailable; let the OS place it.
    }
    const aot = (await invoke<Config>("get_config").catch(() => null))?.always_on_top ?? true;
    const w = new WebviewWindow("tips", {
      url: "tips.html",
      title: "Save on Token Costs",
      width: 690,
      height: 640,
      minWidth: 360,
      minHeight: 360,
      decorations: false,
      transparent: true,
      resizable: true,
      alwaysOnTop: aot,
      focus: true,
      ...(pos ? { x: pos.x, y: pos.y } : {}),
    });
    placeWindow(w, "tips");
    void w.once("tauri://error", async () => {
      const stale = await WebviewWindow.getByLabel("tips");
      if (stale) {
        try {
          await stale.close();
        } catch {
          // already gone
        }
      }
    });
  }

  const openSession = (s: Session) =>
    openExplorer({ id: s.id, title: `${s.title} · ${s.project}`, project: s.project, view: "session" });
  const openProject = (s: Session) =>
    openExplorer({ id: s.id, title: s.project, project: s.project, view: "project" });

  const MAX_SAMPLES = 300;

  let sessions = $state<Session[]>([]);
  let limits = $state<Limits | null>(null);
  let codexLimits = $state<Limits | null>(null);
  let opencodeLimits = $state<Limits | null>(null);
  let error = $state<string | null>(null);
  // Auto-fit: render only as many rows as fit the window so the list fills the
  // space and never shows a scrollbar. `mainEl` is the scroll container (kept at
  // overflow:hidden); `visible` is trimmed to whole rows against its height.
  let mainEl = $state<HTMLElement | undefined>();
  let containerH = $state(0);
  let visible = $state(99);
  let dimHours = $state(24);
  let lastTurnMax = $state(1.5);
  let showStatusbar = $state(false);
  // Show each session's latest prompt under its title; on by default.
  let showPrompt = $state(true);
  // Make the session/project titles clickable (open the Explorer); on by default.
  let clickableTitles = $state(true);

  // The update offer. Null until a check comes back with something newer, so
  // the banner does not exist on the overwhelmingly common launch where the app
  // is already current.
  type UpdateInfo = { version: string; notes: string; url: string; signature: string };
  let update = $state<UpdateInfo | null>(null);
  let updateCurrent = $state("");
  let updateStatus = $state("");
  let updating = $state(false);
  let updateDone = $state(false);

  async function installUpdate() {
    if (!update || updating || updateDone) return; // the button stays mounted
    updating = true;
    updateStatus = t("update.downloading", { version: update.version });
    try {
      // On success this never returns: the replacement is already starting and
      // this process exits underneath us.
      await invoke("update_apply", { info: update });
      updateStatus = t("update.installed");
      updateDone = true;
    } catch (e) {
      updateStatus = t("update.failed", { error: String(e) });
      updating = false;
    }
  }

  // Grow to show everything, then shave one row at a time until nothing overflows.
  // Cheap (list is small) and free of oscillation. Runs whenever the snapshot or
  // the container height changes.
  let fitting = false;
  let lastPool = 0;
  let poolChanged = false;
  async function fit() {
    if (!mainEl || fitting) return;
    fitting = true;
    try {
      visible = sessions.length;
      await tick();
      let guard = 0;
      while (mainEl && mainEl.scrollHeight > mainEl.clientHeight + 1 && visible > 1 && guard++ < 100) {
        visible--;
        await tick();
      }
      // Let one overflowing row peek in (clipped by overflow:hidden) so a partially
      // cut-off session still hints there are more, rather than vanishing entirely.
      if (visible < sessions.length) {
        visible++;
        await tick();
      }
      // Tell the backend how many sessions to build. The scan starts with one (the
      // main dials). When the rows trimmed to fit, keep one past what shows. When
      // every row fit, measure the empty space under the last one and ask for as
      // many rows as it holds (plus the peeking one); with no row on screen yet to
      // measure, ask for one as a probe.
      let want = visible + 1;
      if (visible >= sessions.length) {
        want = sessions.length + 1;
        const last = mainEl?.lastElementChild?.getBoundingClientRect();
        const rows = mainEl ? Array.from(mainEl.querySelectorAll(".row")) : [];
        if (mainEl && last && rows.length > 0) {
          const free = mainEl.getBoundingClientRect().bottom - last.bottom;
          const r0 = rows[0].getBoundingClientRect();
          const pitch = rows.length > 1 ? rows[1].getBoundingClientRect().top - r0.top : r0.height;
          if (free > 0 && pitch > 0) want += Math.ceil(free / pitch);
        }
      }
      // An empty list (before the first snapshot) says nothing about space.
      if (sessions.length > 0 && want !== lastPool) {
        lastPool = want;
        poolChanged = true;
        await invoke("set_pool", { n: want }).catch(() => {});
      }
    } finally {
      fitting = false;
    }
    // Fetch right away at the new size instead of waiting for the next poll; the
    // snapshot re-runs fit(), which settles once the size stops changing.
    if (poolChanged) {
      poolChanged = false;
      record(await invoke<Session[]>("get_sessions"));
    }
  }

  $effect(() => {
    // Re-fit on new snapshots (row count/heights change) and on resize.
    void sessions;
    void containerH;
    fit();
  });

  $effect(() => {
    if (!mainEl) return;
    const ro = new ResizeObserver(() => {
      if (mainEl) containerH = mainEl.clientHeight;
    });
    ro.observe(mainEl);
    return () => ro.disconnect();
  });
  // Per-session time-series. Seeded once from the transcript (history from before
  // the app opened), then extended live as snapshots stream in.
  let history = $state<Map<string, Sample[]>>(new Map());
  const seeded = new Set<string>();
  const seeding = new Set<string>();
  const seedRetry = new Map<string, { at: number; delay: number }>();
  const SEED_RETRY_MIN_MS = 2500;
  const SEED_RETRY_MAX_MS = 60000;

  function seedFailed(id: string, now: number) {
    const delay = Math.min(SEED_RETRY_MAX_MS, seedRetry.get(id)?.delay ?? SEED_RETRY_MIN_MS);
    seedRetry.set(id, { at: now + delay, delay: Math.min(SEED_RETRY_MAX_MS, delay * 2) });
  }

  // Backfill one session's earlier curve from its transcript, once per stay in the
  // poll pool. A failed or empty read (e.g. the OpenCode snapshot was mid-checkpoint)
  // retries with backoff instead of leaving the graph on live-only points forever.
  async function seedHistory(id: string) {
    if (seeded.has(id) || seeding.has(id)) return;
    seeding.add(id);
    try {
      const base = await invoke<Sample[]>("get_history", { id });
      if (!base.length) {
        seedFailed(id, Date.now());
        return;
      }
      seeded.add(id);
      seedRetry.delete(id);
      const cur = history.get(id) ?? [];
      const firstLive = cur.length ? cur[0].t : Infinity;
      const merged = [...base.filter((s) => s.t < firstLive), ...cur];
      if (merged.length > MAX_SAMPLES) merged.splice(0, merged.length - MAX_SAMPLES);
      const next = new Map(history);
      next.set(id, merged);
      history = next;
    } catch {
      seedFailed(id, Date.now());
    } finally {
      seeding.delete(id);
    }
  }

  function record(snapshot: Session[]) {
    sessions = snapshot;
    const t = Date.now();
    const next = new Map<string, Sample[]>();
    const present = new Set<string>();
    for (const s of snapshot) {
      present.add(s.id);
      const prev = history.get(s.id) ?? [];
      const last = prev[prev.length - 1];
      // Only append when context or spend actually moved; otherwise idle polls
      // would keep stretching the graph's time span sideways.
      const changed = !last || last.ctx !== s.ctx || last.cost !== s.costUsd;
      const series = changed ? [...prev, { t, ctx: s.ctx, cost: s.costUsd }] : prev;
      if (series.length > MAX_SAMPLES) series.splice(0, series.length - MAX_SAMPLES);
      next.set(s.id, series); // drop series for sessions no longer present
      if (!seeded.has(s.id) && !seeding.has(s.id)) {
        const wait = seedRetry.get(s.id);
        if (!wait || t >= wait.at) seedHistory(s.id);
      }
    }
    // Leaving the pool drops the series, so re-entry needs a fresh backfill.
    for (const id of [...seeded]) if (!present.has(id)) seeded.delete(id);
    for (const id of [...seedRetry.keys()]) if (!present.has(id)) seedRetry.delete(id);
    history = next;
  }

  // Ctrl + mousewheel zooms the whole UI (CSS zoom) and grows/shrinks the window
  // by the same factor, so the layout stays pixel-tight at any scale.
  let uiScale = 1;
  let saveScaleTimer: ReturnType<typeof setTimeout> | undefined;
  async function zoomBy(factor: number) {
    const next = Math.min(3, Math.max(0.5, uiScale * factor));
    const ratio = next / uiScale;
    if (ratio === 1) return;
    uiScale = next;
    document.documentElement.style.zoom = String(uiScale);
    try {
      const sf = await appWindow.scaleFactor();
      const cur = (await appWindow.innerSize()).toLogical(sf);
      await appWindow.setSize(new LogicalSize(cur.width * ratio, cur.height * ratio));
    } catch {
      // Window resize unavailable; the UI still scales.
    }
    // Row heights changed with the zoom: re-measure how many rows fit.
    await tick();
    fit();
    // Debounce-persist the zoom so it's restored next launch (window size is
    // persisted separately, in winstate.rs).
    clearTimeout(saveScaleTimer);
    saveScaleTimer = setTimeout(() => invoke("set_ui_scale", { scale: uiScale }), 400);
  }
  function onWheel(e: WheelEvent) {
    if (!e.ctrlKey) return;
    e.preventDefault();
    zoomBy(e.deltaY < 0 ? 1.1 : 1 / 1.1);
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    let unlistenOpacity: (() => void) | undefined;
    let unlistenDim: (() => void) | undefined;
    let unlistenLastTurn: (() => void) | undefined;
    let unlistenTheme: (() => void) | undefined;
    let unlistenStatusbar: (() => void) | undefined;
    let unlistenPrompt: (() => void) | undefined;
    let unlistenLinks: (() => void) | undefined;
    let unlistenLocale: (() => void) | undefined;
    let unlistenAgent: (() => void) | undefined;
    let unlistenLimits: (() => void) | undefined;
    let unlistenCodexLimits: (() => void) | undefined;
    let unlistenOpencodeLimits: (() => void) | undefined;
    window.addEventListener("wheel", onWheel, { passive: false });
    (async () => {
      try {
        // Apply the saved window opacity and zoom before first paint. Window
        // size/position are restored in setup by winstate.rs.
        const cfg0 = await invoke<Config>("get_config");
        applyOpacity(cfg0.opacity);
        applyTheme(cfg0.theme ?? "dark");
        uiScale = cfg0.ui_scale ?? 1;
        dimHours = cfg0.dim_hours ?? 24;
        lastTurnMax = cfg0.last_turn_max ?? 1.5;
        showStatusbar = cfg0.show_statusbar ?? false;
        showPrompt = cfg0.show_prompt ?? true;
        clickableTitles = cfg0.clickable_titles ?? true;
        // Fire and forget, and silent on failure: an app that cannot reach
        // GitHub is still a working app, and saying so on every launch behind a
        // captive portal would be noise.
        if (cfg0.check_updates ?? true) {
          void invoke<{ current: string; available: UpdateInfo | null }>("update_check")
            .then((r) => {
              updateCurrent = r.current;
              if (r.available) update = r.available;
            })
            .catch(() => {});
        }
        document.documentElement.style.zoom = String(uiScale);
        // First launch after a fresh install: show the Save on Token Costs page once.
        if (!cfg0.tips_shown) {
          void openTips();
          void invoke("mark_tips_shown").catch(() => {});
        }
        // Prime with an immediate snapshot, then stream updates.
        record(await invoke<Session[]>("get_sessions"));
        unlisten = await listen<Session[]>("sessions", (e) => record(e.payload));
        limits = await invoke<Limits>("get_limits");
        unlistenLimits = await listen<Limits>("limits", (e) => (limits = e.payload));
        codexLimits = await invoke<Limits>("get_codex_limits");
        unlistenCodexLimits = await listen<Limits>("codex-limits", (e) => (codexLimits = e.payload));
        opencodeLimits = await invoke<Limits>("get_opencode_limits");
        unlistenOpencodeLimits = await listen<Limits>("opencode-limits", (e) => (opencodeLimits = e.payload));
        // Settings (separate window) pushes a live dim-hours preview on change.
        unlistenDim = await listen<number>("dim-hours", (e) => (dimHours = e.payload));
        unlistenLastTurn = await listen<number>("last-turn-max", (e) => (lastTurnMax = e.payload));
        // Settings (separate window) toggles the status bar live.
        unlistenStatusbar = await listen<boolean>("show-statusbar", (e) => (showStatusbar = e.payload));
        // Settings toggles the prompt text under each session live.
        unlistenPrompt = await listen<boolean>("show-prompt", (e) => (showPrompt = e.payload));
        // Settings toggles clickable session/project titles live.
        unlistenLinks = await listen<boolean>("clickable-titles", (e) => (clickableTitles = e.payload));
        // The Settings window (separate) previews/saves opacity via this event.
        unlistenOpacity = await listen<number>("opacity-preview", (e) => applyOpacity(e.payload));
        // Settings (separate window) pushes a live theme preview on change.
        unlistenTheme = await listen<Theme>("theme", (e) => applyTheme(e.payload));
        // The agent control surface asks for windows to be opened as a click would.
        unlistenAgent = await listen<{ window: string; id?: string; view?: string }>("agent:open", async (e) => {
          const { window: w, id, view } = e.payload;
          if (w === "settings") return void openSettings();
          if (w === "about") return void openAbout();
          if (w === "dailyspend") return void openDailySpend();
          if (w === "tips") return void openTips();
          if (!id) return;
          const live = sessions.find((x) => x.id === id);
          if (w === "compact") return live ? void openCompact(live) : undefined;
          if (live) return void (view === "project" ? openProject(live) : openSession(live));
          const m = await invoke<{ title: string; project: string } | null>("browse_session", { id });
          if (m) openExplorer({ id, title: view === "project" ? m.project : `${m.title} · ${m.project}`, project: m.project, view: view === "project" ? "project" : "session" });
        });
        unlistenLocale = await watchLocale();
      } catch (e) {
        error = String(e);
      }
    })();
    return () => {
      unlisten?.();
      unlistenLimits?.();
      unlistenCodexLimits?.();
      unlistenOpencodeLimits?.();
      unlistenOpacity?.();
      unlistenDim?.();
      unlistenLastTurn?.();
      unlistenTheme?.();
      unlistenStatusbar?.();
      unlistenPrompt?.();
      unlistenLinks?.();
      unlistenLocale?.();
      unlistenAgent?.();
      window.removeEventListener("wheel", onWheel);
    };
  });

  async function rename(s: Session) {
    const next = prompt(t("main.renamePrompt", { title: s.title }), s.title);
    if (next == null) return;
    await invoke("set_label", { id: s.id, label: next.trim() || null });
    // Optimistic; the next poll will confirm.
    sessions = sessions.map((x) => (x.id === s.id ? { ...x, title: next.trim() || x.title } : x));
  }
</script>

<header class="titlebar" data-tauri-drag-region>
  <Brand size={16} font={15} />
  <div class="menu">
    <button class="dots" title={t("menu.menu")} aria-label={t("menu.menu")} onclick={() => (menuOpen = !menuOpen)}>
      <Icon name="more" size={16} width={3} />
    </button>
    {#if menuOpen}
      <button class="scrim" aria-label={t("menu.closeMenu")} onclick={() => (menuOpen = false)}></button>
      <div class="dropdown">
        <button class="item" onclick={openBaseline}>
          <span class="mi"><Icon name="layout" size={14} /></span>
          {t("menu.explorer")}
        </button>
        <button class="item" onclick={openDailySpend}>
          <span class="mi"><Icon name="bar-chart" size={14} /></span>
          {t("menu.dailySpend")}
        </button>
        <button class="item" onclick={openTips}>
          <span class="mi"><Icon name="compact" size={14} /></span>
          {t("menu.tips")}
        </button>
        <button class="item" onclick={openSettings}>
          <span class="mi"><Icon name="sliders" size={14} /></span>
          {t("menu.settings")}
        </button>
        <button class="item" onclick={openAbout}>
          <span class="mi"><Icon name="info" size={14} /></span>
          {t("menu.about")}
        </button>
      </div>
    {/if}
  </div>
  <div class="controls">
    <button class="ctl" title={t("win.minimize")} aria-label={t("win.minimize")} onclick={() => appWindow.minimize()}>
      <Icon name="minus" size={11} width={1.5} />
    </button>
    <button class="ctl close" title={t("win.close")} aria-label={t("win.close")} onclick={() => appWindow.close()}>
      <Icon name="x" size={11} width={1.5} />
    </button>
  </div>
</header>

<main bind:this={mainEl}>
  {#if update}
    <div class="update">
      <div class="urow">
        <span class="uicon"><Icon name={updateDone ? "check" : "arrow-up"} size={12} /></span>
        <span class="utext">
          {updateStatus || t("update.available", { version: update.version, current: updateCurrent })}
        </span>
      </div>
      {#if !updating && !updateDone}
        <div class="uactions">
          <button class="ubtn" onclick={installUpdate}>{t("update.install")}</button>
        </div>
        <button
          class="udismiss"
          onclick={() => (update = null)}
          title={t("update.dismiss")}
          aria-label={t("update.dismiss")}
        >
          <Icon name="x" size={11} />
        </button>
      {/if}
    </div>
  {/if}
  <StarCard suppress={!!update} />
  {#if error}
    <div class="msg err">{error}</div>
  {:else if sessions.length === 0}
    <div class="msg">{t("main.noSessions")}</div>
  {:else}
    {#each sessions.slice(0, visible) as s, i (s.id)}
      {#if s.focused}
        <FocusPanel
          session={s}
          samples={history.get(s.id) ?? []}
          {limits}
          {codexLimits}
          {opencodeLimits}
          {lastTurnMax}
          onRename={() => rename(s)}
          onOpenSession={() => openSession(s)}
          onOpenProject={() => openProject(s)}
          onOpenCompact={() => openCompact(s)}
          {showPrompt}
          linksEnabled={clickableTitles}
        />
      {:else}
        <Row
          session={s}
          onRename={() => rename(s)}
          onOpenSession={() => openSession(s)}
          onOpenProject={() => openProject(s)}
          top={i === 0}
          {dimHours}
          {showPrompt}
          linksEnabled={clickableTitles}
        />
      {/if}
    {/each}
  {/if}
</main>

{#if showStatusbar}
  <StatusBar />
{/if}

<style>
  /* The one thing in this window that appears without being asked for, so it
     sits above the list rather than replacing anything, and it can be waved
     away. Colored with the gauge's own cyan so it reads as part of the app. */
  .update {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 0 0 6px;
    padding: 6px 8px;
    border: 1px solid color-mix(in srgb, var(--g0) 55%, transparent);
    border-radius: 7px;
    background: color-mix(in srgb, var(--g0) 10%, transparent);
    font-size: 11.5px;
  }
  .urow {
    display: flex;
    align-items: center;
    gap: 7px;
    padding-right: 16px; /* keep text clear of the corner dismiss */
  }
  .uactions {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }
  .uicon {
    display: grid;
    place-items: center;
    flex: 0 0 auto;
    width: 17px;
    height: 17px;
    border-radius: 50%;
    background: var(--g0);
    color: rgb(var(--bg-rgb));
  }
  .utext {
    flex: 1 1 auto;
    min-width: 0;
    line-height: 1.35;
    white-space: pre-line;
  }
  .ubtn {
    flex: 0 0 auto;
    padding: 3px 8px;
    font: inherit;
    font-size: 11px;
    font-size-adjust: var(--font-ui-adj);
    font-weight: var(--w-semibold);
    color: rgb(var(--bg-rgb));
    background: var(--g0);
    border: none;
    border-radius: 5px;
    cursor: pointer;
  }
  .ubtn:hover {
    filter: brightness(1.08);
  }
  .udismiss {
    position: absolute;
    top: 4px;
    right: 4px;
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    padding: 0;
    color: var(--muted);
    background: none;
    border: none;
    border-radius: 4px;
    cursor: pointer;
  }
  .udismiss:hover {
    color: var(--fg);
    background: var(--panel);
  }
  header {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 4px 0 10px;
    height: 28px;
    background: var(--panel);
    border-bottom: 1px solid var(--edge);
    cursor: grab;
    flex: 0 0 auto;
    user-select: none;
    -webkit-user-select: none;
  }
  .menu {
    margin-left: auto;
    position: relative;
    display: flex;
    align-items: stretch;
    height: 100%;
  }
  .dots {
    width: 30px;
    background: none;
    border: none;
    color: var(--fg);
    cursor: pointer;
    display: grid;
    place-items: center;
    padding: 0;
  }
  /* Stay legible when the opacity slider makes the window see-through and the desktop
     shows behind the titlebar. A stroke is not text, so text-shadow does nothing to it
     and the shadow has to be a filter. */
  .dots :global(svg),
  .ctl :global(svg) {
    filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.7));
  }
  .dots:hover {
    color: var(--fg);
    background: var(--hover);
  }
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 9;
    background: none;
    border: none;
    cursor: default;
  }
  .dropdown {
    position: absolute;
    right: 0;
    top: 24px;
    z-index: 10;
    /* max-content so a label never wraps to min-content inside this ~30px
       button wrapper, but as WIDTH not min-width: a min-width beats max-width,
       and a long translation would then run off a 340px window with no clamp. */
    width: max-content;
    max-width: 90vw;
    /* Solid, not var(--bg): this sits inside #app, which is already painted with
       var(--bg), so the alpha would compose with itself and the menu would end up
       at an opacity nobody chose. A menu wants to be readable, so say opaque. */
    background: rgb(var(--bg-rgb));
    border: 1px solid var(--edge);
    border-radius: 6px;
    padding: 4px;
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.5);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    color: var(--fg);
    padding: 5px 8px;
    border-radius: 4px;
    cursor: pointer;
    font: inherit;
    font-size-adjust: var(--font-ui-adj);
    white-space: nowrap;
  }
  /* An svg leaves the line box, so the wrapper has to center it; a glyph sat on the
     text baseline on its own. The size lives on the component, not here. */
  .mi {
    display: flex;
    align-items: center;
    flex: 0 0 auto;
    color: var(--muted);
  }
  .item:hover .mi {
    color: var(--fg);
  }
  .item:hover {
    background: var(--hover);
  }
  .controls {
    display: flex;
    align-items: stretch;
    height: 100%;
  }
  .ctl {
    width: 30px;
    display: grid;
    place-items: center;
    border: none;
    background: transparent;
    color: var(--fg);
    cursor: pointer;
    transition: background 0.12s;
  }
  .ctl:hover {
    color: var(--fg);
    background: var(--hover);
  }
  .ctl.close:hover {
    color: #fff;
    background: var(--red, #e81123);
  }
  main {
    flex: 1 1 auto;
    /* Never scroll: the list is auto-fitted to whole rows (see fit() in script). */
    overflow: hidden;
    padding: 2px 0;
    /* Clip the last row into the app's rounded bottom corners. */
    border-bottom-left-radius: 8px;
    border-bottom-right-radius: 8px;
  }
  .msg {
    padding: 12px;
    color: var(--muted);
    text-align: center;
  }
  .err {
    color: var(--red);
    white-space: pre-wrap;
    text-align: left;
    font-family: var(--font-mono);
    font-size: calc(1em * var(--size-mono) / var(--size-ui));
    font-size-adjust: var(--font-mono-adj);
  }
</style>
