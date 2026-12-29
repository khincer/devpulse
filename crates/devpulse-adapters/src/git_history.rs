use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    time::Duration,
};

use chrono::{DateTime, Local, NaiveDate};
use devpulse_core::{
    CoreError, GitBranch, GitChange, GitChangeKind, GitChanges, GitCommit, GitCommitActivity,
    GitHistoryCursor, GitHistoryPage,
};
use tokio::time::{Instant, timeout, timeout_at};

use crate::git::{GitInspector, parse_status};

const PAGE: u32 = 50;
const FILES: usize = 200;
const FAILED: CoreError = CoreError::CliExecutionFailed;
const HISTORY_DEADLINE: Duration = Duration::from_secs(15);

/// The commits that history starts from: HEAD plus every local and remote-tracking branch.
struct Tips {
    head: Option<String>,
    branches: Vec<GitBranch>,
    shallow: bool,
}

impl Tips {
    fn revisions(&self) -> String {
        let ids: BTreeSet<_> = self
            .branches
            .iter()
            .map(|branch| branch.commit_id.as_str())
            .chain(self.head.as_deref())
            .collect();
        revision_input(ids)
    }
}

impl GitInspector {
    pub async fn history(
        &self,
        root: &Path,
        cursor: Option<GitHistoryCursor>,
    ) -> Result<GitHistoryPage, CoreError> {
        timeout(HISTORY_DEADLINE, self.history_page(root, cursor))
            .await
            .map_err(|_| CoreError::CliTimeout)?
    }

    /// Counts commits by author date in the local time zone, over the same refs as `history`.
    pub async fn commit_activity(&self, root: &Path) -> Result<GitCommitActivity, CoreError> {
        let today = Local::now().date_naive();
        let deadline = Instant::now() + HISTORY_DEADLINE;
        let (tips, days) = timeout_at(deadline, self.author_days(root, today))
            .await
            .map_err(|_| CoreError::CliTimeout)??;
        let missing_through = if tips.shallow {
            self.missing_through(root, &tips.revisions(), today, deadline)
                .await
        } else {
            None
        };
        Ok(GitCommitActivity::count(today, days, missing_through))
    }

    async fn author_days(
        &self,
        root: &Path,
        today: NaiveDate,
    ) -> Result<(Tips, Vec<NaiveDate>), CoreError> {
        let tips = self.tips(root).await?;
        let input = tips.revisions();
        if input.is_empty() {
            return Ok((tips, Vec::new()));
        }
        // Plain `--since` stops at the first older commit and drops everything behind it, so one
        // wrong clock would show real work as zero. `--since-as-filter` checks each commit. It
        // compares commit dates, which are normally the author date or later. The extra day
        // covers the offset between local time and UTC.
        let since = GitCommitActivity::first_day(today)
            .pred_opt()
            .ok_or(FAILED)?;
        let filter = format!("--since-as-filter={since}T00:00:00Z");
        let output = match self.author_times(root, &input, Some(&filter)).await {
            // Git before 2.37 does not know the filter. Older days are then dropped when counting.
            Err(CoreError::CliExecutionFailed) => self.author_times(root, &input, None).await?,
            output => output?,
        };
        let days = ascii(&output)?
            .lines()
            .map(|line| local_day(line.parse().map_err(|_| FAILED)?))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((tips, days))
    }

    async fn author_times(
        &self,
        root: &Path,
        input: &str,
        filter: Option<&str>,
    ) -> Result<Vec<u8>, CoreError> {
        let mut args = vec![
            "log",
            "--no-decorate",
            "--no-notes",
            "--no-show-signature",
            "--no-color",
            "--no-patch",
            "--format=%at",
        ];
        args.extend(filter);
        args.extend(["--stdin", "--"]);
        self.read(root, &args, Some(input.as_bytes()), false).await
    }

    /// The counts are already known here, so a failed check makes every day uncertain instead of
    /// losing them.
    async fn missing_through(
        &self,
        root: &Path,
        input: &str,
        today: NaiveDate,
        deadline: Instant,
    ) -> Option<NaiveDate> {
        match timeout_at(deadline, self.latest_shallow_day(root, input)).await {
            Ok(Ok(day)) => day,
            Ok(Err(_)) | Err(_) => Some(today),
        }
    }

