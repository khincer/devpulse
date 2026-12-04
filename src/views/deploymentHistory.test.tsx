import { afterEach, expect, it, vi } from "vitest";
import type { DeploymentRecord } from "../desktop";
import { localDayKey, pageDeployments, shiftLocalDay } from "./deploymentHistory";

function record(external_id: string, at: Date, provider: DeploymentRecord["provider"] = "gh"): DeploymentRecord {
  return {
    external_id, provider, occurred_at: at.toISOString(), title: external_id,
    state: "success", environment: null, revision: null, url: null,
  };
}

afterEach(() => vi.unstubAllEnvs());

it("pages only provider deployments on the selected local day", () => {
  const day = "2026-11-28";
  const midnight = new Date(2026, 10, 28);
  const noon = new Date(2026, 10, 28, 12);
  const deployments = Array.from({ length: 24 }, (_, index) =>
    record(`deployment:${String(index + 1).padStart(2, "0")}`, noon));
  const vercel = record("vercel-1", noon, "vercel");
  const oldest = record("deployment:oldest", midnight);
  const records = [
    oldest, vercel, record("run:1", noon), ...deployments.slice().reverse(),
    record("deployment:previous", new Date(midnight.getTime() - 1)),
    record("deployment:future", new Date(2026, 10, 29)),
  ];
  expect(pageDeployments(records, day, () => true, -1)).toEqual({
    rows: [...deployments, vercel], page: 0, pageCount: 2,
  });
  expect(pageDeployments(records, day, () => true, 20)).toEqual({
    rows: [oldest], page: 1, pageCount: 2,
  });
  expect(pageDeployments(records, day, ({ provider }) => provider === "gh", 1)).toEqual({
    rows: [...deployments, oldest], page: 0, pageCount: 1,
  });
  expect(pageDeployments(records, shiftLocalDay(day, 2), () => true, 3)).toEqual({
    rows: [], page: 0, pageCount: 0,
  });
});

it.each([
  ["2026-03-08", "2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z", "2026-03-09"],
  ["2026-11-01", "2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z", "2026-11-02"],
])("keeps the selected day across DST on %s", (day, open, close, nextDay) => {
  vi.stubEnv("TZ", "America/New_York");
  const start = new Date(open);
  const end = new Date(close);
  const final = new Date(end.getTime() - 1);
  expect(localDayKey(start)).toBe(day);
  expect(localDayKey(final)).toBe(day);
  expect(shiftLocalDay(day, 1)).toBe(nextDay);
  expect(localDayKey(end)).toBe(nextDay);
  const firstDeployment = record("deployment:start", start);
  const lastDeployment = record("deployment:final", final);
  const records = [
    record("deployment:before", new Date(start.getTime() - 1)),
    firstDeployment, lastDeployment, record("deployment:next", end),
  ];
  expect(pageDeployments(records, day, () => true, 0).rows).toEqual([lastDeployment, firstDeployment]);
});
