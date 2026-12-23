# Background Terraform configuration check

Show whether Devpulse can read a project's root Terraform configuration without requiring the user to open the Terraform tab.

## Approach

- Reuse the bounded static topology reader on the desktop scheduler. It can report configuration warnings without running Terraform.
- Keep scheduled plans out of scope. A plan can detect infrastructure drift, but it can also execute provider code, contact backends, and lock state. The existing manually confirmed preview is unchanged.

## Behavior

- Check the root module of each trusted project when it becomes eligible, then about every five minutes while Devpulse is running, including in the tray. Reuse scheduler backoff for failed reads.
- In Overview, show the latest result and check time: configuration read, warnings, no root configuration, or check unavailable. Do not label an empty declaration graph as missing configuration: files can exist without producing graph nodes. Before a result is available, distinguish pending from untrusted.
- Keep a small in-memory summary per project. Discard results on trust revocation or folder changes, and do not publish results that finish after the project has become ineligible. Keep the Terraform tab's manual module selection.
- Do not recurse into module folders, read state, start Terraform, or contact providers. This checks local configuration, not provider validation or infrastructure drift.

## Verification

Cover a trusted project with readable root files, a file without graph nodes, an invalid file, a root with no files, and an untrusted or relocated project. Verify that Overview updates without opening the Terraform tab and that the manual preview remains unchanged.
