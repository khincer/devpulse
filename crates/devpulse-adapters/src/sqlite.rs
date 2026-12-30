use std::path::Path;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use devpulse_core::{
    CodingSession, CoreError, DEPLOYMENT_CACHE_LIMIT, DeployProvider, DeploymentRecord,
    DeploymentRepository, MONITOR_HISTORY_LIMIT, MonitorRecord, MonitorRepository, Project,
    ProjectRepository, ProjectSnapshot, TERRAFORM_HISTORY_LIMIT, TerraformCounts, TerraformOutcome,
    TerraformRepository, TerraformRun,
};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use uuid::Uuid;

use erasure::{ErasingWrite, empty_log};

const PROJECT_NOTE_LIMIT: usize = 2_000;
const SHARED_AGENT_PROJECT_FETCH_LIMIT: u32 = 51; // A 50-project page plus a lookahead row.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedAgentProject {
    pub project_id: Uuid,
    pub display_name: String,
}

#[derive(Clone)]
pub struct SqliteProjectRepository {
    pool: SqlitePool,
}

fn decode_snapshot(
    project_id: Uuid,
    (id, captured_at, git_json): (String, String, String),
) -> Result<ProjectSnapshot, CoreError> {
    Ok(ProjectSnapshot {
        id: id.parse().map_err(|_| CoreError::Storage)?,
        project_id,
        captured_at: DateTime::parse_from_rfc3339(&captured_at)
            .map_err(|_| CoreError::Storage)?
            .with_timezone(&Utc),
        git: serde_json::from_str(&git_json).map_err(|_| CoreError::Storage)?,
    })
}

