use std::path::Path;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use devpulse_core::{CoreError, Project, ProjectRepository, ProjectSnapshot};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use uuid::Uuid;

pub struct SqliteProjectRepository {
    pool: SqlitePool,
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
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await
        .map_err(storage)?;
        sqlx::migrate!()
            .run(&pool)
            .await
            .map_err(|_| CoreError::Storage)?;
        Ok(Self { pool })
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

    async fn set_trust(&self, id: Uuid, trusted: bool) -> Result<Project, CoreError> {
        sqlx::query_as(
            "UPDATE projects SET trusted = ? WHERE id = ? RETURNING id, name, root_path, trusted",
        )
        .bind(trusted)
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        .map(decode_project)
        .ok_or(CoreError::ProjectNotFound)?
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
        .map(|(snapshot_id, captured_at, git_json)| {
            Ok(ProjectSnapshot {
                id: snapshot_id.parse().map_err(|_| CoreError::Storage)?,
                project_id: id,
                captured_at: DateTime::parse_from_rfc3339(&captured_at)
                    .map_err(|_| CoreError::Storage)?
                    .with_timezone(&Utc),
                git: serde_json::from_str(&git_json).map_err(|_| CoreError::Storage)?,
            })
        })
        .collect()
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