    /// Everything a shallow clone left out was committed before one of its boundary commits. The
    /// commit date is the cutoff because a rebased boundary can have an author date older than
    /// the work it hides. Git reports boundaries as having no parents, like real root commits, so
    /// `mark_shallow_boundaries` tells them apart.
    async fn latest_shallow_day(
        &self,
        root: &Path,
        input: &str,
    ) -> Result<Option<NaiveDate>, CoreError> {
        let output = self
            .read(
                root,
                &[
                    "log",
                    "--max-parents=0",
                    "--no-decorate",
                    "--no-notes",
                    "--no-show-signature",
                    "--no-color",
                    "--no-patch",
                    "--encoding=UTF-8",
                    &commit_format("%cI"),
                    "-z",
                    "--stdin",
                    "--",
                ],
                Some(input.as_bytes()),
                false,
            )
            .await?;
        let mut commits = parse_commits(&output)?;
        self.mark_shallow_boundaries(root, &mut commits).await?;
        commits
            .iter()
            .filter(|commit| commit.shallow)
            .map(|commit| {
                let date = DateTime::parse_from_rfc3339(&commit.date).map_err(|_| FAILED)?;
                local_day(date.timestamp())
            })
            .try_fold(None, |latest, day| Ok(latest.max(Some(day?))))
    }

    async fn tips(&self, root: &Path) -> Result<Tips, CoreError> {
        let (head, refs, shallow) = tokio::try_join!(
            self.read(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "--end-of-options",
                    "HEAD^{commit}"
                ],
                None,
                true
            ),
            self.read(
                root,
                &[
                    "for-each-ref",
                    "--sort=refname",
                    "--format=%(objectname)%00%(refname)%00%(symref)",
                    "refs/heads",
                    "refs/remotes"
                ],
                None,
                false
            ),
            self.read(root, &["rev-parse", "--is-shallow-repository"], None, false),
        )?;
        let head = match ascii(&head)?.trim() {
            "" => None,
            id => Some(oid(id)?),
        };
        let branches = parse_refs(&refs)?;
        let shallow = match ascii(&shallow)?.trim() {
            "true" => true,
            "false" => false,
            _ => return Err(FAILED),
        };
        Ok(Tips {
            head,
            branches,
            shallow,
        })
    }

    async fn history_page(
        &self,
        root: &Path,
        cursor: Option<GitHistoryCursor>,
    ) -> Result<GitHistoryPage, CoreError> {
        let tips = self.tips(root).await?;
        let input = tips.revisions();
        let Tips {
            head,
            branches,
            shallow,
        } = tips;
        let mut hasher = DefaultHasher::new();
        (root, &head, &branches, shallow).hash(&mut hasher);
        let snapshot = format!("{:016x}", hasher.finish());
        let offset = match cursor {
            None => 0,
            Some(cursor)
                if cursor.snapshot == snapshot
                    && cursor.offset > 0
                    && cursor.offset.is_multiple_of(PAGE) =>
            {
                cursor.offset
            }
            Some(_) => return Err(CoreError::GitHistoryChanged),
        };

        if input.is_empty() {
            return Ok(GitHistoryPage {
                commits: Vec::new(),
                head,
                branches,
                next_cursor: None,
            });
        }
        let output = self
            .read(
                root,
                &[
                    "log",
                    "--topo-order",
                    "--no-decorate",
                    "--no-notes",
                    "--no-show-signature",
                    "--no-color",
                    "--no-patch",
                    "--encoding=UTF-8",
                    &commit_format("%aI"),
                    "-z",
                    &format!("--skip={offset}"),
                    &format!("--max-count={}", PAGE + 1),
                    "--stdin",
                    "--",
                ],
                Some(input.as_bytes()),
                false,
            )
            .await?;
        let mut commits = parse_commits(&output)?;
        let has_more = commits.len() > PAGE as usize;
        commits.truncate(PAGE as usize);

        if shallow {
            self.mark_shallow_boundaries(root, &mut commits).await?;
        }
        let next_cursor = if has_more {
            Some(GitHistoryCursor {
                offset: offset.checked_add(PAGE).ok_or(FAILED)?,
                snapshot,
            })
        } else {
            None
        };
        Ok(GitHistoryPage {
            commits,
            head,
            branches,
            next_cursor,
        })
    }

    async fn mark_shallow_boundaries(
        &self,
        root: &Path,
        commits: &mut [GitCommit],
    ) -> Result<(), CoreError> {
        let input = revision_input(
            commits
                .iter()
                .filter(|commit| commit.parents.is_empty())
                .map(|commit| commit.id.as_str()),
        );
        if input.is_empty() {
            return Ok(());
        }
        let output = self
            .read(
                root,
                &[
                    "log",
                    "--no-walk=unsorted",
                    "--no-patch",
                    "--no-notes",
                    "--no-show-signature",
                    "--no-decorate",
                    "--no-color",
                    "--format=raw",
                    "--stdin",
                    "--",
                ],
                Some(input.as_bytes()),
                false,
            )
            .await?;
        let mut parents_by_commit = raw_parents(&output)?;
        for commit in commits
            .iter_mut()
            .filter(|commit| commit.parents.is_empty())
        {
            commit.parents = parents_by_commit.remove(&commit.id).ok_or(FAILED)?;
            commit.shallow = !commit.parents.is_empty();
        }
        Ok(())
    }

    pub async fn changes(&self, root: &Path) -> Result<GitChanges, CoreError> {
        let output = self
            .read(
                root,
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--ahead-behind",
                    "--untracked-files=all",
                    "--ignore-submodules=all",
                    "--find-renames",
                    "-z",
                ],
                None,
                false,
            )
            .await?;
        parse_changes(&output)
    }
}