impl SqliteProjectRepository {
    pub async fn open(path: &Path) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|_| CoreError::Storage)?;
        }
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                // Sessions hold prompts and file content that must be gone once deleted. FAST
                // would leave it in freed pages.
                .pragma("secure_delete", "ON"),
        )
        .await
        .map_err(storage)?;
        sqlx::migrate!()
            .run(&pool)
            .await
            .map_err(|_| CoreError::Storage)?;
        // A reader may have kept deleted text in the log when it was removed.
        empty_log(&pool.connect_options()).await;
        Ok(Self { pool })
    }

    /// Unknown, untrusted, and unshared projects all return false.
    pub async fn get_project_agent_sharing(&self, id: Uuid) -> Result<bool, CoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM projects
                 JOIN agent_project_sharing ON agent_project_sharing.project_id = projects.id
                 WHERE projects.id = ? AND projects.trusted = 1
             )",
        )
        .bind(id.to_string())
        .fetch_one(&self.pool)
        .await
        .map_err(storage)
    }

    pub async fn set_project_agent_sharing(
        &self,
        id: Uuid,
        shared: bool,
    ) -> Result<bool, CoreError> {
        let id = id.to_string();
        // Lock out concurrent root and trust changes before reading trust.
        let mut transaction = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let trusted: bool = sqlx::query_scalar("SELECT trusted FROM projects WHERE id = ?")
            .bind(&id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(storage)?
            .ok_or(CoreError::ProjectNotFound)?;

        if shared {
            if !trusted {
                return Err(CoreError::NotTrusted);
            }
            sqlx::query(
                "INSERT INTO agent_project_sharing (project_id, generation) VALUES (?, ?)
                 ON CONFLICT(project_id) DO NOTHING",
            )
            .bind(id)
            .bind(Uuid::new_v4().to_string())
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        } else {
            sqlx::query("DELETE FROM agent_project_sharing WHERE project_id = ?")
                .bind(id)
                .execute(&mut *transaction)
                .await
                .map_err(storage)?;
        }

        transaction.commit().await.map_err(storage)?;
        Ok(shared)
    }

    pub async fn list_shared_agent_projects(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<SharedAgentProject>, CoreError> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT sharing.project_id, projects.name
             FROM agent_project_sharing AS sharing
             JOIN projects ON projects.id = sharing.project_id
             WHERE sharing.project_id > ? AND projects.trusted = 1
             ORDER BY sharing.project_id LIMIT ?",
        )
        .bind(after.map(|id| id.to_string()).unwrap_or_default())
        .bind(i64::from(limit.min(SHARED_AGENT_PROJECT_FETCH_LIMIT)))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .into_iter()
        .map(|(id, display_name)| {
            Ok(SharedAgentProject {
                project_id: id.parse().map_err(|_| CoreError::Storage)?,
                display_name,
            })
        })
        .collect()
    }

    /// Returns the latest snapshot saved under the project's current sharing grant.
    pub async fn get_agent_snapshot(&self, id: Uuid) -> Result<Option<ProjectSnapshot>, CoreError> {
        sqlx::query_as::<_, (String, String, String)>(
            "SELECT snapshots.id, snapshots.captured_at, snapshots.git_json
             FROM project_snapshots AS snapshots
             JOIN agent_project_sharing AS sharing ON sharing.project_id = snapshots.project_id
                 AND sharing.generation = snapshots.agent_sharing_generation
             JOIN projects ON projects.id = sharing.project_id
             WHERE snapshots.project_id = ? AND projects.trusted = 1
             ORDER BY snapshots.captured_at DESC, snapshots.rowid DESC LIMIT 1",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        .map(|row| decode_snapshot(id, row))
        .transpose()
    }

    /// Returns at most eight monitor observations saved under the current sharing grant.
    pub async fn list_agent_monitor_observations(
        &self,
        id: Uuid,
    ) -> Result<Vec<MonitorRecord>, CoreError> {
        sqlx::query_scalar::<_, String>(
            "SELECT history.record_json
             FROM project_monitor_history AS history
             JOIN agent_project_sharing AS sharing ON sharing.project_id = history.project_id
                 AND sharing.generation = history.agent_sharing_generation
             JOIN projects ON projects.id = sharing.project_id
             WHERE history.project_id = ? AND projects.trusted = 1
             ORDER BY history.checked_at DESC, history.id DESC LIMIT 8",
        )
        .bind(id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .into_iter()
        .map(|json| serde_json::from_str(&json).map_err(|_| CoreError::Storage))
        .collect()
    }

    pub async fn get_project_note(&self, project_id: Uuid) -> Result<Option<String>, CoreError> {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT project_notes.note FROM projects
             LEFT JOIN project_notes ON projects.id = project_notes.project_id
             WHERE projects.id = ?",
        )
        .bind(project_id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        .ok_or(CoreError::ProjectNotFound)
    }

    pub async fn save_project_note(
        &self,
        project_id: Uuid,
        text: &str,
    ) -> Result<Option<String>, CoreError> {
        if text.chars().take(PROJECT_NOTE_LIMIT + 1).count() > PROJECT_NOTE_LIMIT {
            return Err(CoreError::ProjectNoteTooLong);
        }

        let project_id = project_id.to_string();
        if !text.trim().is_empty() {
            return sqlx::query_scalar::<_, String>(
                "INSERT INTO project_notes (project_id, note)
                 SELECT id, ? FROM projects WHERE id = ?
                 ON CONFLICT(project_id) DO UPDATE SET note = excluded.note
                 RETURNING note",
            )
            .bind(text)
            .bind(project_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(Some)
            .ok_or(CoreError::ProjectNotFound);
        }

        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query("DELETE FROM project_notes WHERE project_id = ?")
            .bind(&project_id)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM projects WHERE id = ?")
            .bind(project_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(storage)?
            .ok_or(CoreError::ProjectNotFound)?;
        transaction.commit().await.map_err(storage)?;
        Ok(None)
    }
}

#[async_trait]
impl ProjectRepository for SqliteProjectRepository {
    async fn insert_project(&self, project: &Project) -> Result<(), CoreError> {
        let path = project
            .root_path
            .to_str()
            .ok_or(CoreError::InvalidProjectFolder)?;
        let result = sqlx::query(
            "INSERT INTO projects (id, name, root_path, trusted) VALUES (?, ?, ?, ?)
             ON CONFLICT(root_path) DO NOTHING",
        )
        .bind(project.id.to_string())
        .bind(&project.name)
        .bind(path)
        .bind(project.trusted)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::AlreadyRegistered);
        }
        Ok(())
    }

    async fn project(&self, id: Uuid) -> Result<Option<Project>, CoreError> {
        sqlx::query_as("SELECT id, name, root_path, trusted FROM projects WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(decode_project)
            .transpose()
    }

    async fn list_projects(&self) -> Result<Vec<Project>, CoreError> {
        sqlx::query_as("SELECT id, name, root_path, trusted FROM projects ORDER BY name, id")
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .into_iter()
            .map(decode_project)
            .collect()
    }

    async fn relocate_project(&self, id: Uuid, root: &Path) -> Result<Project, CoreError> {
        let root = root.to_str().ok_or(CoreError::InvalidProjectFolder)?;
        let mut transaction = ErasingWrite::begin(&self.pool).await.map_err(storage)?;
        let project = sqlx::query_as(
            "UPDATE projects
             SET trusted = CASE WHEN root_path = ?1 THEN trusted ELSE 0 END, root_path = ?1
             WHERE id = ?2 RETURNING id, name, root_path, trusted",
        )
        .bind(root)
        .bind(id.to_string())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| {
            if error
                .as_database_error()
                .is_some_and(|error| error.is_unique_violation())
            {
                CoreError::AlreadyRegistered
            } else {
                storage(error)
            }
        })?
        .map(decode_project)
        .ok_or(CoreError::ProjectNotFound)??;
        transaction.commit().await.map_err(storage)?;
        Ok(project)
    }

    async fn remove_project(&self, id: Uuid) -> Result<(), CoreError> {
        // The write lock keeps a session from starting between the check and the delete.
        let mut transaction = ErasingWrite::begin(&self.pool).await.map_err(storage)?;
        let sessions: Vec<String> =
            sqlx::query_scalar("SELECT payload FROM coding_sessions WHERE project_id = ?")
                .bind(id.to_string())
                .fetch_all(&mut *transaction)
                .await
                .map_err(storage)?;
        for payload in sessions {
            let session: CodingSession =
                serde_json::from_str(&payload).map_err(|_| CoreError::Storage)?;
            if !session.state.is_settled() {
                return Err(CoreError::ProjectSessionsActive);
            }
        }
        let removed = sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id.to_string())
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        if removed.rows_affected() == 0 {
            return Err(CoreError::ProjectNotFound);
        }
        transaction.sessions_removed();
        transaction.commit().await.map_err(storage)
    }

    async fn set_trust(&self, id: Uuid, trusted: bool) -> Result<Project, CoreError> {
        let mut transaction = ErasingWrite::begin(&self.pool).await.map_err(storage)?;
        let project = sqlx::query_as(
            "UPDATE projects SET trusted = ? WHERE id = ? RETURNING id, name, root_path, trusted",
        )
        .bind(trusted)
        .bind(id.to_string())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?
        .map(decode_project)
        .ok_or(CoreError::ProjectNotFound)??;
        transaction.commit().await.map_err(storage)?;
        Ok(project)
    }

    async fn insert_snapshot(&self, snapshot: &ProjectSnapshot) -> Result<(), CoreError> {
        let project_id = snapshot.project_id.to_string();
        let git_json = serde_json::to_string(&snapshot.git).map_err(|_| CoreError::Storage)?;
        let mut transaction = self.pool.begin().await.map_err(storage)?;

        sqlx::query(
            "INSERT INTO project_snapshots (id, project_id, captured_at, git_json) VALUES (?, ?, ?, ?)",
        )
        .bind(snapshot.id.to_string())
        .bind(&project_id)
        .bind(snapshot.captured_at.to_rfc3339_opts(SecondsFormat::Nanos, true))
        .bind(git_json)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;

        sqlx::query(
            "DELETE FROM project_snapshots WHERE rowid IN (
                 SELECT rowid FROM project_snapshots WHERE project_id = ?
                 ORDER BY captured_at DESC, rowid DESC LIMIT -1 OFFSET 100
             )",
        )
        .bind(project_id)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;

        transaction.commit().await.map_err(storage)
    }

    async fn list_snapshots(&self, id: Uuid) -> Result<Vec<ProjectSnapshot>, CoreError> {
        sqlx::query_as::<_, (String, String, String)>(
            "SELECT id, captured_at, git_json FROM project_snapshots WHERE project_id = ?
             ORDER BY captured_at DESC, rowid DESC",
        )
        .bind(id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .into_iter()
        .map(|row| decode_snapshot(id, row))
        .collect()
    }
}

