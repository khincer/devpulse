type SymbolName = "settings" | "pulse" | "add" | "folder" | "snapshot" | "environment" | "toolchain" | "refresh" | "lock" | "branch" | "clock" | "deployment" | "search" | "plug" | "menu" | "close" | "check" | "alert";

const paths: Record<SymbolName, React.ReactNode> = {
  settings: <><circle cx="12" cy="12" r="3" /><path d="M12 3v2.5m0 13V21M3 12h2.5m13 0H21M5.6 5.6l1.8 1.8m9.2 9.2 1.8 1.8m0-12.8-1.8 1.8m-9.2 9.2-1.8 1.8" /></>,
  pulse: <path d="M2 12h5l2.5-6 4 12 2.5-6H22" />,
  add: <path d="M12 5v14m-7-7h14" />,
  folder: <path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />,
  snapshot: <><rect x="3.5" y="5" width="17" height="14" rx="2" /><path d="M7 14h3l2-4 2 4h3" /></>,
  environment: <path d="m8 6-5 6 5 6m8-12 5 6-5 6m-3-14-2 16" />,
  toolchain: <path d="m3 7 4.5 5L3 17m9 0h8" />,
  refresh: <path d="M20 10a8 8 0 1 0-1.5 7m1.5-13v6h-6" />,
  lock: <><rect x="5" y="10" width="14" height="10" rx="2" /><path d="M8 10V7a4 4 0 0 1 8 0v3m-4 4v2" /></>,
  branch: <><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /><circle cx="18" cy="5" r="2" /><path d="M6 7v10m12-10c0 5-3 5-6 5H6" /></>,
  clock: <><circle cx="12" cy="12" r="8" /><path d="M12 8v4l3 2" /></>,
  deployment: <><path d="M6 7v10m5-12h9m-9 7h9m-9 7h9" /><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /></>,
  search: <><circle cx="11" cy="11" r="6.5" /><path d="m20 20-4.2-4.2" /></>,
  check: <path d="m5 12.5 4.5 4.5L19 7.5" />,
  alert: <path d="M12 4 2.8 19.5h18.4zM12 10v4m0 2.8v.2" />,
  menu: <path d="M4 7h16M4 12h16M4 17h16" />,
  close: <path d="m6 6 12 12M18 6 6 18" />,
  plug: <path d="M9 3v5m6-5v5M6 8h12v3a6 6 0 0 1-12 0zm6 9v4" />,
};

export function Icon({ name, size = 18 }: { name: SymbolName; size?: number }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" width={size} height={size}
      fill="none" stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">
      {paths[name]}
    </svg>
  );
}

export function ErrorNotice({ error }: { error: Error | null }) {
  return error ? <p className="notice error" role="alert">{error.message}</p> : null;
}

export type SummaryTile = { label: string; value: number; tone?: "ok" | "warn" | "bad" | "info" };

/** Row of headline counts. Zeros recede so non-zero values stand out. */
export function SummaryTiles({ label, tiles }: { label: string; tiles: SummaryTile[] }) {
  return (
    <dl className="summary-tiles" aria-label={label}>
      {tiles.map((tile) => (
        <div key={tile.label} data-tone={tile.value > 0 ? tile.tone : undefined} data-zero={tile.value === 0 || undefined}>
          <dd>{tile.value}</dd>
          <dt>{tile.label}</dt>
        </div>
      ))}
    </dl>
  );
}

export function displayPath(path: string) {
  const prefix = "\\\\?\\";
  if (!path.startsWith(prefix)) return path;
  const remainder = path.slice(prefix.length);
  if (remainder.slice(0, 4).toUpperCase() === "UNC\\") return "\\\\" + remainder.slice(4);
  return /^[a-z]:\\/i.test(remainder) ? remainder : path;
}

export function SignalTrack({ history }: { history: number[] }) {
  const slots = 36;
  const visible = history.slice(0, slots).reverse();
  return (
    <div className="signal-track" aria-hidden="true">
      {Array.from({ length: slots }, (_, index) => {
        const level = visible[index - slots + visible.length];
        const density = level === undefined ? undefined : Math.min(5, Math.ceil(level / 3));
        return <span data-density={density} key={index} />;
      })}
    </div>
  );
}
