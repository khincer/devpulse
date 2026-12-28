import { useState } from "react";

/** A selectable path with a copy button that reports what happened. */
export function CopyPath({ path }: { path: string }) {
  const [result, setResult] = useState<{ path: string; copied: boolean } | null>(null);

  async function copy() {
    setResult(null);
    try {
      await navigator.clipboard.writeText(path);
      setResult({ path, copied: true });
    } catch {
      setResult({ path, copied: false });
    }
  }

  return (
    <div className="copy-path">
      <span className="path" title={path}>{path}</span>
      <button type="button" className="text-button" onClick={() => void copy()}>Copy path</button>
      <span className="copy-result" role="status">
        {result?.path !== path ? "" : result.copied ? "Copied" : "Couldn't copy. Select the path instead."}
      </span>
    </div>
  );
}
