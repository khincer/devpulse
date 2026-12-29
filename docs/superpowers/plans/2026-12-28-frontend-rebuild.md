# DevPulse frontend rebuild implementation plan

**Goal:** Make the selected project, its latest recorded state, and its next useful action legible at a glance. Use the reference's dark desktop workspace without turning DevPulse into a creator dashboard.

**Architecture:** Rebuild the presentation in place. Keep project selection, event subscriptions, query keys, mutations, and desktop commands where they are. Move layout into presentational components only when a second view needs the pattern.

**Stack:** Existing React, TypeScript, CSS, TanStack Query, and Tauri. No new router, chart library, or external font. No backend changes, except two read-only additions described in step 3: commit activity and session prompts.

**Design authority:** The screenshot supplied with the request sets the direction. `DESIGN.md` still describes an earlier reference, so step 1 updates it to match this plan; after that, `DESIGN.md` is the source of truth. `docs/mockups/frontend-rebuild.html` shows the intended layout and states. The other HTML studies in `docs/mockups/` are useful for comparing existing content, not as a visual target.

## Visual direction

| Reference detail | DevPulse treatment |
| --- | --- |
| An inset sidebar beside one large, quiet canvas | A 228 px project sidebar, 8 px outer gutter, and a subtle 1 px outline. Keep native window chrome; don't recreate traffic lights, browser tabs, or the floating subscription badge. |
| A roomy focal panel above compact data | One status panel under the project heading: branch, capture time, four Git counts, and **Capture snapshot**. For an untrusted folder, show **Trust folder** and explain why capture is unavailable. No pretend command input. |
| Small metric cards with big numerals | Staged, unstaged, untracked, and conflicted counts from the latest snapshot, inside the status panel. |
| Hairline-separated rows and sparse color | Use hairlines for records such as tasks, runs, and pull requests. Keep snapshot history as the existing bar track: it plots real data and already has keyboard support. |
| Neutral gray for the selected sidebar item | Neutral gray for selection. The reference's berry identifies Instagram, so it has no role here. |

Do not add the reference's dotted texture. Under metrics it reads as a chart.

### Tokens

| Role | Value | Notes |
| --- | --- | --- |
| Frame / canvas / panel | `#0C0C0D` / `#141416` / `#1D1D20` | Adjacent surfaces differ only slightly, so outlines define panel edges. |
| Selected / pressed surface | `#2A2A2E` / `#36363B` | Selection also needs a non-color cue: weight, marker, or outline. |
| Decorative divider | `#303034` | Never the only boundary of a control. |
| Control border | `#85858E` | Replaces `#686868`, which falls to 3.02:1 on the new panel. |
| Primary / secondary text | `#F4F4F5` / `#B0B0B8` | |
| Accent, with ink | `#8FC4FF` / `#081321` | Primary button, focus ring, links, and the viewed snapshot. Not used for health. |
| Healthy / warning / error | `#92D7A3` / `#F5BCA6` / `#F5A0A0` | Existing meanings; always paired with text or an icon. |

Calculated contrast across all five surfaces, lowest value: primary text 10.93:1, secondary text 5.58:1, accent 6.58:1, healthy 7.14:1, warning 7.22:1, error 5.96:1, control border 3.29:1. Ink on accent is 10.23:1.

Use Segoe UI with system fallback, tabular figures, 14 px body text, 13 px metadata, 28–32 px project titles, and 12–16 px panel radii. Keep smaller radii on controls.

## Delivery sequence

### 1. Establish the baseline, tokens, and shell

