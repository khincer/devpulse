# Devpulse visual style

## Reference

The direction comes from a dark desktop workspace screenshot supplied with the frontend rebuild: an inset sidebar beside one large, quiet canvas, a focal panel above compact data, fine outlines, and very little color. `docs/mockups/frontend-rebuild.html` shows the intended layout of each view, and `docs/superpowers/plans/2026-12-28-frontend-rebuild.md` lists the order of work. Views outside the shell keep their earlier layout until their step in that plan.

Apply only the visual language. Do not import the reference's numbers, names, dotted texture, floating badge, or window controls.

## Color

Tokens are defined in `:root` in `src/styles.css`. Use a token for every status color, border, and tint.

| Role | Token | Value |
| --- | --- | --- |
| Frame around the sidebar and canvas | `--frame` | `#0c0c0d` |
| Canvas, sidebar, and areas inset in a panel | `--workspace`, `--surface-low` | `#141416` |
| Panel | `--surface` | `#1d1d20` |
| Selected / pressed | `--surface-high` / `--surface-pressed` | `#2a2a2e` / `#36363b` |
| Decorative divider | `--line` | `#303034` |
| Control border | `--control-line` | `#85858e` |
| Primary / supporting text | `--text` / `--muted` | `#f4f4f5` / `#b0b0b8` |
| Actions, links, focus, viewed snapshot | `--accent`, `--accent-ink` | `#8fc4ff`, `#081321` |
| Task status: to do | `--slate`, `--slate-line`, `--slate-tint` | `#bcc7d6`, `#465266`, `#262c35` |
| Task status: in progress / blocked / done | `--accent` / `--modified` / `--ok`, each with its line and tint | `#8fc4ff` / `#ebbc7d` / `#92d7a3` |
| Healthy / warning / error | `--ok` / `--warning` / `--bad` | `#92d7a3` / `#f5bca6` / `#f5a0a0` |

- Adjacent surfaces differ only slightly, so outlines define panel edges. `--line` is never the only boundary of a control.
- Selection is neutral gray and also uses weight, an outline, or an underline. Blue never means healthy.
- The **In progress** task chip is the one blue status. The chip is tinted, outlined, and always spells out its status.
- No state relies on color alone. No gradients, glow, or elevation shadows.

## Type and shape

Segoe UI with system fallback: 14 px body text, 28–32 px page titles, and tabular figures for counts. Use the monospace stack for paths, code, and Git references only. Panels have a 14 px radius; controls use smaller ones.

## Shell

- The sidebar is 228 px wide with an 8 px gutter. It holds the brand, the projects, and the app-wide views: Approvals, Reminders, and Settings. It does not repeat the project tabs.
- The page does not scroll. `#workspace` scrolls inside its outline, with the project tabs fixed at its top. When the tabs don't fit, only the tab strip scrolls.
- Content uses the full canvas width and starts at the left. Do not center it or cap it in a narrow column.
- Below 900 px, a bar with a **Menu** button and the current project or app-wide view replaces the sidebar. The menu is a modal dialog. Dismissing it returns focus to **Menu**; choosing a destination moves focus to `#workspace`.

## Overview

- The status panel always describes the latest snapshot and shows when it was captured. Choosing an older snapshot changes only the history details.
- Show a count only when it was measured, including zero. When there is none, show one message that says why and what to do.
- Untrusted folders show no counts, because saved snapshots may describe a previous folder.
- The status panel comes first, then the plan and delivery activity, so overdue work stays beside it, or directly below it in one column. The layout follows the width of the Overview itself, not the window.

## Inspection views

- Layouts respond to the width of the canvas, not the window. Below 760 px the side column moves under the main one.
- In Git, pull requests and the working tree stay above the history until the canvas reaches 1,240 px. Only then do they move into a side column, so commit subjects keep their room.
- Records are rows, not cards. Related counts share one panel divided by lines.
- A wide diagram scrolls inside its own labeled, focusable region. The canvas never scrolls sideways.
- The commit graph uses one blue ramp for counts, with a numbered legend and a weekly table. Days that a shallow clone cannot know are dashed outlines, never the zero shade.
- Graph edges are neutral. Elsewhere, blue stays reserved for actions, links, focus, and the viewed snapshot.

## Planning

