import type { ReactElement } from "react";
import type { DeployProvider } from "../desktop";
import { Icon } from "../ui";

/** Simplified brand glyphs. They inherit `currentColor`, so they follow the surrounding state. */
const glyphs = {
  gh: <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />,
  vercel: <path d="M8 2l7 12H1z" />,
  railway: <path d="M2 3h12v2H2zM2 7h12v2H2zM2 11h8v2H2z" />,
  aws: <text x="8" y="11.5" fontSize="8.5" fontWeight="700" textAnchor="middle" fontFamily="Segoe UI, sans-serif">aws</text>,
  git: <path d="M15.7 7.3 8.7.3a1 1 0 0 0-1.4 0L5.8 1.8l1.8 1.8a1.2 1.2 0 0 1 1.5 1.5l1.8 1.8a1.2 1.2 0 1 1-.7.7L8.5 5.9v4.4a1.2 1.2 0 1 1-1-.1V5.8a1.2 1.2 0 0 1-.6-1.6L5.1 2.4.3 7.3a1 1 0 0 0 0 1.4l7 7a1 1 0 0 0 1.4 0l7-7a1 1 0 0 0 0-1.4z" />,
  terraform: <path d="M1 1.5l4.3 2.5v5L1 6.5zM6 4l4.3 2.5v5L6 9zM6 10l4.3 2.5V15L6 12.5zM11 6.5 15 4.2v5L11 11.5z" />,
  docker: <path d="M1 7h2v2H1zm3 0h2v2H4zm3 0h2v2H7zm3 0h2v2h-2zM4 4h2v2H4zm3 0h2v2H7zm0-3h2v2H7zM.5 10h13.6c.4-1 .5-2 .2-2.6-.6.2-1.3.1-1.7-.4-.4-.5-.5-1.2-.3-1.8-1 .3-1.6 1-1.8 1.7H0c0 2.5 1 4.6 3.4 5.2 3 .7 5.7-.4 7.1-2.7z" />,
  codex: <path d="M8 1l1.6 4.4L14 7l-4.4 1.6L8 13 6.4 8.6 2 7l4.4-1.6zM13 11l.7 1.8 1.8.7-1.8.7L13 16l-.7-1.8-1.8-.7 1.8-.7z" />,
} satisfies Record<string, ReactElement>;

export type BrandName = keyof typeof glyphs;

const isBrand = (name: string): name is BrandName => Object.hasOwn(glyphs, name);

function Glyph({ brand, size }: { brand: BrandName; size: number }) {
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} fill="currentColor" aria-hidden="true" focusable="false" data-icon={brand}>
      {glyphs[brand]}
    </svg>
  );
}

export function ProviderIcon({ provider }: { provider: DeployProvider }) {
  return <Glyph brand={provider} size={18} />;
}

/** Brand glyph for a known tool or agent, or the generic terminal icon for anything else. */
export function ToolIcon({ name, size = 20 }: { name: string; size?: number }) {
  if (isBrand(name)) return <Glyph brand={name} size={size} />;
  return <span data-icon="generic" style={{ display: "inline-flex" }}><Icon name="toolchain" size={size} /></span>;
}
