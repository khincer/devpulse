import { useId } from "react";
import { useQuery } from "@tanstack/react-query";
import { desktop } from "../desktop";
import type { ProjectTask } from "../desktop";
import { ErrorNotice } from "../ui";
import { planKey } from "./ProjectPlan";

function localDate(date: Date) {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

const dueDay = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });

function OpenTasks({ tasks }: { tasks: ProjectTask[] }) {
  const now = new Date();
  const today = localDate(now);
  const open = tasks.filter((task) => task.input.status !== "done");
  const overdue = open.filter((task) => task.input.due_date && task.input.due_date < today).length;
  const upcoming = open.filter((task) => task.input.due_date)
    .sort((a, b) => a.input.due_date!.localeCompare(b.input.due_date!)).slice(0, 3);
  const reminder = open.filter((task) => task.input.reminder && Date.parse(task.input.reminder.at) > now.getTime())
    .sort((a, b) => Date.parse(a.input.reminder!.at) - Date.parse(b.input.reminder!.at))[0];
  return (
    <>
      <p>
        {open.length ? `${open.length} open ${open.length === 1 ? "task" : "tasks"}` : "No open tasks"}
        {overdue ? <span className="warning-text"> · {overdue} overdue</span> : null}
      </p>
      {upcoming.length ? (
        <ul className="plan-upcoming">
          {upcoming.map(({ id, input }) => {
            const late = input.due_date! < today;
            return (
              <li key={id}>
                {input.title}
                <span className={late ? "warning-text" : undefined}>
                  {late ? "Overdue, " : "Due "}
                  <time dateTime={input.due_date!}>{dueDay.format(new Date(`${input.due_date}T00:00`))}</time>
                </span>
              </li>
            );
          })}
        </ul>
      ) : null}
      {reminder ? (
        <p>Next reminder: {reminder.input.title} · {new Date(reminder.input.reminder!.at).toLocaleString()}</p>
      ) : null}
    </>
  );
}

export function PlanningSummary({ projectId, onOpenPlan, onAddTask }: {
  projectId: string;
  onOpenPlan: () => void;
  onAddTask: () => void;
}) {
  const headingId = useId();
  const query = useQuery({ queryKey: planKey(projectId), queryFn: () => desktop.getProjectPlan(projectId) });
  return (
    <section className="panel" aria-labelledby={headingId}>
      <div className="panel-heading"><h2 id={headingId}>Project plan</h2></div>
      <div className="panel-body">
        {query.isPending ? <p role="status">Loading planning summary…</p> : null}
        <ErrorNotice error={query.error} />
        {query.isError ? (
          <button type="button" className="button secondary" onClick={() => void query.refetch()}>Retry plan</button>
        ) : null}
        {query.data?.tasks.length === 0 ? (
          <>
            <p>No tasks yet</p>
            <button type="button" className="button secondary" onClick={onAddTask}>Add a task</button>
          </>
        ) : query.data ? (
          <>
            <OpenTasks tasks={query.data.tasks} />
            <button type="button" className="button secondary" onClick={onOpenPlan}>Open plan</button>
          </>
        ) : null}
      </div>
    </section>
  );
}
