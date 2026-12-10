import { describe, expect, it } from "vitest";
import { buildGitLanes } from "./gitLanes";

describe("buildGitLanes", () => {
  it("keeps both merge parents and preserves prior rows when more history loads", () => {
    const commits = [
      { id: "merge", parents: ["main", "topic"] },
      { id: "main", parents: ["base"] },
      { id: "topic", parents: ["base"] },
      { id: "base", parents: [] },
    ];
    const page = buildGitLanes(commits.slice(0, 2));
    const rows = buildGitLanes(commits);
    expect(rows.slice(0, 2)).toEqual(page);
    expect(rows[0].parents).toEqual(["main", "topic"]);
    expect(rows[0].outgoing).toHaveLength(2);
    expect(rows[1].lane).not.toBe(rows[2].lane);
    expect(rows[3].incoming).toContain(rows[3].lane);
  });
});