#[async_trait]
impl DeploymentRepository for SqliteProjectRepository {
    async fn list_deployments(&self, project_id: Uuid) -> Result<Vec<DeploymentRecord>, CoreError> {
        sqlx::query_as::<_, DeploymentRow>(
            "SELECT provider, external_id, title, state, occurred_at, environment, revision, url
             FROM deployments WHERE project_id = ?
             ORDER BY occurred_at DESC, provider, external_id LIMIT ?",
        )
        .bind(project_id.to_string())
        .bind(DEPLOYMENT_CACHE_LIMIT as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .into_iter()
        .map(DeploymentRecord::try_from)
        .collect()
    }

    async fn merge_deployments(
        &self,
        project_id: Uuid,
        deployments: &[DeploymentRecord],
    ) -> Result<(), CoreError> {
        let project_id = project_id.to_string();
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        for record in deployments {
            sqlx::query(
                "INSERT INTO deployments (id, project_id, provider, external_id, title, state,
                 occurred_at, environment, revision, url) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(project_id, provider, external_id) DO UPDATE SET
                 title = excluded.title, state = excluded.state, occurred_at = excluded.occurred_at,
                 environment = excluded.environment, revision = excluded.revision, url = excluded.url
                 WHERE excluded.occurred_at > deployments.occurred_at
                    OR (excluded.occurred_at = deployments.occurred_at
                        AND (excluded.state <> 'unknown' OR deployments.state = 'unknown'))",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&project_id)
            .bind(record.provider.as_str())
            .bind(&record.external_id)
            .bind(&record.title)
            .bind(&record.state)
            .bind(record.occurred_at.to_rfc3339_opts(SecondsFormat::Nanos, true))
            .bind(record.environment.as_deref())
            .bind(record.revision.as_deref())
            .bind(record.url.as_deref())
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        }
        sqlx::query(
            "DELETE FROM deployments WHERE rowid IN (
                SELECT rowid FROM deployments WHERE project_id = ?
                ORDER BY occurred_at DESC, provider, external_id LIMIT -1 OFFSET ?
             )",
        )
        .bind(project_id)
        .bind(DEPLOYMENT_CACHE_LIMIT as i64)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;

        transaction.commit().await.map_err(storage)
    }
}

