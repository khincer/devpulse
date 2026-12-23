use super::SqliteProjectRepository;
use async_trait::async_trait;
use devpulse_core::*;
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;
fn err(_: sqlx::Error) -> PlanningError {
    PlanningError::Storage
}
fn json<T: serde::Serialize>(x: &T) -> Result<String, PlanningError> {
    serde_json::to_string(x).map_err(|_| PlanningError::Storage)
}
fn decode<T: serde::de::DeserializeOwned>(s: String) -> Result<T, PlanningError> {
    serde_json::from_str(&s).map_err(|_| PlanningError::Storage)
}
fn utc(s: &str) -> Result<String, PlanningError> {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| {
            d.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .map_err(|_| PlanningError::InvalidInput)
}
async fn project(c: &mut SqliteConnection, p: Uuid) -> Result<(), PlanningError> {
    if sqlx::query_scalar::<_, i64>("SELECT 1 FROM projects WHERE id=?")
        .bind(p.to_string())
        .fetch_optional(c)
        .await
        .map_err(err)?
        .is_none()
    {
        return Err(PlanningError::ProjectNotFound);
    }
    Ok(())
}
async fn task(c: &mut SqliteConnection, p: Uuid, id: Uuid) -> Result<ProjectTask, PlanningError> {
    let s = sqlx::query_scalar("SELECT payload FROM project_tasks WHERE project_id=? AND id=?")
        .bind(p.to_string())
        .bind(id.to_string())
        .fetch_optional(c)
        .await
        .map_err(err)?
        .ok_or(PlanningError::ItemNotFound)?;
    decode(s)
}
async fn save(
    c: &mut SqliteConnection,
    p: Uuid,
    id: Option<Uuid>,
    rev: Option<i32>,
    mut input: TaskInput,
    now: String,
) -> Result<ProjectTask, PlanningError> {
    input.validate()?;
    project(c, p).await?;
    let now = utc(&now)?;
    input.title = input.title.trim().into();
    if let Some(m) = input.milestone_id
        && sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM project_milestones WHERE project_id=? AND id=?",
        )
        .bind(p.to_string())
        .bind(m.to_string())
        .fetch_optional(&mut *c)
        .await
        .map_err(err)?
        .is_none()
    {
        return Err(PlanningError::InvalidInput);
    }
    let old = match (id, rev) {
        (Some(id), Some(r)) => {
            let t = task(c, p, id).await?;
            if t.revision != r {
                return Err(PlanningError::Conflict);
            }
            Some(t)
        }
        (None, None) => None,
        _ => return Err(PlanningError::InvalidInput),
    };
    if input.status == TaskStatus::Done {
        input.reminder = None
    }
    let previous_at = old
        .as_ref()
        .and_then(|o| o.input.reminder.as_ref())
        .map(|r| utc(&r.at))
        .transpose()?;
    let next_at = input.reminder.as_ref().map(|r| utc(&r.at)).transpose()?;
    let changed = previous_at != next_at;
    let t = ProjectTask {
        id: id.unwrap_or_else(Uuid::new_v4),
        project_id: p,
        revision: old.as_ref().map_or(Ok(1), |t| {
            t.revision.checked_add(1).ok_or(PlanningError::Conflict)
        })?,
        created_at: old.as_ref().map_or(now.clone(), |t| t.created_at.clone()),
        updated_at: now,
        input,
    };
    sqlx::query("INSERT INTO project_tasks(id,project_id,milestone_id,revision,payload) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET milestone_id=excluded.milestone_id,revision=excluded.revision,payload=excluded.payload").bind(t.id.to_string()).bind(p.to_string()).bind(t.input.milestone_id.map(|x|x.to_string())).bind(t.revision).bind(json(&t)?).execute(&mut *c).await.map_err(err)?;
    if changed {
        let r = sqlx::query_scalar::<_, i32>("SELECT revision FROM task_reminders WHERE task_id=?")
            .bind(t.id.to_string())
            .fetch_optional(&mut *c)
            .await
            .map_err(err)?
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(PlanningError::Conflict)?;
        let at = t.input.reminder.as_ref().map(|r| utc(&r.at)).transpose()?;
        sqlx::query("INSERT INTO task_reminders(task_id,revision,at) VALUES(?,?,?) ON CONFLICT(task_id) DO UPDATE SET revision=excluded.revision,at=excluded.at").bind(t.id.to_string()).bind(r).bind(at).execute(c).await.map_err(err)?;
    }
    Ok(t)
}
async fn occurrence(
    c: &mut SqliteConnection,
    id: Uuid,
) -> Result<ReminderOccurrence, PlanningError> {
    let s=sqlx::query_scalar("SELECT o.payload FROM reminder_occurrences o JOIN task_reminders r ON r.task_id=o.task_id AND r.revision=o.revision WHERE o.id=? AND o.acknowledged=0 AND r.at IS NOT NULL").bind(id.to_string()).fetch_optional(c).await.map_err(err)?.ok_or(PlanningError::Conflict)?;
    decode(s)
}
#[async_trait]
impl PlanningRepository for SqliteProjectRepository {
    async fn get_project_plan(&self, p: Uuid) -> Result<ProjectPlan, PlanningError> {
        let mut tx = self.pool.begin().await.map_err(err)?;
        project(&mut tx, p).await?;
        let mut tasks: Vec<ProjectTask> =
            sqlx::query_scalar::<_, String>("SELECT payload FROM project_tasks WHERE project_id=?")
                .bind(p.to_string())
                .fetch_all(&mut *tx)
                .await
                .map_err(err)?
                .into_iter()
                .map(decode)
                .collect::<Result<_, _>>()?;
        let mut milestones: Vec<ProjectMilestone> = sqlx::query_scalar::<_, String>(
            "SELECT payload FROM project_milestones WHERE project_id=?",
        )
        .bind(p.to_string())
        .fetch_all(&mut *tx)
        .await
        .map_err(err)?
        .into_iter()
        .map(decode)
        .collect::<Result<_, _>>()?;
        tasks.sort_by_key(|t| (t.created_at.clone(), t.id));
        milestones.sort_by_key(|m| (m.input.position, m.id));
        Ok(ProjectPlan { tasks, milestones })
    }
    async fn save_project_task(
        &self,
        p: Uuid,
        id: Option<Uuid>,
        r: Option<i32>,
        input: TaskInput,
        now: String,
    ) -> Result<ProjectTask, PlanningError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(err)?;
        let t = save(&mut tx, p, id, r, input, now).await?;
        tx.commit().await.map_err(err)?;
        Ok(t)
    }
    async fn delete_project_task(&self, p: Uuid, id: Uuid, r: i32) -> Result<(), PlanningError> {
        let n = sqlx::query("DELETE FROM project_tasks WHERE project_id=? AND id=? AND revision=?")
            .bind(p.to_string())
            .bind(id.to_string())
            .bind(r)
            .execute(&self.pool)
            .await
            .map_err(err)?
            .rows_affected();
        if n == 0 {
            Err(PlanningError::Conflict)
        } else {
            Ok(())
        }
    }
    async fn save_project_milestone(
        &self,
        p: Uuid,
        id: Option<Uuid>,
        r: Option<i32>,
        mut input: MilestoneInput,
    ) -> Result<ProjectMilestone, PlanningError> {
        input.validate()?;
        input.title = input.title.trim().into();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(err)?;
        project(&mut tx, p).await?;
        let revision = match (id, r) {
            (None, None) => 1,
            (Some(id), Some(r)) => {
                let old = sqlx::query_scalar::<_, i32>(
                    "SELECT revision FROM project_milestones WHERE project_id=? AND id=?",
                )
                .bind(p.to_string())
                .bind(id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(err)?
                .ok_or(PlanningError::ItemNotFound)?;
                if old != r {
                    return Err(PlanningError::Conflict);
                }
                r.checked_add(1).ok_or(PlanningError::Conflict)?
            }
            _ => return Err(PlanningError::InvalidInput),
        };
        let m = ProjectMilestone {
            id: id.unwrap_or_else(Uuid::new_v4),
            project_id: p,
            revision,
            input,
        };
        sqlx::query("INSERT INTO project_milestones VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,payload=excluded.payload").bind(m.id.to_string()).bind(p.to_string()).bind(revision).bind(json(&m)?).execute(&mut *tx).await.map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(m)
    }
    async fn delete_project_milestone(
        &self,
        p: Uuid,
        id: Uuid,
        r: i32,
    ) -> Result<(), PlanningError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(err)?;
        let old = sqlx::query_scalar::<_, i32>(
            "SELECT revision FROM project_milestones WHERE project_id=? AND id=?",
        )
        .bind(p.to_string())
        .bind(id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(err)?
        .ok_or(PlanningError::ItemNotFound)?;
        if old != r {
            return Err(PlanningError::Conflict);
        }
        let rows = sqlx::query_scalar::<_, String>(
            "SELECT payload FROM project_tasks WHERE project_id=? AND milestone_id=?",
        )
        .bind(p.to_string())
        .bind(id.to_string())
        .fetch_all(&mut *tx)
        .await
        .map_err(err)?;
        for s in rows {
            let mut t: ProjectTask = decode(s)?;
            t.input.milestone_id = None;
            t.revision = t.revision.checked_add(1).ok_or(PlanningError::Conflict)?;
            sqlx::query(
                "UPDATE project_tasks SET milestone_id=NULL,revision=?,payload=? WHERE id=?",
            )
            .bind(t.revision)
            .bind(json(&t)?)
            .bind(t.id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(err)?;
        }
        sqlx::query("DELETE FROM project_milestones WHERE id=?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(())
    }
    async fn process_due_reminders(&self, now: String) -> Result<u32, PlanningError> {
        let now = utc(&now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(err)?;
        let rows=sqlx::query("SELECT t.payload,r.revision,r.at FROM task_reminders r JOIN project_tasks t ON t.id=r.task_id WHERE r.at<=? AND NOT EXISTS(SELECT 1 FROM reminder_occurrences o WHERE o.task_id=r.task_id AND o.revision=r.revision) ORDER BY r.at,t.id LIMIT 100").bind(&now).fetch_all(&mut *tx).await.map_err(err)?;
        let n = rows.len() as u32;
        for row in rows {
            let t: ProjectTask = decode(row.get(0))?;
            let o = ReminderOccurrence {
                id: Uuid::new_v4(),
                project_id: t.project_id,
                task_id: t.id,
                reminder_revision: row.get(1),
                title: t.input.title,
                scheduled_at: row.get(2),
                processed_at: now.clone(),
                acknowledged_at: None,
                actionable: true,
            };
            sqlx::query(
                "INSERT INTO reminder_occurrences(id,task_id,revision,payload) VALUES(?,?,?,?)",
            )
            .bind(o.id.to_string())
            .bind(t.id.to_string())
            .bind(o.reminder_revision)
            .bind(json(&o)?)
            .execute(&mut *tx)
            .await
            .map_err(err)?;
        }
        tx.commit().await.map_err(err)?;
        Ok(n)
    }
    async fn list_reminder_inbox(&self) -> Result<Vec<ReminderOccurrence>, PlanningError> {
        let mut rows:Vec<ReminderOccurrence>=sqlx::query_scalar::<_,String>("SELECT o.payload FROM reminder_occurrences o JOIN task_reminders r ON r.task_id=o.task_id AND r.revision=o.revision WHERE o.acknowledged=0 AND r.at IS NOT NULL").fetch_all(&self.pool).await.map_err(err)?.into_iter().map(decode).collect::<Result<_,_>>()?;
        rows.sort_by_key(|o| (o.scheduled_at.clone(), o.id));
        Ok(rows)
    }
    async fn dismiss_reminder(&self, id: Uuid, now: String) -> Result<(), PlanningError> {
        utc(&now)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(err)?;
        let mut o = occurrence(&mut tx, id).await?;
        o.acknowledged_at = Some(now);
        o.actionable = false;
        sqlx::query("UPDATE reminder_occurrences SET acknowledged=1,payload=? WHERE id=?")
            .bind(json(&o)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(())
    }
    async fn snooze_reminder(
        &self,
        id: Uuid,
        input: ReminderInput,
        now: String,
    ) -> Result<ProjectTask, PlanningError> {
        input.validate()?;
        if utc(&input.at)? <= utc(&now)? {
            return Err(PlanningError::InvalidInput);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(err)?;
        let mut o = occurrence(&mut tx, id).await?;
        let t = task(&mut tx, o.project_id, o.task_id).await?;
        let mut i = t.input;
        i.reminder = Some(input);
        let next = save(
            &mut tx,
            t.project_id,
            Some(t.id),
            Some(t.revision),
            i,
            now.clone(),
        )
        .await?;
        o.acknowledged_at = Some(now);
        o.actionable = false;
        sqlx::query("UPDATE reminder_occurrences SET acknowledged=1,payload=? WHERE id=?")
            .bind(json(&o)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(next)
    }
}