- [x] Capture every view at the default **1200 × 800** and minimum **600 × 500** desktop sizes. Record how to switch projects, open each destination, and get back from detail views.
- [x] Replace hard-coded status colors and their borders and tints in `src/styles.css` and the view CSS files with named tokens, without changing any value. Land this separately so it can be verified as a visual no-op.
- [x] Apply the new token values in `:root` and update `DESIGN.md` in the same change. This recolors every view at once, so compare every view with its baseline before continuing.
- [x] Rebuild the shell in `src/App.tsx`. Move the Devpulse brand to the top of the sidebar, keep Approvals, Reminders, and Settings in its footer, and remove the full-width app bar with its caption and storage label. Remove the `3.65rem` app-bar offsets from the shell and sidebar heights.
- [x] Keep the eight project tabs above the canvas with their existing labels and handlers. When they don't fit, only the tab strip scrolls; bring the current tab into view when it changes. The sidebar switches projects and does not duplicate the tabs.
- [x] Below 900 px, replace the persistent sidebar and the current `48rem` stacked layout with a compact bar showing a labeled navigation toggle and the current project or app-wide view. Open the sidebar in a modal `<dialog>`, following `DeploymentDrawer` in `src/views/DeploymentTimeline.tsx`.
- [x] Escape and the close button dismiss the dialog and return focus to the toggle. Choosing a project or app-wide destination closes it and moves focus to `#workspace`. Widening past 900 px also closes it. Long project names must not push controls offscreen.
- [x] Verify selection, keyboard navigation, and project removal with `src/App.test.tsx` and `src/ProjectRemoval.test.tsx`. Add coverage for both focus paths.

### 2. Ship Overview as the visual checkpoint

Compose `src/views/ProjectOverview.tsx` across the full canvas width, anchored to its left edge. Do not center the content or cap it at a reading width. Below a full-width heading, use a main column and a right rail of roughly 280–380 px:

- **Heading:** project name, with copy-path and project settings as secondary actions.
- **Main column:** status panel (branch, capture time, Git counts, and the capture or trust action), then snapshot history (the existing track, picker, comparison, and details), then notes.
- **Rail:** **Next up**, made of the existing `PlanningSummary` and `DeliveryStatus`, then Terraform and access. This keeps overdue tasks and running deployments beside the status panel.

Below about 820 px of canvas width, stack into one column: status panel, rail, history, notes. Keep the rail directly after the status panel in the markup so reading and focus order match both layouts.

- [x] At 600 px, let long project names wrap and shorten the path to one line, with the full path still available. Neither may push the primary action out of view.
- [x] Remove the counts from the heading. In `SnapshotPanel.tsx`, show the four-count summary only for a historical snapshot; the status panel already covers the latest. Keep branch, commit, and upstream drift in the details for both.
- [x] Selecting an older capture changes only the inspected details. The status panel stays on the latest snapshot and always shows its capture time, because counts are a recorded state rather than a live one.
- [x] Handle each status state explicitly:

| State | Status panel |
| --- | --- |
| Loading, or history failed to load | One status message; no counts. |
| Trusted, no snapshots | Explanation and **Capture snapshot**; no counts. |
| Trusted, with snapshots | All four counts, including measured zeros. |
| Capture pending or failed | Keep the previous counts and capture time; show progress or the error beside the action. |
| Untrusted, with or without snapshots | Explanation and **Trust folder**; no counts. Label any history below as saved captures. |

- [x] Hide counts for untrusted folders because relocation keeps snapshots from the previous folder. **Known limit:** snapshots don't record their folder, so the old counts can reappear after the new folder is trusted, until its first capture. Fixing that needs a backend change and is out of scope; the visible capture time is the mitigation.
- [x] Keep the accessible list named `Latest Git status`, including the branch and capture time, so `src/SnapshotEvents.test.tsx` keeps its contract. Update the `Overview hierarchy` tests in `src/App.test.tsx` for one intended behavior change: a measured zero for staged files is now shown instead of omitted. Adjust count text queries if card markup splits values from labels. Add coverage for hidden counts after relocation.
- [x] Compare all status states at both sizes, plus an overdue task and a running deployment. At 600 px, use a two-column count grid and stacked actions. Verify capture still disables during conflicting mutations and updates after a snapshot event.
- [x] **Checkpoint:** get approval on side-by-side screenshots before migrating other views. At the default size, the project, primary action, latest counts, and **Next up** must be visible without scrolling. At minimum size, the project and primary action must be.

### 3. Extend the approved patterns to the remaining workflows