- Each view has one primary action, in the page heading: **Add task** in Tasks and **Add milestone** in Roadmap. An open form adds its own save button.
- Tasks has two views of the same tasks. **Board** opens first and **List** is the compact alternative. The last one used is remembered for each project.
- Search and the milestone filter apply to both views and to every count in them. The status filter belongs to List, because the Board's lanes already separate statuses. **Clear filters** appears only while a filter is active.
- The Board has one lane per status, with its count. Cards show the title, then the milestone and due date when set, and no status chip. A card moves by dragging or from its move menu, and stays in its lane until the change is saved.
- When four lanes don't fit, the Board scrolls sideways inside its own labeled, focusable group. Long lanes scroll their own cards, so the horizontal scrollbar stays in the window.
- Roadmap shows one collapsed row per milestone: name, manual status, tasks done, and a progress bar. The target date appears only when set. Manual status is plain text, so it isn't mistaken for progress. A milestone without tasks says "No tasks yet" and has no bar.
- The same status chip appears in List, in expanded Roadmap rows, and in task details.
- Outside the Board, tasks, milestones, reminders, and approvals are rows divided by lines, with actions at the end of the row. When the canvas is narrow, dates and milestones move under the title and stay visible.
- Task rows show short dates such as "Due Jan 4". "Overdue" is a word as well as a color, and a finished task is never overdue. The year appears in task details and on dates more than six months away.
- A status change is confirmed beside the section buttons, so rows never move under the pointer.
- Task details open in an inset side panel, at most 440 px wide, divided by lines. Forms use one column with each label above its control and no nested box.
- An approval always shows the exact resources or the whole change, with spaces kept, above **Deny** and **Approve once**.

## Sessions

- A session reads as a conversation. The list and the messages scroll; the page does not, and the message box stays at the bottom. Below 820 px of canvas width a labeled select replaces the list.
- The user's prompts sit on the right in a neutral bubble. Replies are plain text on the left. Consecutive tool calls share one expandable line, which says when a call failed. Usage, errors, and how a run ended are short notes.
- The agent of a session, **Claude** or **Simulation**, is visible at every size, in the list, and on every approval. It comes from the stored session.
- "Devpulse can't tell whether this finished" stands for every unknown outcome. It never looks like success.
- An approval appears where it was asked, with **Deny** and **Approve once**. An edit by Claude shows the tool, project, file, time left, what happens to the file, each risk in words, and the whole text before and after. The texts are labeled, wrap, and scroll inside their boxes, and a sentence says when there is more to read. Outlined marks show spaces at the end of a line and tabs. Right-to-left letters are drawn in file order, and a sentence says so. **Approve once** waits for the whole change, stays off for one second after the requests on screen change, and turns off when the time is up. A note replaces the request once it is answered or withdrawn.
- Text that is still being written appears in the muted color and is not announced. The finished message replaces it.
- New messages scroll into view only when the reader is already at the end, and never move focus.
- A session that has ended can be deleted from its menu. The confirmation names the session and what stays, focuses **Cancel**, and never promises that every copy is erased. Focus then moves to the next conversation, or to **New session** if none is left.
- **Send** becomes **Stop** while a run is active. A draft can be written at any time and stays with its session until the user leaves Sessions.

## Settings and onboarding

- Each setting is a row: its name on the left, then its state, explanation, and control. Below 640 px of canvas width the name moves above them. Rows share one panel, divided by lines.
- Project settings hold the folder, trust, and agent sharing. **Remove project** sits in its own outlined panel below them. Returning to Overview is a separate button in the heading.
- Changing the folder, trusting it, and removing a project keep their confirmations.
- Tools are rows with name, version, path, and authentication state. A failed check says which check failed.
- Without a project, a view shows a heading, what a folder is needed for, and one button. It shows no sample data or placeholder charts.

## Motion

Two cues in Overview. Snapshot details fade in for 160 ms when a history bar is clicked, and the delivery card is highlighted for 1.2 s when an observed run changes state. A refresh never animates the history. With reduced motion, the fade is removed and the highlight is held without a transition. The history uses neutral bars: blue with a triangle below marks the one being viewed, and a dot above marks the latest.

## Verification

Measured on 2026-12-29 in the finished UI, in 30 view states at 1200 × 800 and 600 × 500.

| What | Lowest contrast |
| --- | --- |
| Primary text | 12.7:1 |
| Supporting text | 6.48:1 |
| Accent text | 9.21:1 |
| Ink on accent | 10.23:1 |
| Healthy | 8.0:1 |
| Warning | 8.4:1 |
| Error | 7.21:1 |
| Modified files | 7.26:1 |
| Control border | 3.82:1 |
| Destructive button border | 3.5:1 |

The outline of a selected sidebar row is 2.49:1, so selection also uses a fill and heavier text.

- Every control can be reached with the keyboard, and its focus ring is fully visible.
- Every status has a word. No status, selection, or change depends on color alone.
- With forced colors, a selected item has a system highlight outline, the current tab an underline, and keyboard focus a thicker ring in the text color.
- With reduced motion, nothing animates.
- In the desktop window at both sizes, no view scrolls sideways and no button is cut off. All eight tabs fit at 600 px.