fn ascii(input: &[u8]) -> Result<&str, CoreError> {
    std::str::from_utf8(input).map_err(|_| FAILED)
}

fn oid(value: &str) -> Result<String, CoreError> {
    if matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(value.to_owned())
    } else {
        Err(FAILED)
    }
}

fn local_day(timestamp: i64) -> Result<NaiveDate, CoreError> {
    let date = DateTime::from_timestamp(timestamp, 0).ok_or(FAILED)?;
    Ok(date.with_timezone(&Local).date_naive())
}

fn revision_input<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    let mut input = String::new();
    for id in ids {
        input.push_str(id);
        input.push('\n');
    }
    input
}

fn parse_refs(output: &[u8]) -> Result<Vec<GitBranch>, CoreError> {
    output
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let mut fields = line.split(|byte| *byte == 0);
            let Some((hash, reference, symbolic)) = fields
                .next()
                .zip(fields.next())
                .zip(fields.next())
                .map(|((hash, reference), symbolic)| (hash, reference, symbolic))
            else {
                return Some(Err(FAILED));
            };
            if !symbolic.is_empty() {
                return None;
            }
            let (name, remote) = if let Some(name) = reference.strip_prefix(b"refs/heads/") {
                (name, false)
            } else if let Some(name) = reference.strip_prefix(b"refs/remotes/") {
                (name, true)
            } else {
                return Some(Err(FAILED));
            };
            Some(Ok(GitBranch {
                name: String::from_utf8_lossy(name).into_owned(),
                commit_id: match ascii(hash).and_then(oid) {
                    Ok(id) => id,
                    Err(error) => return Some(Err(error)),
                },
                remote,
            }))
        })
        .collect()
}

/// The fields that `parse_commits` reads, in order. `date` becomes `GitCommit::date`: the author
/// date for history, and the commit date where a shallow clone's cutoff is needed.
fn commit_format(date: &str) -> String {
    format!("--format=%H%x00%P%x00%an%x00{date}%x00%s")
}

fn parse_commits(output: &[u8]) -> Result<Vec<GitCommit>, CoreError> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<_> = output
        .strip_suffix(b"\0")
        .ok_or(FAILED)?
        .split(|byte| *byte == 0)
        .collect();
    let (rows, remainder) = fields.as_chunks::<5>();
    if !remainder.is_empty() {
        return Err(FAILED);
    }
    rows.iter()
        .map(|fields| {
            let date = ascii(fields[3])?;
            chrono::DateTime::parse_from_rfc3339(date).map_err(|_| FAILED)?;
            Ok(GitCommit {
                id: oid(ascii(fields[0])?)?,
                parents: ascii(fields[1])?
                    .split_ascii_whitespace()
                    .map(oid)
                    .collect::<Result<_, _>>()?,
                author: metadata(fields[2], 256),
                date: date.to_owned(),
                subject: metadata(fields[4], 1_024),
                shallow: false,
            })
        })
        .collect()
}

