import { useId } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ErrorNotice } from "./ui";

type StartupState = { available: boolean; enabled: boolean };

type StartupSettingProps = {
  getState: () => Promise<StartupState>;
  setEnabled: (enabled: boolean) => Promise<StartupState>;
};

const startupKey = ["windows-startup"] as const;

export function StartupSetting({ getState, setEnabled }: StartupSettingProps) {
  const client = useQueryClient();
  const heading = useId();
  const description = useId();
  const startup = useQuery({ queryKey: startupKey, queryFn: getState, retry: false });
  const update = useMutation({
    mutationFn: (enabled: boolean) => setEnabled(enabled),
    onMutate: () => client.cancelQueries({ queryKey: startupKey }),
    onSuccess: (state) => client.setQueryData(startupKey, state),
  });

  return (
    <section className="setting" aria-labelledby={heading}>
      <h2 id={heading}>Windows startup</h2>
      <div className="setting-body">
        <label className="setting-check">
          <input
            type="checkbox"
            aria-describedby={description}
            aria-disabled={update.isPending || undefined}
            checked={startup.data?.enabled ?? false}
            disabled={!startup.data?.available || startup.isError}
            onChange={(event) => {
              if (!update.isPending) update.mutate(event.target.checked);
            }}
          />
          <span>Start with Windows</span>
        </label>
        <p id={description}>
          {startup.isPending ? "Checking startup settings…"
            : startup.isError ? "Startup settings are unavailable."
            : startup.data?.available ? "Open in the tray when you sign in."
            : "Available in the installed Windows app."}
        </p>
        <ErrorNotice error={startup.error ?? update.error} />
      </div>
    </section>
  );
}
