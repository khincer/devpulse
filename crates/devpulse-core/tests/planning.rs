use devpulse_core::*;
#[test]
fn validates_planning_input() {
    let mut t = TaskInput {
        title: " ".into(),
        details: String::new(),
        status: TaskStatus::Todo,
        due_date: None,
        milestone_id: None,
        reminder: None,
    };
    assert_eq!(t.validate(), Err(PlanningError::InvalidInput));
    t.title = "Task".into();
    assert!(t.validate().is_ok());
    t.due_date = Some("2026-02-30".into());
    assert!(t.validate().is_err());
}
#[test]
fn validates_unicode_and_reminder_bounds() {
    let mut t = TaskInput {
        title: "a".repeat(200),
        details: "a".repeat(8000),
        status: TaskStatus::Todo,
        due_date: Some("2024-02-29".into()),
        milestone_id: None,
        reminder: None,
    };
    assert!(t.validate().is_ok());
    t.title.push('a');
    assert!(t.validate().is_err());
    t.title = "Task".into();
    t.details.push('a');
    assert!(t.validate().is_err());
    t.details.clear();
    for d in ["ééééé", "0000-01-01", "2023-02-29", "2026-1-001"] {
        t.due_date = Some(d.into());
        assert!(t.validate().is_err());
    }
    let mut r = ReminderInput {
        at: "2026-12-22T10:00:00+02:00".into(),
        zone: "Europe/Helsinki".into(),
        offset_minutes: 120,
    };
    assert!(r.validate().is_ok());
    r.offset_minutes = 0;
    assert!(r.validate().is_err());
    r.offset_minutes = 120;
    r.zone.clear();
    assert!(r.validate().is_err());
}