fn metadata(field: &[u8], limit: usize) -> String {
    String::from_utf8_lossy(field)
        .chars()
        .take(limit)
        .map(|value| {
            if value.is_control() {
                '\u{fffd}'
            } else {
                value
            }
        })
        .collect()
}

// The pretty-format parent placeholder omits parents at a shallow boundary.
fn raw_parents(output: &[u8]) -> Result<BTreeMap<String, Vec<String>>, CoreError> {
    let mut records = BTreeMap::<String, Vec<String>>::new();
    let mut current = None;
    for line in output.split(|byte| *byte == b'\n') {
        if let Some(id) = line.strip_prefix(b"commit ") {
            let id = oid(ascii(id)?)?;
            records.insert(id.clone(), Vec::new());
            current = Some(id);
        } else if line.is_empty() {
            current = None;
        } else if let (Some(id), Some(parent)) = (&current, line.strip_prefix(b"parent ")) {
            records
                .get_mut(id)
                .ok_or(FAILED)?
                .push(oid(ascii(parent)?)?);
        }
    }
    Ok(records)
}

fn parse_changes(output: &[u8]) -> Result<GitChanges, CoreError> {
    let status = parse_status(output)?;
    let mut files = Vec::new();
    let mut truncated = false;
    let mut records = output
        .strip_suffix(b"\0")
        .ok_or(FAILED)?
        .split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        let (path, original, index, worktree, kind) = match record {
            [b'#' | b'!', b' ', ..] => continue,
            [b'?', b' ', path @ ..] => (path, None, None, None, GitChangeKind::Untracked),
            [
                record_kind @ (b'1' | b'2' | b'u'),
                b' ',
                index,
                worktree,
                b' ',
                ..,
            ] => {
                let field_count = match record_kind {
                    b'1' => 9,
                    b'2' => 10,
                    _ => 11,
                };
                let path = record
                    .splitn(field_count, |byte| *byte == b' ')
                    .nth(field_count - 1)
                    .ok_or(FAILED)?;
                let original = if *record_kind == b'2' {
                    Some(records.next().ok_or(FAILED)?)
                } else {
                    None
                };
                let kind = if *record_kind == b'u' {
                    GitChangeKind::Conflict
                } else {
                    GitChangeKind::Tracked
                };
                (path, original, code(*index)?, code(*worktree)?, kind)
            }
            _ => return Err(FAILED),
        };
        if files.len() == FILES {
            truncated = true;
        } else {
            files.push(GitChange {
                path: String::from_utf8_lossy(path).into_owned(),
                original_path: original.map(|path| String::from_utf8_lossy(path).into_owned()),
                index,
                worktree,
                kind,
            });
        }
    }
    Ok(GitChanges {
        status,
        files,
        truncated,
    })
}

fn code(byte: u8) -> Result<Option<String>, CoreError> {
    match byte {
        b'.' => Ok(None),
        b'M' | b'T' | b'A' | b'D' | b'R' | b'C' | b'U' => Ok(Some(char::from(byte).to_string())),
        _ => Err(FAILED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unfinished_shallow_check_leaves_every_day_uncertain() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let missing = GitInspector::discover()
            .missing_through(folder.path(), "HEAD\n", today, Instant::now())
            .await;
        assert_eq!(missing, Some(today));
    }

    #[test]
    fn parses_nul_delimited_paths_without_breaking_tabs_and_newlines() {
        let changes = parse_changes(
            concat!(
                "# branch.oid (initial)\0# branch.head main\0",
                "2 R. N... 100644 100644 100644 abc def R100 new\tname\n.txt\0old\tname\n.txt\0",
                "u UU N... 100644 100644 100644 100644 abc def ghi conflict file\0",
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(changes.files[0].path, "new\tname\n.txt");
        assert_eq!(
            changes.files[0].original_path.as_deref(),
            Some("old\tname\n.txt")
        );
        assert_eq!(changes.files[1].path, "conflict file");
        assert_eq!(changes.files[1].kind, GitChangeKind::Conflict);
    }
}
