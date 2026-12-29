import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { DueDate } from "./DueDate";

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 11, 28, 23, 30));
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function show(value: string, done = false) {
  const { container } = render(<DueDate value={value} done={done} />);
  return container.firstElementChild!;
}
const format = (value: string, options: Intl.DateTimeFormatOptions) =>
  new Intl.DateTimeFormat(undefined, options).format(new Date(`${value}T00:00`));

it("names the day and keeps the exact date for assistive technology", () => {
  const due = show("2027-01-04");
  expect(due.textContent).toBe(`Due ${format("2027-01-04", { month: "short", day: "numeric" })}`);
  expect(due.querySelector("time")!.dateTime).toBe("2027-01-04");
  expect(due.className).toBe("");
});

it("marks a task overdue from the day after its local due date", () => {
  expect(show("2026-12-28").textContent).toMatch(/^Due /);
  const late = show("2026-12-27");
  expect(late.textContent).toMatch(/^Overdue, /);
  expect(late.className).toBe("warning-text");
});

it("never calls a finished task overdue", () => {
  expect(show("2026-12-20", true).textContent).toMatch(/^Due /);
});

it("shows a date it cannot read as saved instead of failing", () => {
  expect(show("2026-13-45").textContent).toContain("2026-13-45");
});

it("adds the year when the day alone could be read as the wrong one", () => {
  for (const value of ["2027-12-30", "2025-12-30"]) expect(show(value).textContent).toContain(value.slice(0, 4));
});
