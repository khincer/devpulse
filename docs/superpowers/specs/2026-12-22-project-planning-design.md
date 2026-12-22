# Project planning design

Status: approved in chat; core phase implemented. Windows notifications remain deferred.

## Intent and scope

Add local per-project tasks, task reminders, and linked roadmap milestones. Native coding sessions are the next phase. Do not touch Tsukuru, add MCP tools/content, create real example tasks, enable Windows startup, commit, or create a branch as part of this work.

Use project UUIDs, not folder paths. Existing SQLite application data, migration runner, typed desktop commands and React query patterns remain the foundation. Local planning edits do not require folder trust and never execute project tools.

## Product behavior

Tasks have title, details, status (`todo`, `in_progress`, `blocked`, `done`), optional date-only due date, optional milestone, and one optional reminder. Milestones have title, optional target date, manual state (`planned`, `in_progress`, `done`), and integer position. Progress is a linked-task done/total count; never auto-complete milestones. Removing a milestone unlinks tasks rather than deleting them.

Implementation defaults: title trimmed and required, at most 200 Unicode scalars; details at most 8,000 scalars; dates are validated `YYYY-MM-DD` in years 0001–9999. IDs are UUID strings. Revisions are positive signed 32-bit integers; updates/deletes require the expected revision and reject stale changes without overwriting. Server assigns IDs, timestamps and revisions. Task and milestone order is deterministic (milestone position/id; task created_at/id). No arbitrary user-supplied SQL sorting.

Reminders are independent of due dates: setting a date never silently schedules an alert. Scheduling accepts an RFC3339 instant with explicit offset, a display time-zone identifier (1–100 characters), and offset minutes (-840 through 840). Store canonical UTC plus entered zone/offset for display, not future floating-local rescheduling. The first UI uses local datetime input plus an explicit resolved offset/instant preview. Reject invalid/nonexistent local times by round-trip validation; for repeated DST times require an explicit offset choice. No new time-zone library is required for resolving the device's current zone; arbitrary-zone scheduling is deferred. Backend validates instant/offset consistency but treats the zone as bounded display metadata, not authoritative time-zone rules.

Due reminder occurrences enter a durable global inbox. Dismiss acknowledges an occurrence. Snooze acknowledges that occurrence and schedules a new revision/occurrence. Completing/deleting a task cancels its pending reminder; reopening does not resurrect it. Changing/canceling the schedule supersedes previous occurrences and makes old actions stale. Task details are plain text; no HTML interpretation.

## UI

Add a project Plan tab with Tasks and Roadmap subviews. Tasks support create/edit/delete, status filtering, dates, milestone association and reminder controls. Roadmap supports create/edit/delete, position changes and linked-task progress. Overview displays a small upcoming/overdue summary linking into Plan. A global Reminders view shows occurrences across projects with dismiss/snooze and links back to their task. All forms retain drafts on errors, show save-in-progress, prevent duplicate submissions, restore focus, and reset safely on project changes. Empty/loading/error/retry states are explicit.

## Reminder delivery contract

The initial implementation ships the durable in-app inbox. Closing the window hides to tray and the desktop dispatcher continues. Explicit Quit/process termination stops processing; next launch catches up. Sleep/off periods do not wake the PC; resume/launch reconciles all persisted due times. Clock jumps forward catch up; backward jumps never repeat an occurrence. Time-zone/DST changes do not alter saved instants. Missed reminders remain in the inbox, consolidated rather than generating a burst of historical alerts.

Optional Windows notifications are a final separately gated increment, not a prerequisite for the inbox. Do not add a plugin until compatible dependency/current documentation and installed Windows behavior are checked and delivery choice confirmed. No guarantee of timely notifications after Quit, no service or OS scheduled tasks. Permission denial leaves the inbox working. A successful OS send does not prove the user saw it.

One backend dispatcher transactionally inserts each `(task_id, reminder_revision)` occurrence once, then emits a UI invalidation event after commit. A later OS adapter would claim attempts durably before sending, recheck schedule/cancellation, and not retry ambiguous sends after crash (at-most-once automatic attempts, not exactly-once delivery). Dismiss/snooze compete transactionally so two clicks cannot win. Dispatcher queries UTC wall-clock deadlines; existing monotonic periodic Scheduler is not reminder truth.

## Persistence and identity lifecycle

New migration `0008_project_planning.sql`: `project_tasks`, `project_milestones`, `task_reminders`, `reminder_occurrences`. The implementation uses typed JSON payloads alongside relational identities, revisions, project indexes, and indexed UTC deadlines. Task/milestone same-project membership is enforced through a composite foreign key; deleting a milestone explicitly unlinks tasks in a transaction. Foreign keys cascade from projects/tasks. Occurrences store a task-title snapshot, scheduled UTC, processed UTC and acknowledgment; actionability depends on the current reminder revision. Status and milestone ordering are evaluated from the typed payloads rather than duplicated indexed columns; revisit that choice if project sizes make it necessary.

Relocation preserves all planning rows by project UUID and does not gate local reminders on trust. Missing folders do not erase data. No new project-removal API is required for this increment; existing/future physical project deletion cascades, and a future archive action must suppress reminders. Do not silently reattach data when registering a new UUID for the same path.

## Alternatives and exclusions

Prefer normalized SQLite tables and durable occurrences over localStorage or repository files: consistent cross-window/restart behavior without writing into project folders. Prefer task-attached reminders over standalone records to avoid duplicate lifecycles. Keep native notification delivery separate from the inbox to avoid blocking core work on installer verification.

Exclude standalone/recurring reminders, external calendars/issues, cloud sync, Gantt/dependency scheduling, native sessions and all Tsukuru changes. The example blocker is illustrative only; never seed it as live data.

## Verification and unresolved gate

Tests must prove migration of an existing database, isolation, bounds, revisions, linkage, restart persistence, relocation, durable missed reminders, clock changes, duplicate processing, concurrent dismiss/snooze/completion, accessible forms and generated IPC/ACL coverage. Full frontend/Rust suites and existing CI checks remain required. Installed-app notification verification remains outstanding before optional Windows delivery; no plugin or delivery claim is implied by this design.
