use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use uuid::Uuid;
const NOW: &str = "2026-12-22T11:00:00Z";
fn reminder(at: &str) -> ReminderInput {
    ReminderInput {
        at: at.into(),
        zone: "UTC".into(),
        offset_minutes: 0,
    }
}
fn input() -> TaskInput {
    TaskInput {
        title: "Task".into(),
        details: "".into(),
        status: TaskStatus::Todo,
        due_date: None,
        milestone_id: None,
        reminder: Some(reminder("2026-12-22T10:00:00Z")),
    }
}
async fn setup() -> (tempfile::TempDir, SqliteProjectRepository, Uuid) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteProjectRepository::open(&dir.path().join("db"))
        .await
        .unwrap();
    let p = Uuid::new_v4();
    repo.insert_project(&Project {
        id: p,
        name: "P".into(),
        root_path: dir.path().into(),
        trusted: false,
    })
    .await
    .unwrap();
    (dir, repo, p)
}
#[tokio::test]
async fn unrelated_edits_do_not_refire_and_completion_cancels() {
    let (_d, r, p) = setup().await;
    let t = r
        .save_project_task(p, None, None, input(), NOW.into())
        .await
        .unwrap();
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 1);
    let mut i = t.input;
    i.details = "Updated".into();
    let t = r
        .save_project_task(p, Some(t.id), Some(t.revision), i, NOW.into())
        .await
        .unwrap();
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 0);
    let mut i = t.input;
    i.status = TaskStatus::Done;
    let t = r
        .save_project_task(p, Some(t.id), Some(t.revision), i, NOW.into())
        .await
        .unwrap();
    assert!(r.list_reminder_inbox().await.unwrap().is_empty());
    assert!(t.input.reminder.is_none());
    let mut i = t.input;
    i.status = TaskStatus::Todo;
    r.save_project_task(p, Some(t.id), Some(t.revision), i, NOW.into())
        .await
        .unwrap();
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 0);
}
#[tokio::test]
async fn dispatchers_and_actions_have_one_winner() {
    let (d, r, p) = setup().await;
    let other = SqliteProjectRepository::open(&d.path().join("db"))
        .await
        .unwrap();
    r.save_project_task(p, None, None, input(), NOW.into())
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        r.process_due_reminders(NOW.into()),
        other.process_due_reminders(NOW.into())
    );
    assert_eq!(a.unwrap() + b.unwrap(), 1);
    let o = r.list_reminder_inbox().await.unwrap().remove(0);
    let (a, b) = tokio::join!(
        r.dismiss_reminder(o.id, NOW.into()),
        other.snooze_reminder(o.id, reminder("2026-12-23T10:00:00Z"), NOW.into())
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(r.list_reminder_inbox().await.unwrap().is_empty());
}
#[tokio::test]
async fn clock_jumps_and_rescheduling_do_not_duplicate() {
    let (_d, r, p) = setup().await;
    let t = r
        .save_project_task(p, None, None, input(), NOW.into())
        .await
        .unwrap();
    assert_eq!(
        r.process_due_reminders("2026-12-22T09:00:00Z".into())
            .await
            .unwrap(),
        0
    );
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 1);
    assert_eq!(
        r.process_due_reminders("2026-12-22T09:00:00Z".into())
            .await
            .unwrap(),
        0
    );
    let old = r.list_reminder_inbox().await.unwrap().remove(0);
    let mut i = t.input;
    i.reminder = Some(reminder("2026-12-23T10:00:00Z"));
    r.save_project_task(p, Some(t.id), Some(t.revision), i, NOW.into())
        .await
        .unwrap();
    assert_eq!(
        r.dismiss_reminder(old.id, NOW.into()).await,
        Err(PlanningError::Conflict)
    );
    assert_eq!(
        r.process_due_reminders("2026-12-24T00:00:00Z".into())
            .await
            .unwrap(),
        1
    );
    assert_eq!(r.list_reminder_inbox().await.unwrap().len(), 1);
}
#[tokio::test]
async fn milestones_reject_foreign_links_and_unlink_with_revision() {
    let (_d, r, p) = setup().await;
    let m = r
        .save_project_milestone(
            p,
            None,
            None,
            MilestoneInput {
                title: "M".into(),
                target_date: None,
                state: MilestoneState::Planned,
                position: 0,
            },
        )
        .await
        .unwrap();
    let mut i = input();
    i.milestone_id = Some(m.id);
    let t = r
        .save_project_task(p, None, None, i.clone(), NOW.into())
        .await
        .unwrap();
    let other = Uuid::new_v4();
    r.insert_project(&Project {
        id: other,
        name: "Other".into(),
        root_path: "D:/other".into(),
        trusted: false,
    })
    .await
    .unwrap();
    assert_eq!(
        r.save_project_task(other, None, None, i, NOW.into()).await,
        Err(PlanningError::InvalidInput)
    );
    r.delete_project_milestone(p, m.id, m.revision)
        .await
        .unwrap();
    let t2 = r.get_project_plan(p).await.unwrap().tasks.remove(0);
    assert_eq!(t2.revision, t.revision + 1);
    assert!(t2.input.milestone_id.is_none());
}
#[tokio::test]
async fn equivalent_instants_do_not_refire() {
    let (_d, r, p) = setup().await;
    let t = r
        .save_project_task(p, None, None, input(), NOW.into())
        .await
        .unwrap();
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 1);
    let mut i = t.input;
    i.reminder = Some(ReminderInput {
        at: "2026-12-22T11:00:00+01:00".into(),
        zone: "Europe/Paris".into(),
        offset_minutes: 60,
    });
    r.save_project_task(p, Some(t.id), Some(t.revision), i, NOW.into())
        .await
        .unwrap();
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 0);
}
#[tokio::test]
async fn completion_racing_the_dispatcher_leaves_nothing_actionable() {
    let (d, r, p) = setup().await;
    let other = SqliteProjectRepository::open(&d.path().join("db"))
        .await
        .unwrap();
    for _ in 0..10 {
        let t = r
            .save_project_task(p, None, None, input(), NOW.into())
            .await
            .unwrap();
        let mut done = t.input;
        done.status = TaskStatus::Done;
        let (saved, processed) = tokio::join!(
            r.save_project_task(p, Some(t.id), Some(t.revision), done, NOW.into()),
            other.process_due_reminders(NOW.into())
        );
        saved.unwrap();
        processed.unwrap();
        assert!(r.list_reminder_inbox().await.unwrap().is_empty());
        assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 0);
    }
}
#[tokio::test]
async fn backlog_drains_in_bounded_batches() {
    let (_d, r, p) = setup().await;
    for _ in 0..101 {
        r.save_project_task(p, None, None, input(), NOW.into())
            .await
            .unwrap();
    }
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 100);
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 1);
    assert_eq!(r.process_due_reminders(NOW.into()).await.unwrap(), 0);
    assert_eq!(r.list_reminder_inbox().await.unwrap().len(), 101);
}
#[tokio::test]
async fn moving_a_project_keeps_its_plan_and_reminders() {
    let (_d, r, p) = setup().await;
    r.save_project_task(p, None, None, input(), NOW.into())
        .await
        .unwrap();
    r.process_due_reminders(NOW.into()).await.unwrap();
    let plan = r.get_project_plan(p).await.unwrap();
    let inbox = r.list_reminder_inbox().await.unwrap();
    let moved = tempfile::tempdir().unwrap();
    r.relocate_project(p, moved.path()).await.unwrap();
    assert_eq!(r.get_project_plan(p).await.unwrap(), plan);
    assert_eq!(r.list_reminder_inbox().await.unwrap(), inbox);
}
