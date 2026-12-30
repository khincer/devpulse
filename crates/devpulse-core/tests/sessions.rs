use devpulse_core::*;
use uuid::Uuid;

fn asked(action: String, resources: Vec<String>) -> ProviderEvent {
    let (session_id, run_id) = (Uuid::new_v4(), Uuid::new_v4());
    ProviderEvent {
        id: Uuid::new_v4(),
        session_id,
        run_id,
        payload: SessionEventPayload::ApprovalAsked {
            approval: SessionApproval {
                id: Uuid::new_v4(),
                project_id: Uuid::new_v4(),
                session_id,
                run_id,
                revision: 1,
                provider_request_id: "request".into(),
                action,
                resources,
                state: ApprovalState::Pending,
                detail: None,
            },
        },
    }
}

#[test]
fn prompts_are_non_blank_and_bounded_in_unicode_scalars() {
    for (prompt, valid) in [
        (" \n\t".to_owned(), false),
        ("é".repeat(8000), true),
        ("é".repeat(8001), false),
    ] {
        for kind in [
            CommandKind::Start {
                prompt: prompt.clone(),
            },
            CommandKind::Resume {
                prompt: prompt.clone(),
            },
        ] {
            assert_eq!(kind.validate().is_ok(), valid);
        }
    }
}

#[test]
fn a_proposed_change_is_bounded_in_bytes_apart_from_its_event() {
    let detail = |before: Option<String>, after: String| ApprovalDetail {
        tool: "Edit".into(),
        path: "a.txt".into(),
        before,
        after,
        place: None,
        replace_all: false,
        creates_file: false,
        risks: vec![],
        expires_at: "2026-12-22T12:10:00Z".into(),
    };
    let valid = |detail: ApprovalDetail| {
        let mut event = asked("Edit".into(), vec!["a.txt".into()]);
        if let SessionEventPayload::ApprovalAsked { approval } = &mut event.payload {
            approval.detail = Some(detail);
        }
        event.validate().is_ok()
    };
    assert!(valid(detail(None, "a".repeat(48_000))));
    assert!(!valid(detail(None, "a".repeat(48_001))));
    assert!(!valid(detail(Some("é".repeat(24_000)), "a".into())));
    // The text around it counts too.
    let around = |bytes: usize| {
        let mut detail = detail(Some("a".into()), "a".into());
        let below = "a".repeat(bytes);
        detail.place = Some(EditPlace {
            line: 1,
            matches: 1,
            around: Some(UnchangedText {
                above: "a".into(),
                below,
            }),
        });
        detail
    };
    assert!(valid(around(47_997)));
    assert!(!valid(around(47_998)));
    let mut nowhere = around(1);
    nowhere.place.as_mut().unwrap().line = 0;
    assert!(!valid(nowhere));
    // Escaping makes this twice as long in JSON, but not in the file.
    assert!(valid(detail(
        Some("\n".repeat(24_000)),
        "\"".repeat(24_000)
    )));
    for spoil in [
        |d: &mut ApprovalDetail| d.tool.clear(),
        |d: &mut ApprovalDetail| d.path = "p".repeat(1_025),
        |d: &mut ApprovalDetail| d.expires_at = "soon".into(),
    ] {
        let mut detail = detail(None, String::new());
        assert!(valid(detail.clone()));
        spoil(&mut detail);
        assert!(!valid(detail));
    }
}

#[test]
fn approval_actions_and_resources_are_bounded() {
    let one = || vec!["example.txt".to_owned()];
    assert!(asked("é".repeat(200), one()).validate().is_ok());
    assert!(asked("é".repeat(201), one()).validate().is_err());
    assert!(asked(" ".into(), one()).validate().is_err());
    assert!(
        asked("Read".into(), vec!["r".into(); 100])
            .validate()
            .is_ok()
    );
    assert!(
        asked("Read".into(), vec!["r".into(); 101])
            .validate()
            .is_err()
    );
    assert!(
        asked("Read".into(), vec!["é".repeat(1024)])
            .validate()
            .is_ok()
    );
    assert!(
        asked("Read".into(), vec!["é".repeat(1025)])
            .validate()
            .is_err()
    );
}

#[test]
fn serialized_events_are_limited_to_64_kib() {
    // Each resource is within its own limit; only the total is too large.
    let event = asked("Read".into(), vec!["r".repeat(1024); 100]);
    assert_eq!(event.validate(), Err(SessionError::InvalidInput));
}
