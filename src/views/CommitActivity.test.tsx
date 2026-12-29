import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { GitCommitActivity } from "../bindings";
import { CommitActivity, useCommitActivity } from "./CommitActivity";

afterEach(cleanup);

const utc = (date: string) => new Date(`${date}T00:00:00Z`);
const full = (date: string) => new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", year: "numeric", timeZone: "UTC" }).format(utc(date));
const plain = (date: string) => new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" }).format(utc(date));

/** 26 Sunday weeks ending Monday, December 28, 2026. */
function activity(counts: Record<string, number> = {}, missingThrough = ""): GitCommitActivity {
  return {
    days: Array.from({ length: 25 * 7 + 2 }, (_, index) => {
      const date = new Date(Date.UTC(2026, 6, 5 + index)).toISOString().slice(0, 10);
      return { date, commits: counts[date] ?? 0, complete: date > missingThrough };
    }),
  };
}

function Panel({ load }: { load: () => Promise<GitCommitActivity> }) {
  return <CommitActivity activity={useCommitActivity({ id: "project", root_path: "D:/repo", trusted: true }, load)} />;
}

function show(load: () => Promise<GitCommitActivity>) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>
    <Panel load={load} />
  </QueryClientProvider>);
  return userEvent.setup();
}

const cells = async () => within(await screen.findByRole("group", { name: /Commits per day/ })).getAllByRole("img");

it("shows one labeled cell per day and a numbered legend", async () => {
  show(async () => activity({ "2026-12-28": 3, "2026-12-27": 1, "2026-12-01": 12 }));
  const days = await cells();
  expect(days).toHaveLength(177);
  expect(days.at(-1)?.getAttribute("aria-label")).toBe(`${full("2026-12-28")}: 3 commits`);
  expect(days.at(-2)?.getAttribute("aria-label")).toBe(`${full("2026-12-27")}: 1 commit`);
  expect(days.at(-3)?.getAttribute("aria-label")).toBe(`${full("2026-12-26")}: No commits`);
  expect(screen.getByText("16 commits in 26 weeks, all authors")).toBeTruthy();
  expect(within(screen.getByRole("list", { name: "Commits per day by shade" })).getAllByRole("listitem")
    .map((item) => item.textContent)).toEqual(["0", "1–2", "3–5", "6–9", "10+"]);
});

it("shades each day by the range its legend label names", async () => {
  const counts = [1, 2, 3, 5, 6, 9, 10];
  show(async () => activity(Object.fromEntries(counts.map((count, index) => [`2026-12-${20 + index}`, count]))));
  const days = await cells();
  expect(days.slice(-9, -2).map((day) => day.dataset.level)).toEqual(["1", "1", "2", "2", "3", "3", "4"]);
});

it("moves between days with the arrow keys from a single tab stop", async () => {
  const user = show(async () => activity());
  const days = await cells();
  expect(days.filter((day) => day.tabIndex === 0)).toEqual([days.at(-1)]);
  days.at(-1)!.focus();
  await user.keyboard("{ArrowLeft}");
  expect(document.activeElement).toBe(days.at(-8));
  await user.keyboard("{ArrowUp}");
  expect(document.activeElement).toBe(days.at(-9));
  await user.keyboard("{Home}{ArrowLeft}");
  expect(document.activeElement).toBe(days[0]);
  await user.keyboard("{End}{ArrowDown}");
  expect(document.activeElement).toBe(days.at(-1));
  expect(days.filter((day) => day.tabIndex === 0)).toEqual([days.at(-1)]);
});

it("lists weekly totals as an alternative to the graph", async () => {
  const user = show(async () => activity({ "2026-12-28": 3, "2026-12-27": 1, "2026-12-20": 2 }));
  await cells();
  await user.click(screen.getByRole("button", { name: "View as table" }));
  const rows = within(screen.getByRole("table", { name: "Commits per week" })).getAllByRole("row");
  expect(rows).toHaveLength(27);
  expect(rows[1].textContent).toBe(`${plain("2026-12-27")}4`);
  expect(rows[2].textContent).toBe(`${plain("2026-12-20")}2`);
  expect(screen.queryByRole("group", { name: /Commits per day/ })).toBeNull();
  await user.click(screen.getByRole("button", { name: "View as graph" }));
  expect(await cells()).toHaveLength(177);
});

it("does not report missing history in a shallow clone as zero commits", async () => {
  const user = show(async () => activity({ "2026-12-20": 2, "2026-12-28": 1 }, "2026-12-20"));
  const label = (await cells()).map((day) => day.getAttribute("aria-label"));
  expect(label).toContain(`${full("2026-12-19")}: Unavailable in this shallow clone`);
  expect(label).toContain(`${full("2026-12-20")}: At least 2 commits`);
  expect(label).toContain(`${full("2026-12-21")}: No commits`);
  expect(screen.getByText("At least 3 commits in 26 weeks, all authors")).toBeTruthy();
  expect(screen.getByText(`This is a shallow clone. Commits through ${plain("2026-12-20")} may be missing.`)).toBeTruthy();
  expect(screen.getByRole("listitem", { name: "Unavailable" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "View as table" }));
  const rows = within(screen.getByRole("table")).getAllByRole("row").map((row) => row.textContent);
  expect(rows[1]).toBe(`${plain("2026-12-27")}1`);
  expect(rows[2]).toBe(`${plain("2026-12-20")}At least 2`);
  expect(rows[3]).toBe(`${plain("2026-12-13")}Unavailable`);
});

it("shows an error instead of an empty graph when the read fails", async () => {
  const load = vi.fn().mockRejectedValueOnce(new Error("Git status timed out.")).mockResolvedValue(activity());
  const user = show(load);
  expect((await screen.findByRole("alert")).textContent).toBe("Git status timed out.");
  expect(screen.getByText("Commit counts could not be loaded.")).toBeTruthy();
  expect(screen.queryByRole("group", { name: /Commits per day/ })).toBeNull();
  expect(screen.queryByText(/commits in 26 weeks/)).toBeNull();
  expect(screen.queryByRole("button", { name: "View as table" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Retry" }));
  expect(await cells()).toHaveLength(177);
  expect(screen.queryByRole("alert")).toBeNull();
});
