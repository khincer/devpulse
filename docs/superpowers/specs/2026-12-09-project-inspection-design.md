# Project folder, Git details, and Terraform topology

Devpulse should let users reconnect a moved project, inspect local Git changes and commits, and see the infrastructure declared in Terraform without running a preview.

## Project folder

Use the native folder picker to change the registered location. This updates Devpulse's record; it does not move files. Keep the project ID, display name, notes, and saved history. Canceling, picking the same resolved folder, or choosing an invalid or already registered folder leaves the original record untouched.

Update the path and clear trust atomically. Serialize this change with trust changes and project tool activity. A trust confirmation must apply only to the exact folder shown in the dialog. Invalidate current path-derived results on success; keep saved records as history rather than presenting them as the new folder's current state.

## Git details

Extend the Git view with the latest 20 commits reachable from HEAD (short hash, subject, author, and date) and up to 200 changed paths (index and working-tree status, plus original path for renames). Keep the existing branch, upstream, ahead/behind, and status totals. Label the file list when truncated and distinguish an empty repository, a clean working tree, and unavailable details.

Read details on demand for trusted projects, using fixed local Git reads with bounded time and output. Keep commit subjects and file names out of saved snapshots. Do not fetch, stage, switch branches, read file contents, or render patches. Treat paths and commit subjects as plain text. Use the machine-readable [Git status format](https://git-scm.com/docs/git-status#_porcelain_format_version_2) rather than parsing terminal output.

## Terraform topology

Use the Terraform files as the source. A plan-based view could show proposed resource actions, but would require a fresh plan and access to more than the counts Devpulse saves today. Keep the existing preview workflow and its history separate.

Start at the project root and allow selecting a Terraform directory within the project. Read bounded, top-level native `.tf` files in the chosen directory. Show declared resources, data sources, and module calls. Draw edges for direct references to those declarations, including explicit [`depends_on`](https://developer.hashicorp.com/terraform/language/meta-arguments/depends_on), with a readable dependency list as a fallback. Follow [Terraform's directory boundaries](https://developer.hashicorp.com/terraform/language/files) rather than combining unrelated directories into one graph.

Label the graph as configuration, not deployed infrastructure or a complete execution graph. Module calls are not expanded. Do not resolve indirect references through variables or locals, expand instances, or evaluate expressions. Explain unsupported syntax and omitted inputs rather than showing a misleading empty result.

Keep reads inside the trusted project, including after resolving Windows links. Do not run Terraform, download modules, read state or variable values, or send configuration off-device. Expose only declaration addresses, types, dependencies, and bounded status metadata to the UI. Render labels as text.

## Delivery and verification

Land the folder change first, then Git details, then Terraform topology. Parser and graph rendering choices remain open, but must support the boundaries above.

- Verify relocation preserves identity and history, rejects duplicates without changing trust, and cannot transfer trust or display stale results across folders.
- Test Git against real local fixtures for unborn and detached HEAD, staged and unstaged changes to one file, renames, conflicts, special characters, and truncation.
- Test Terraform fixtures for cross-file references, explicit dependencies, unsupported and malformed input, link escapes, and graph size limits. Confirm a graph load never starts Terraform. Verify keyboard access to the dependency list.
