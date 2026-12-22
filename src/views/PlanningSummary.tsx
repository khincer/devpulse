import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import { ErrorNotice } from "../ui";
import { planKey } from "./ProjectPlan";
export function PlanningSummary({ projectId, onOpenPlan }: {
  projectId: string;
  onOpenPlan: () => void;
}) {
  const query = useQuery({ queryKey: planKey(projectId), queryFn: () => desktop.getProjectPlan(projectId) });
  const today = new Date();
  const date = `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(2, "0")}-${String(today.getDate()).padStart(2, "0")}`;
  const open = (query.data?.tasks ?? []).filter(t => t.input.status !== "done");
  const upcoming = open.filter(t => t.input.due_date).sort((a, b) => a.input.due_date!.localeCompare(b.input.due_date!));
  return <section className="panel">
    <h2>Project plan</h2>
    <ErrorNotice error={query.error} />
    {query.isPending ? <p role="status">Loading planning summary…</p> : null}{query.isError ? <button onClick={() => void query.refetch()}>Retry plan</button> : null}{query.data ? <>
      <p>{open.length} open tasks · {open.filter(t => t.input.due_date && t.input.due_date < date).length} overdue</p>{upcoming.length ? <ul>{upcoming.slice(0, 3).map(t => <li key={t.id}>{t.input.title} · {t.input.due_date}</li>)}</ul> : <p>No upcoming tasks.</p>}{open.filter(t => t.input.reminder && Date.parse(t.input.reminder.at) > today.getTime()).sort((a, b) => Date.parse(a.input.reminder!.at) - Date.parse(b.input.reminder!.at)).slice(0, 1).map(t => <p key={t.id}>Next reminder: {t.input.title} · {new Date(t.input.reminder!.at).toLocaleString()}</p>)}</> : null}
    <button className="button secondary" onClick={onOpenPlan}>Open plan</button>
  </section>;
}
