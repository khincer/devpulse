export type GitLaneRow = {
  id: string;
  parents: readonly string[];
  lane: number;
  incoming: number[];
  outgoing: { from: number; to: number }[];
  shallow: boolean;
};

type CommitLinks = { id: string; parents: readonly string[]; shallow?: boolean };

export function buildGitLanes(commits: readonly CommitLinks[]): GitLaneRow[] {
  const active: (string | undefined)[] = [];

  function reserve(id: string, preferred?: number): number {
    const existing = active.indexOf(id);
    if (existing >= 0) return existing;
    const gap = active.indexOf(undefined);
    const lane = preferred !== undefined && active[preferred] === undefined
      ? preferred
      : gap === -1 ? active.length : gap;
    active[lane] = id;
    return lane;
  }

  return commits.map((commit) => {
    const incoming = active.flatMap((id, lane) => id === undefined ? [] : [lane]);
    const lane = reserve(commit.id);
    active[lane] = undefined;

    const outgoing = incoming
      .filter((other) => other !== lane)
      .map((other) => ({ from: other, to: other }));
    if (!commit.shallow) {
      for (const parent of new Set(commit.parents)) {
        outgoing.push({
          from: lane,
          to: reserve(parent, parent === commit.parents[0] ? lane : undefined),
        });
      }
    }
    return { id: commit.id, parents: commit.parents, lane, incoming, outgoing, shallow: !!commit.shallow };
  });
}
