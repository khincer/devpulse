# Project-wide Terraform check design

## Intent

The Overview currently checks only the registered root directory. A trusted project with Terraform at `infra/prod/main.tf` can therefore appear to have no configuration. The background check should discover native configuration anywhere in the registered project tree, within explicit bounds, without asking the user to select a module.

This supersedes the scope of the [root-only background check](2026-12-14-background-terraform-check-design.md), not its scheduler or trust model. This is static HCL syntax inspection, not Terraform validation, a plan, a deployment inventory, or a drift check. The Terraform tab still builds a graph for one selected module; the separately confirmed preview behaves as before.

## Approaches

- **Bounded local filesystem walk (selected):** Finds both tracked and untracked files and works without Git metadata or a Git executable. The scanner owns the exclusion policy, global budgets, and path confinement. It must implement and test those protections directly.
- **Git-based discovery:** A tracked-file query misses newly created configuration; adding untracked discovery makes the result depend on Git and its ignore rules. An index path is also not proof that a file can be read safely under the registered root. This does not meet the plain-folder, whole-tree requirement.

## Scan scope and confinement

- Start only with the current trusted, registered root. Traverse all eligible descendant directories, including siblings and unreferenced modules. Never follow a Terraform module source or climb out of the tree.
- Prune directory names `.terraform`, `.git`, `.hg`, `.svn`, `node_modules`, `target`, and `dist` at any depth (ASCII case-insensitive names on Windows, exact names on Unix). The last two cover common local build output, including Devpulse's Cargo tree; a deliberately named source directory is likewise excluded. Do not apply `.gitignore` or add user-configurable exclusions. Ignore dot-prefixed configuration filenames as before, but do not prune all dot-prefixed directories. Recognize the literal suffixes `.tf` and `.tf.json`, and count only eligible regular files. A plain directory called `example.tf` is not a candidate; its eligible descendants still are.
- Reject symlinks and all Windows reparse points, including junctions and volume mount points, whether on files or directories. These intentional exclusions are not incomplete coverage. Never read special files; refuse multiply linked configuration files and mark the latter incomplete because local ancestry alone cannot establish their provenance.
- On Windows, require a canonical absolute local drive root. Anchor to the drive and validate the registered root one component at a time. Enumerate through an approved directory handle and open a single child name relative to that handle without following reparse points. Recheck entry type and attributes on the opened handle before enumerating or reading it. Keep approved ancestor handles live through descent, deny delete sharing, and reject a candidate when its opened handle cannot be confirmed under the approved root on the same volume. Reject device/UNC roots, alternate streams, separators and non-normal child components. A string filter, a prefix check alone, or a canonicalize-then-open sequence is not a confinement boundary. Use the documented primitives in [NtCreateFile](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntcreatefile) and [handle-based directory enumeration](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_both_dir_info); verify the chosen no-follow open on Windows rather than assuming undocumented flag combinations. On Unix, use directory-relative no-follow opens and inspect the opened descriptors; avoid following a replacement path. If a platform cannot establish confinement, fail closed, with no path-based fallback.
- Use the existing HCL body parser on bounded UTF-8 native files, including comments-only, empty, and native override files. Do not interpret override merge rules, build a graph, evaluate expressions, discover providers, or read Git, state, variables files, or workspace settings. An eligible regular `.tf.json` is an unsupported-format warning; its contents are not read. Invalid UTF-8 or HCL is a warning, not absence. A read/iteration error, changed candidate, or pruned eligible work due to a limit is incomplete. Root rejection or failure to open the registered root makes the check unavailable.

## Work limits

Defaults across one project run, not allowances per module:

| Budget | Limit |
| --- | ---: |
| Directory entries examined, including excluded entries | 4,096 |
| Descendant directory depth, with the root at depth 0 | 32 |
| Eligible configuration candidates, including unsupported JSON | 128 |
| Native file bytes read across the run | 4 MiB |
| Native file bytes read for one file | 128 KiB |

Traverse breadth-first so the root and shallow infrastructure are checked before deep trees. Sort each directory's bounded listing by native filename, then queue its child directories in that order. If the entry budget cuts off a listing, mark the scan incomplete and do not choose a subset in filesystem enumeration order. Keep only bounded queued components and identities, the active ancestry, and one file buffer; do not first collect the tree. Reopen queued ancestry component-by-component from the approved root handle and verify its saved identities, never by reopening a queued absolute path.

Count an entry before classifying it and a candidate before reading it. At the entry cap, only check whether enumeration has ended; do not classify another entry. Bound actual read requests, including any proof-of-EOF reads; if no bytes remain, verify a zero-length candidate by metadata or report incomplete, not absent. Use opened-file length and verify it after reading so exactly-at-budget files do not require exceeding the budget. A cap reached exactly with no remaining eligible work is not itself an incomplete scan. If a cap prevents examining further eligible work, do not claim complete coverage. Do not follow up incomplete runs with immediate retries or introduce a new scan trigger.

The root-only scanner already used 4,096 entries and 128 KiB per file; making the entry budget global prevents multiplying that work by the number of directories. The larger 128-file and 4 MiB allowances accommodate several modules while remaining single-run limits; they are not runtime guarantees for a slow filesystem.

## Summary and compatibility

Publish only the latest in-memory status and check time, with the existing change notification. Publish these outcomes in order of precedence:

| Outcome | Overview label | Existing MCP v1 representation |
| --- | --- | --- |
| Root or worker unavailable | Check unavailable | `unavailable` availability, no summary |
| Incomplete scan, even if some valid configuration was read | Scan incomplete | `warnings` |
| Complete discovery with invalid native syntax or unsupported JSON | Configuration warnings | `warnings` |
| Complete with at least one parsed native file, no warnings | Configuration read | `configuration_read` |
| Complete with no eligible configuration candidates | No Terraform configuration | `no_root_configuration` |

For **Scan incomplete**, Overview explains: “Some folders or configuration files could not be checked, or the scan reached a limit.” Untrusted and waiting states remain distinct. The Tauri type can express the new vocabulary; the existing named-pipe v1 enum and payload must not change. In v1, the absence value retains its legacy name and now means there was no configuration in the eligible tree examined by a complete scan. Sharing remains explicit, trust-gated, and read-only. No module names, file paths, contents, counts, graph, diagnostics, or new provider reads or MCP tools are exposed.

Keep the current immediate first check per eligible trust period and roughly five-minute repeat while running, including in the tray. Keep the project activity lock, project ID/root/eligibility guards, backoff for unavailable runs, and immediate summary invalidation on revoke or relocate. Warnings and incomplete are completed observations and keep the regular cadence. No database or persisted history changes.
