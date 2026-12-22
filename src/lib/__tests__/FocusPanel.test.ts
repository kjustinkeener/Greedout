import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, waitFor } from "@testing-library/svelte";
import type { Session, Limits } from "../../types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => "codex") }));
import { invoke } from "@tauri-apps/api/core";
import FocusPanel from "../FocusPanel.svelte";

describe("focus panel limits", () => {
  it("keeps Codex dials mounted when a session snapshot is replaced", async () => {
    vi.mocked(invoke).mockClear();
    const session: Session = {
      id: "codex-1", project: "Project", projectPath: "C:/Project", projectRoot: "C:/Project",
      subPath: "", title: "Chat", subtitle: "", ctx: 1000, target: 200000, limit: 400000,
      model: "GPT", modelVersion: "", pct: 0.005, live: true, mtime: 1, sizeBytes: 100,
      costUsd: 1, focused: true,
    };
    const window = { pct: 0.24, cost: 0, budget: 0, elapsed: 0.5, resetsAt: null };
    const codexLimits: Limits = { fiveHour: { ...window, pct: null }, weekly: window };
    const props = { session, samples: [], codexLimits, onRename: vi.fn(), onOpenSession: vi.fn(), onOpenProject: vi.fn() };
    const view = render(FocusPanel, { props });
    await waitFor(() => expect(view.container.querySelector('[aria-label="7d"]')).toBeTruthy());
    expect(view.container.querySelector('[aria-label="5h"]')).toBeNull();
    expect(view.container.querySelector('[aria-label="1mo"]')).toBeNull();
    const dial = view.container.querySelector('[aria-label="7d"]');
    await view.rerender({ ...props, session: { ...session, costUsd: 2 } });
    expect(view.container.querySelector('[aria-label="7d"]')).toBe(dial);
    expect(invoke).toHaveBeenCalledTimes(1);
    await view.rerender({ ...props, codexLimits: { fiveHour: window, weekly: window } });
    expect(view.container.querySelector('[aria-label="5h"]')).toBeTruthy();
  });

  it("shows all three plan dials for an OpenCode session", async () => {
    vi.mocked(invoke).mockClear();
    vi.mocked(invoke).mockResolvedValueOnce("opencode");
    const session: Session = {
      id: "opencode-ses_1", project: "Project", projectPath: "C:/Project", projectRoot: "C:/Project",
      subPath: "", title: "Chat", subtitle: "", ctx: 1000, target: 200000, limit: 400000,
      model: "DeepSeek", modelVersion: "", pct: 0.005, live: true, mtime: 1, sizeBytes: 100,
      costUsd: 1, focused: true,
    };
    const fiveHour = { pct: 0.03, cost: 0, budget: 0, elapsed: 0.5, resetsAt: null };
    const weekly = { pct: 0.01, cost: 0, budget: 0, elapsed: 0.25, resetsAt: null };
    const monthly = { pct: 0.12, cost: 0, budget: 0, elapsed: 0.02, resetsAt: null };
    const opencodeLimits: Limits = { fiveHour, weekly, monthly };
    const view = render(FocusPanel, {
      props: { session, samples: [], opencodeLimits, onRename: vi.fn(), onOpenSession: vi.fn(), onOpenProject: vi.fn() },
    });
    await waitFor(() => expect(view.container.querySelector('[aria-label="5h"]')).toBeTruthy());
    expect(view.container.querySelector('[aria-label="7d"]')).toBeTruthy();
    expect(view.container.querySelector('[aria-label="1mo"]')).toBeTruthy();
    expect(view.container.querySelector('[aria-label="5h"]')?.textContent).toContain("3%");
    expect(view.container.querySelector('[aria-label="7d"]')?.textContent).toContain("1%");
    expect(view.container.querySelector('[aria-label="1mo"]')?.textContent).toContain("12%");
    await fireEvent.mouseEnter(view.container.querySelector('[aria-label="5h"]')!);
    const pair = view.container.querySelector(".val.pair")?.textContent ?? "";
    expect(pair).toContain("3.0%");
    expect(pair).toContain("50%");
  });
});
