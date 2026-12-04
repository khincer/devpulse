# Delivery activity and desktop overview

## Outcome

For a selected project, users can see what is running, open the relevant GitHub Actions run in Deployments, and browse one day of actual deployment records at a time. Overview also gains an editable note. Environment sections can collapse, and Windows users can choose to launch Devpulse to the tray at sign-in.

## Approach

Use an explicit per-project mapping, as agreed, rather than guessing from workflow or branch names. This adds a small setup step but avoids calling an ordinary build a deployment. GitHub event, job and step metadata supply live evidence; configuration describes the project's intent. Keep GitHub reads on the existing trusted project path and retain the flat `src/views/` layout.

Use an optional `.devpulse/activity.json` with a bounded, validated schema. Each rule matches an exact pair of GitHub workflow ID and GitHub event, so one workflow can handle PR CI on `pull_request` and deployment on `push`. The same pair cannot claim both roles. A deployment rule names the rollout job or step and can map explicitly reported GitHub environments or particular branches to a target such as `Staging` or `Main`. Reported environments count only if the deployment data identifies the selected run and rollout. Use the explicit branch rule when such evidence is missing. If the sources conflict or multiple targets remain possible, show “Target unavailable.” Never infer the target from a branch name alone. Reuse the confined project-file reader. A missing manifest does not affect saved deployment history.

## Overview status and detail

| Status | When to show it |
| --- | --- |
| Idle | A fresh successful lookup found no active mapped runs. |
| PR CI running | A mapped PR workflow run is queued or in progress for a pull request event. Show the workflow and, when supplied by GitHub, the PR number. |
| Deployment CI running | A mapped deployment workflow is queued or running before the configured deploy job or step starts. |
| Deploying | GitHub reports that the mapped deployment job or step is in progress. Show the verified target and running step; if the source lacks either, label it unavailable rather than guessing. |
| Activity unavailable | Mapping, trust, credentials, rate limit, network, or incomplete evidence prevents a current determination. When a prior result exists, show its last successful check time and mark it stale. |

When runs overlap, prioritize an observed deployment over deployment CI, then PR CI, preferring the newest among runs of the same kind. Unavailable job evidence must not be treated as proof that rollout has not started. Show a readable status label alongside the icon, not just a color.

Check activity when a trusted project's Overview or run detail opens, then every minute while that surface is visible. Pause when the app goes to the tray. Recheck trust on each request, avoid overlapping fetches, and do not use cached observations to mark a project freshly idle. The only authenticated action is a bounded read of GitHub metadata using the existing CLI sign-in; never launch, re-run or cancel a workflow.

Selecting the status opens Deployments with the exact project and run selected and focuses the run details. Run detail is independent of the history date, so an active run can remain visible even if it started yesterday. Render a locally bundled Mermaid flowchart from actual jobs and ordered steps, with the active step highlighted and an accessible job/step list as fallback. Group jobs separately rather than drawing inter-job dependency edges the API does not provide. Treat all remote labels as text, use generated node IDs, disable Mermaid click actions and HTML labels, and never render raw logs or workflow-authored Mermaid.

## Daily deployment history

- Default to today in the Windows user's local time zone. Use a local midnight-to-midnight interval, including on daylight-saving transitions.
- Previous and Next change the selected calendar day; Today returns to the current date. Keep all visible rows within that date. When needed, paginate a busy day at 25 rows per page.
- Apply existing filters before row pagination; reset the row page on date or filter changes. Use the recorded occurrence time, a stable secondary key for ordering, and an explicit empty state.
- The history list shows only deployment records reported by a provider, including GitHub deployment objects. Retain cached workflow rows without displaying them as deployments or synthesizing duplicates. A GitHub rollout with no provider deployment object can still be opened in run detail from Overview. Keep existing cache retention rules and label history as fetched, not exhaustive.

## Desktop controls

- **Environment:** use independently collapsible groups for project files and OS names. Keep the values hidden and the rescan action available when groups are closed.
- **Overview widget:** one local per-project Notes widget, with a 2,000-character limit, Save and Cancel, and a clear empty state. Save as plain text in the local database; do not write to the project or upload notes.
- **Start with Windows:** a reversible per-user toggle in the app. When enabled, launch the installed app at Windows sign-in with its window hidden and a tray icon available. Normal launches still show the window. Do not silently enable startup in existing installations or register a dev-build path.

## Acceptance and boundaries

- Verify the four mapped activity states and unknown/stale cases with fixture data, including a PR workflow on `main`, multiple runs, and a deploy run missing step or environment metadata.
- Verify that status navigation opens the exact run, the graph represents only observed jobs and steps, and malicious or malformed labels cannot add markup, links, or graph instructions.
- Test midnight and daylight-saving boundaries, day paging, filtering and a day longer than one row page.
- Verify keyboard access, notes persistence and cancel, project isolation, and that disabling startup stops launch at sign-in. Confirm actual tray startup with an installed build on Windows before reporting that scenario as tested.
- Do not add cloud-provider status inference, remote notes storage, deployment controls, new credential storage, a system service, or changes to already applied SQLite migration bytes.

## References

- [GitHub Actions workflow runs](https://docs.github.com/en/rest/actions/workflow-runs)
- [GitHub Actions workflow jobs](https://docs.github.com/en/rest/actions/workflow-jobs)
- [Mermaid rendering and security](https://mermaid.js.org/config/usage)
- [Tauri autostart](https://v2.tauri.app/plugin/autostart/)
