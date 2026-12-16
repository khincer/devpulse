import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { ProjectSnapshot } from "../desktop";
import { SnapshotTrack } from "./SnapshotTrack";

afterEach(cleanup);

const snapshot = (id: string, minutesAgo: number, git: Partial<ProjectSnapshot["git"]> = {}): ProjectSnapshot => ({
  id,
  project_id: "project",
  captured_at: new Date(Date.UTC(2026, 11, 15, 18, 0) - minutesAgo * 60_000).toISOString(),
  git: {
    branch: "main", head: "abc1234", upstream: "origin/main", staged: 0, unstaged: 0, untracked: 0,
    conflicted: 0, ahead: 0, behind: 0, divergence_known: true, ...git,
  },
} as ProjectSnapshot);

// Newest first, as the app stores them.
const history = [
  snapshot("s3", 0),
  snapshot("s2", 60, { staged: 3, unstaged: 2, untracked: 1 }),
  snapshot("s1", 120, { unstaged: 12 }),
];

const group = () => screen.getByRole("group", { name: "Snapshot history, oldest to newest" });
const bars = () => within(group()).getAllByRole("button");

it("draws one button per snapshot, oldest on the left and the latest last", () => {
  render(<SnapshotTrack snapshots={history} selectedId="s3" onSelect={vi.fn()} />);
  expect(bars()).toHaveLength(3);
  expect(bars()[0].getAttribute("aria-label")).toContain("12 changed files");
  expect(bars()[1].getAttribute("aria-label")).toContain("6 changed files");
  expect(bars()[2].getAttribute("aria-label")).toMatch(/Clean.*latest/);
});

it("marks the viewed snapshot as pressed and reports clicks", async () => {
  const onSelect = vi.fn();
  const user = userEvent.setup();
  render(<SnapshotTrack snapshots={history} selectedId="s2" onSelect={onSelect} />);
  expect(bars()[1].getAttribute("aria-pressed")).toBe("true");
  expect(bars()[0].getAttribute("aria-pressed")).toBe("false");
  await user.click(bars()[0]);
  expect(onSelect).toHaveBeenCalledWith("s1");
});

it("shows only the 36 newest snapshots", () => {
  const many = Array.from({ length: 40 }, (_, index) => snapshot(`n${index}`, index));
  render(<SnapshotTrack snapshots={many} selectedId="n0" onSelect={vi.fn()} />);
  expect(bars()).toHaveLength(36);
  expect(bars()[35].getAttribute("aria-label")).toContain("latest");
  expect(bars()[0].getAttribute("aria-label")).not.toContain("latest");
});

it("pads a short history with empty slots that are not interactive", () => {
  const { container } = render(<SnapshotTrack snapshots={history} selectedId="s3" onSelect={vi.fn()} />);
  const empty = container.querySelectorAll(".snapshot-track-empty");
  expect(empty).toHaveLength(33);
  expect(empty[0].getAttribute("aria-hidden")).toBe("true");
});

it("keeps only the viewed bar in the tab order and moves focus with the arrow keys", async () => {
  const user = userEvent.setup();
  render(<SnapshotTrack snapshots={history} selectedId="s2" onSelect={vi.fn()} />);
  expect(bars().map((bar) => bar.getAttribute("tabindex"))).toEqual(["-1", "0", "-1"]);
  bars()[1].focus();
  await user.keyboard("{ArrowLeft}");
  expect(document.activeElement).toBe(bars()[0]);
  await user.keyboard("{ArrowLeft}");
  expect(document.activeElement).toBe(bars()[0]);
  await user.keyboard("{End}");
  expect(document.activeElement).toBe(bars()[2]);
  await user.keyboard("{Home}");
  expect(document.activeElement).toBe(bars()[0]);
});

it("activates the focused bar with Enter", async () => {
  const onSelect = vi.fn();
  const user = userEvent.setup();
  render(<SnapshotTrack snapshots={history} selectedId="s3" onSelect={onSelect} />);
  bars()[0].focus();
  await user.keyboard("{Enter}");
  expect(onSelect).toHaveBeenCalledWith("s1");
});

it("carries a tooltip with the counts, hidden from assistive tech because the label already says it", () => {
  const { container } = render(<SnapshotTrack snapshots={history} selectedId="s3" onSelect={vi.fn()} />);
  const tips = [...container.querySelectorAll(".snapshot-tip")];
  expect(tips).toHaveLength(3);
  expect(tips[1].textContent).toContain("3 staged · 2 unstaged · 1 untracked");
  expect(tips[2].textContent).toContain("Clean working tree");
  expect(tips[2].textContent).toContain("latest");
  expect(tips.every((tip) => tip.getAttribute("aria-hidden") === "true")).toBe(true);
});

it("scales bar height to the busiest snapshot and never lets a clean one vanish", () => {
  render(<SnapshotTrack snapshots={history} selectedId="s3" onSelect={vi.fn()} />);
  const height = (bar: HTMLElement) => parseInt(bar.style.height, 10);
  expect(height(bars()[0])).toBeGreaterThan(height(bars()[1]));
  expect(height(bars()[1])).toBeGreaterThan(height(bars()[2]));
  expect(height(bars()[2])).toBeGreaterThanOrEqual(6);
});

it("explains what the bars mean", () => {
  render(<SnapshotTrack snapshots={history} selectedId="s3" onSelect={vi.fn()} />);
  expect(screen.getByText(/Each bar is one saved snapshot/)).toBeTruthy();
  expect(screen.getByText("Viewing")).toBeTruthy();
  expect(screen.getByText("Latest")).toBeTruthy();
});
