#[path = "../src/reminder_dispatch.rs"]
mod reminder_dispatch;
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use uuid::Uuid;
#[tokio::test]
async fn publishes_only_committed_new_occurrences_and_recovers_after_error() {
    let temp = tempfile::tempdir().unwrap();
    let repository = SqliteProjectRepository::open(&temp.path().join("reminders.db"))
        .await
        .unwrap();
    let project_id = Uuid::new_v4();
    repository
        .insert_project(&Project {
            id: project_id,
            name: "Fixture".into(),
            root_path: temp.path().into(),
            trusted: false,
        })
        .await
        .unwrap();
    repository
        .save_project_task(
            project_id,
            None,
            None,
            TaskInput {
                title: "Follow up".into(),
                details: String::new(),
                status: TaskStatus::Todo,
                due_date: None,
                milestone_id: None,
                reminder: Some(ReminderInput {
                    at: "2026-12-22T10:00:00Z".into(),
                    zone: "UTC".into(),
                    offset_minutes: 0,
                }),
            },
            "2026-12-22T09:00:00Z".into(),
        )
        .await
        .unwrap();
    let mut published = 0;
    assert!(
        reminder_dispatch::reconcile(&repository, "invalid".into(), || published += 1)
            .await
            .is_err()
    );
    assert_eq!(published, 0);
    reminder_dispatch::reconcile(&repository, "2026-12-22T09:30:00Z".into(), || {
        published += 1
    })
    .await
    .unwrap();
    assert_eq!(published, 0);
    reminder_dispatch::reconcile(&repository, "2026-12-22T10:00:00Z".into(), || {
        published += 1
    })
    .await
    .unwrap();
    assert_eq!(published, 1);
    assert_eq!(repository.list_reminder_inbox().await.unwrap().len(), 1);
    reminder_dispatch::reconcile(&repository, "2026-12-22T10:00:01Z".into(), || {
        published += 1
    })
    .await
    .unwrap();
    assert_eq!(published, 1);
}