#[async_trait]
impl MonitorRepository for SqliteProjectRepository {
    async fn list_monitor_history(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<MonitorRecord>, CoreError> {
        sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM project_monitor_history WHERE project_id = ?
             ORDER BY checked_at DESC, id DESC LIMIT ?",
        )
        .bind(project_id.to_string())
        .bind(MONITOR_HISTORY_LIMIT as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .into_iter()
        .map(|json| serde_json::from_str(&json).map_err(|_| CoreError::Storage))
        .collect()
    }

    async fn append_monitor_history(
        &self,
        project_id: Uuid,
        records: &[MonitorRecord],
    ) -> Result<(), CoreError> {
        let project_id = project_id.to_string();
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        for record in records {
            let json = serde_json::to_string(record).map_err(|_| CoreError::Storage)?;
            sqlx::query(
                "INSERT INTO project_monitor_history (project_id, checked_at, record_json)
                 VALUES (?, ?, ?)",
            )
            .bind(&project_id)
            .bind(
                record
                    .checked_at
                    .to_rfc3339_opts(SecondsFormat::Nanos, true),
            )
            .bind(json)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        }
        sqlx::query(
            "DELETE FROM project_monitor_history WHERE id IN (
                SELECT id FROM project_monitor_history WHERE project_id = ?
                ORDER BY checked_at DESC, id DESC LIMIT -1 OFFSET ?
             )",
        )
        .bind(project_id)
        .bind(MONITOR_HISTORY_LIMIT as i64)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;

        transaction.commit().await.map_err(storage)
    }
}

