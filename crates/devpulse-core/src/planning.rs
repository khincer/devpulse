use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
macro_rules! model { ($($item:item)*) => {$(
#[cfg_attr(feature="specta", derive(specta::Type))]
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
$item)*}; }
model! {
#[serde(rename_all="snake_case")] pub enum TaskStatus {Todo,InProgress,Blocked,Done}
#[serde(rename_all="snake_case")] pub enum MilestoneState {Planned,InProgress,Done}
pub struct ReminderInput {pub at:String,pub zone:String,pub offset_minutes:i32}
pub struct TaskInput {pub title:String,pub details:String,pub status:TaskStatus,pub due_date:Option<String>,pub milestone_id:Option<Uuid>,pub reminder:Option<ReminderInput>}
pub struct ProjectTask {pub id:Uuid,pub project_id:Uuid,pub revision:i32,pub created_at:String,pub updated_at:String,pub input:TaskInput}
pub struct MilestoneInput {pub title:String,pub target_date:Option<String>,pub state:MilestoneState,pub position:i32}
pub struct ProjectMilestone {pub id:Uuid,pub project_id:Uuid,pub revision:i32,pub input:MilestoneInput}
pub struct ProjectPlan {pub tasks:Vec<ProjectTask>,pub milestones:Vec<ProjectMilestone>}
pub struct ReminderOccurrence {pub id:Uuid,pub project_id:Uuid,pub task_id:Uuid,pub reminder_revision:i32,pub title:String,pub scheduled_at:String,pub processed_at:String,pub acknowledged_at:Option<String>,pub actionable:bool}
#[serde(rename_all="snake_case")] pub enum PlanningError {ProjectNotFound,ItemNotFound,InvalidInput,Conflict,Storage}
}
fn title(s: &str) -> bool {
    !s.trim().is_empty() && s.trim().chars().count() <= 200
}
fn date(s: &Option<String>) -> bool {
    s.as_ref().is_none_or(|s| {
        s.len() == 10
            && s.is_ascii()
            && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
            && &s[0..4] != "0000"
    })
}
impl ReminderInput {
    pub fn validate(&self) -> Result<(), PlanningError> {
        let d = chrono::DateTime::parse_from_rfc3339(&self.at)
            .map_err(|_| PlanningError::InvalidInput)?;
        if self.zone.is_empty()
            || self.zone.chars().count() > 100
            || !(-840..=840).contains(&self.offset_minutes)
            || d.offset().local_minus_utc() != self.offset_minutes * 60
        {
            return Err(PlanningError::InvalidInput);
        }
        Ok(())
    }
}
impl TaskInput {
    pub fn validate(&self) -> Result<(), PlanningError> {
        if !title(&self.title) || self.details.chars().count() > 8000 || !date(&self.due_date) {
            return Err(PlanningError::InvalidInput);
        }
        if let Some(r) = &self.reminder {
            r.validate()?;
        }
        Ok(())
    }
}
impl MilestoneInput {
    pub fn validate(&self) -> Result<(), PlanningError> {
        if !title(&self.title) || !date(&self.target_date) {
            return Err(PlanningError::InvalidInput);
        }
        Ok(())
    }
}
#[async_trait]
pub trait PlanningRepository: Send + Sync {
    async fn get_project_plan(&self, project_id: Uuid) -> Result<ProjectPlan, PlanningError>;
    async fn save_project_task(
        &self,
        project_id: Uuid,
        id: Option<Uuid>,
        expected_revision: Option<i32>,
        input: TaskInput,
        now: String,
    ) -> Result<ProjectTask, PlanningError>;
    async fn delete_project_task(
        &self,
        project_id: Uuid,
        id: Uuid,
        expected_revision: i32,
    ) -> Result<(), PlanningError>;
    async fn save_project_milestone(
        &self,
        project_id: Uuid,
        id: Option<Uuid>,
        expected_revision: Option<i32>,
        input: MilestoneInput,
    ) -> Result<ProjectMilestone, PlanningError>;
    async fn delete_project_milestone(
        &self,
        project_id: Uuid,
        id: Uuid,
        expected_revision: i32,
    ) -> Result<(), PlanningError>;
    async fn process_due_reminders(&self, now: String) -> Result<u32, PlanningError>;
    async fn list_reminder_inbox(&self) -> Result<Vec<ReminderOccurrence>, PlanningError>;
    async fn dismiss_reminder(&self, id: Uuid, now: String) -> Result<(), PlanningError>;
    async fn snooze_reminder(
        &self,
        id: Uuid,
        input: ReminderInput,
        now: String,
    ) -> Result<ProjectTask, PlanningError>;
}