- [x] **Inspection:** migrate Git history, pull requests, deployments/run detail, monitoring, environment/toolchain, and Terraform views under `src/views/`. Use compact rows for records and the full canvas for diffs, topology, and diagrams. In Git, place pull requests and the working tree above history until the canvas is wide enough for a side column that does not truncate commit subjects. Contain horizontal scrolling inside dense artifacts, not the whole window. The toolchain view is part of Settings, so it moves with that group.
- [x] In Terraform, place the latest preview and preview history side by side above a full-width dependency graph. Only the graph scrolls horizontally.
- [x] **Commit activity (approved 2026-12-28):** show commits per day for the last 26 weeks in Git, with a tooltip for each day, a numbered legend, and a weekly table alternative. `getGitHistory` returns 50 commits per page in topological order, so counting loaded rows would show false gaps. Add a bounded, read-only command that returns author-date counts for the same refs as history, with core, adapter, and binding tests. Distinguish zero commits from days that are unavailable in a shallow clone, and show an error instead of an empty graph when the read fails. Ship it as its own change, separate from the restyle.
- [x] **Planning and sessions:** migrate project plan, task panels, reminders, approvals, and coding sessions. Preserve task editing, draft text, approval prompts, stop controls, and selection during background updates. Do not compress session transcripts into dashboard cards. The plan, task panels, reminders, and approvals are done; coding sessions remain.
- [x] **Sessions as a conversation:** follow the mockup. Put the session list beside a conversation that fills the canvas height; below 820 px of canvas width, replace the list with a labeled select. Only the transcript scrolls, and the message box stays at the bottom.
  - Show prompts as right-aligned messages and `output_added` as plain replies. Group consecutive tool calls into one expandable line that says when a call failed. Show usage, errors, stops, withdrawn approvals, and blocked recovery as short notes. Keep the "Simulation" label visible at every size.
  - Prompts are saved in `session_commands` but are not in session events or any desktop command. Add a read-only, project-scoped way to page a session's prompts, matched to events through the operation ID, plus its first prompt as the list title. Include core, adapter, and binding tests. Fall back to the session ID when there is no prompt. Do not add prompts to agent tools or logs.
  - Show **Approve once** and **Deny** in the conversation, using `replySessionApproval` with the same fresh-revision check as `ApprovalInbox`. Share that logic instead of copying it. Keep the Approvals view for requests across projects.
  - Load activity automatically instead of through **Load activity**, page long sessions, and handle a reset cursor without losing the draft. Follow new messages only when the reader is already at the bottom, and never move focus when one arrives.
  - Enter sends, Shift+Enter adds a line, and Enter during IME composition does neither. Allow drafting during a run, but send only when the session can be resumed. Keep the 8,000-character check, retry keys, consent check, and stop behavior from `CodingSessions.tsx`.
- [x] **Settings and onboarding:** apply shared controls to registration, empty project state, project/global settings, startup, and connection settings. Keep trust, sharing, relocation, and removal actions distinct from ordinary navigation; preserve their confirmations.
- [x] After each group, run its existing view tests and compare one populated and one exceptional state. Remove superseded CSS only after the last consumer has migrated.

### 4. Release gates

- [x] Run `pnpm typecheck`, `pnpm test`, and `pnpm build`. The baseline on 2026-12-28 is a clean typecheck and 233 passing tests. Apart from the intended changes listed in step 2, do not weaken behavioral assertions.
- [x] Smoke-test the actual desktop webview with `pnpm tauri dev` at both target sizes. Switch projects during refresh; relocate a project with saved snapshots; inspect a long path and a failed provider; confirm empty data is not reported as healthy. No clipped primary controls or page-wide horizontal scroll.
- [x] Check keyboard-only navigation, visible focus against every surface, status labels independent of color, rendered contrast, forced colors, and reduced motion. Verify diagrams and session output remain legible.
- [x] Update the measurements in the `DESIGN.md` verification section from the finished UI.

**Rollout:** The token change is global and is reviewed and reverted as one unit. After it, ship the shell and Overview, then migrate one workflow group at a time. Old and new layouts coexist on the shared palette, so each layout migration can be reverted without affecting the other views.
