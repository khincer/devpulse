import type { ReminderInput } from "../bindings";
export function reminderChoices(local: string): ReminderInput[] {
  if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d$/.test(local))
    return [];
  const wall = Date.parse(local + ":00Z");
  if (!Number.isFinite(wall) || new Date(wall).toISOString().slice(0, 16) !== local)
    return [];
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const result: ReminderInput[] = [];
  for (let offset = -840;offset <= 840;offset++) {
    const date = new Date(wall - offset * 60000);
    if (-date.getTimezoneOffset() === offset && date.getFullYear() === Number(local.slice(0, 4)) && date.getMonth() + 1 === Number(local.slice(5, 7)) && date.getDate() === Number(local.slice(8, 10)) && date.getHours() === Number(local.slice(11, 13)) && date.getMinutes() === Number(local.slice(14, 16)))
      result.push({ at: local + `:00${offset >= 0 ? "+" : "-"}${String(Math.floor(Math.abs(offset) / 60)).padStart(2, "0")}:${String(Math.abs(offset) % 60).padStart(2, "0")}`, zone, offset_minutes: offset });
  }
  return result;
}
export function resolveLocalReminder(local: string, offsetMinutes: number): ReminderInput {
  const found = reminderChoices(local).find(value => value.offset_minutes === offsetMinutes);
  if (!found)
    throw new Error("Choose a valid local time and UTC offset.");
  return found;
}
export function localReminder(at: string): string {
  const date = new Date(at);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}