#[async_trait]
impl TerraformRepository for SqliteProjectRepository {
    async fn list_terraform_runs(&self, project_id: Uuid) -> Result<Vec<TerraformRun>, CoreError> {
        sqlx::query_as::<_, TerraformRunRow>(
            "SELECT id, state, working_directory, started_at, finished_at, add_count, change_count, remove_count, import_count
             FROM terraform_runs WHERE project_id = ? AND preview_metadata = 1
             ORDER BY started_at DESC, rowid DESC LIMIT ?",
        )
        .bind(project_id.to_string())
        .bind(TERRAFORM_HISTORY_LIMIT as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .into_iter()
        .map(TerraformRun::try_from)
        .collect()
    }

    async fn append_terraform_run(
        &self,
        project_id: Uuid,
        run: &TerraformRun,
    ) -> Result<(), CoreError> {
        if !run.is_valid() {
            return Err(CoreError::Storage);
        }
        let project_id = project_id.to_string();
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query(
            "INSERT INTO terraform_runs (id, project_id, workspace, action, state,
                working_directory, started_at, finished_at, preview_metadata, add_count, change_count, remove_count, import_count)
             VALUES (?, ?, '', 'plan', ?, ?, ?, ?, 1, ?, ?, ?, ?)",
        )
        .bind(run.id.to_string())
        .bind(&project_id)
        .bind(run.outcome.as_str())
        .bind(run.working_directory.as_deref())
        .bind(run.started_at.to_rfc3339_opts(SecondsFormat::Nanos, true))
        .bind(run.finished_at.to_rfc3339_opts(SecondsFormat::Nanos, true))
        .bind(run.counts.map(|counts| counts.add))
        .bind(run.counts.map(|counts| counts.change))
        .bind(run.counts.map(|counts| counts.remove))
        .bind(run.counts.map(|counts| counts.import))
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        sqlx::query(
            "DELETE FROM terraform_runs WHERE rowid IN (
                SELECT rowid FROM terraform_runs WHERE project_id = ? AND preview_metadata = 1
                ORDER BY started_at DESC, rowid DESC LIMIT -1 OFFSET ?
             )",
        )
        .bind(project_id)
        .bind(TERRAFORM_HISTORY_LIMIT as i64)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)
    }

    async fn terraform_directory(&self, project_id: Uuid) -> Result<Option<String>, CoreError> {
        sqlx::query_scalar("SELECT directory FROM terraform_directories WHERE project_id = ?")
            .bind(project_id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)
    }

    async fn save_terraform_directory(
        &self,
        project_id: Uuid,
        directory: &str,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO terraform_directories (project_id, directory) VALUES (?, ?)
             ON CONFLICT(project_id) DO UPDATE SET directory = excluded.directory",
        )
        .bind(project_id.to_string())
        .bind(directory)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct TerraformRunRow {
    id: String,
    state: String,
    working_directory: Option<String>,
    started_at: String,
    finished_at: String,
    add_count: Option<u32>,
    change_count: Option<u32>,
    remove_count: Option<u32>,
    import_count: Option<u32>,
}

impl TryFrom<TerraformRunRow> for TerraformRun {
    type Error = CoreError;

    fn try_from(row: TerraformRunRow) -> Result<Self, Self::Error> {
        let counts = match (
            row.add_count,
            row.change_count,
            row.remove_count,
            row.import_count,
        ) {
            (Some(add), Some(change), Some(remove), Some(import)) => Some(TerraformCounts {
                add,
                change,
                remove,
                import,
            }),
            (None, None, None, None) => None,
            _ => return Err(CoreError::Storage),
        };
        let timestamp = |value: &str| {
            DateTime::parse_from_rfc3339(value)
                .map(|time| time.with_timezone(&Utc))
                .map_err(|_| CoreError::Storage)
        };
        let run = Self {
            id: row.id.parse().map_err(|_| CoreError::Storage)?,
            outcome: TerraformOutcome::parse(&row.state).ok_or(CoreError::Storage)?,
            counts,
            working_directory: row.working_directory,
            started_at: timestamp(&row.started_at)?,
            finished_at: timestamp(&row.finished_at)?,
        };
        run.is_valid().then_some(run).ok_or(CoreError::Storage)
    }
}

#[derive(sqlx::FromRow)]
struct DeploymentRow {
    provider: String,
    external_id: String,
    title: String,
    state: String,
    occurred_at: String,
    environment: Option<String>,
    revision: Option<String>,
    url: Option<String>,
}

impl TryFrom<DeploymentRow> for DeploymentRecord {
    type Error = CoreError;

    fn try_from(row: DeploymentRow) -> Result<Self, Self::Error> {
        let provider = DeployProvider::ALL
            .into_iter()
            .find(|provider| provider.as_str() == row.provider)
            .ok_or(CoreError::Storage)?;
        let occurred_at = DateTime::parse_from_rfc3339(&row.occurred_at)
            .map_err(|_| CoreError::Storage)?
            .with_timezone(&Utc);
        Ok(Self {
            provider,
            title: if row.title.is_empty() {
                row.external_id.clone()
            } else {
                row.title
            },
            external_id: row.external_id,
            state: row.state,
            occurred_at,
            environment: row.environment,
            revision: row.revision,
            url: row.url,
        })
    }
}

fn decode_project(
    (id, name, root_path, trusted): (String, String, String, bool),
) -> Result<Project, CoreError> {
    Ok(Project {
        id: id.parse().map_err(|_| CoreError::Storage)?,
        name,
        root_path: root_path.into(),
        trusted,
    })
}

fn storage(_: sqlx::Error) -> CoreError {
    CoreError::Storage
}

mod erasure;
mod planning;

mod sessions;
