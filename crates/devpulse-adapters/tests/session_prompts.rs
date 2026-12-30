mod support;
use devpulse_adapters::FakeSessionProvider;
use devpulse_core::*;
use support::*;
use uuid::Uuid;

async fn ended(f: &Fixture, prompts: &[&str]) -> Uuid {
    let service = f.service(FakeSessionProvider::default());
    let session = f.start(&service).await;
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    for prompt in prompts {
        f.run(&service, session.id, resume(prompt)).await.unwrap();
        f.run(&service, session.id, CommandKind::Stop)
            .await
            .unwrap();
    }
    session.id
}

#[tokio::test]
async fn prompts_come_back_in_order_and_match_their_events() {
    let f = Fixture::new().await;
    let id = ended(&f, &["Second", "  Third\nline  "]).await;
    let page = f.repo.prompts(f.project, id, None, 100).await.unwrap();
    assert!(!page.has_more);
    let texts: Vec<_> = page.prompts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts[1..], ["Second", "  Third\nline  "]);
    assert_eq!(texts.len(), 3, "stops are not prompts");

    let mut cursor = f.snapshot(id).await.cursor;
    cursor.after_seq = "0".into();
    let events = f.repo.page(f.project, cursor, 100).await.unwrap().events;
    for prompt in &page.prompts {
        let first = events
            .iter()
            .find(|e| e.operation_id == Some(prompt.operation_id))
            .expect("every prompt has an event to sit beside");
        assert_eq!(first.run_id, prompt.run_id);
    }
}

#[tokio::test]
async fn prompts_are_read_a_page_at_a_time() {
    let f = Fixture::new().await;
    let id = ended(&f, &["Second", "Third"]).await;
    let first = f.repo.prompts(f.project, id, None, 2).await.unwrap();
    assert_eq!((first.prompts.len(), first.has_more), (2, true));
    let after = Some(first.prompts[1].operation_id);
    let last = f.repo.prompts(f.project, id, after, 2).await.unwrap();
    assert_eq!((last.prompts.len(), last.has_more), (1, false));
    assert_eq!(last.prompts[0].text, "Third");
    let after = Some(last.prompts[0].operation_id);
    let end = f.repo.prompts(f.project, id, after, 2).await.unwrap();
    assert_eq!((end.prompts.len(), end.has_more), (0, false));
}

#[tokio::test]
async fn prompts_stay_inside_their_project_session_and_limits() {
    let f = Fixture::new().await;
    let id = ended(&f, &[]).await;
    let other = ended(&f, &[]).await;
    let foreign = f.repo.prompts(f.project, other, None, 1).await.unwrap();
    let foreign = Some(foreign.prompts[0].operation_id);
    assert_eq!(
        f.repo.prompts(Uuid::new_v4(), id, None, 10).await,
        Err(SessionError::NotFound)
    );
    assert_eq!(
        f.repo.prompts(f.project, id, foreign, 10).await,
        Err(SessionError::CursorReset)
    );
    for limit in [0, 101] {
        assert_eq!(
            f.repo.prompts(f.project, id, None, limit).await,
            Err(SessionError::InvalidInput)
        );
    }
    assert_eq!(f.repo.titles(Uuid::new_v4()).await, Ok(vec![]));
}

#[tokio::test]
async fn titles_use_the_first_prompt_and_list_the_newest_session_first() {
    let f = Fixture::new().await;
    let service = f.service(FakeSessionProvider::default());
    let mut ids = vec![];
    for prompt in ["First session".to_string(), "é".repeat(500)] {
        let session = service
            .execute(
                f.project,
                Some(f.task),
                None,
                Uuid::new_v4(),
                start(&prompt),
                now(),
            )
            .await
            .unwrap();
        f.run(&service, session.id, CommandKind::Stop)
            .await
            .unwrap();
        f.run(&service, session.id, resume("Later prompt"))
            .await
            .unwrap();
        ids.push(session.id);
    }
    let mut started = vec![];
    for id in &ids {
        started.push(Some(f.history(*id).await[0].occurred_at.clone()));
    }
    assert_eq!(
        f.repo.titles(f.project).await.unwrap(),
        [
            SessionTitle {
                session_id: ids[1],
                title: "é".repeat(SESSION_TITLE_LIMIT),
                started_at: started[1].clone(),
            },
            SessionTitle {
                session_id: ids[0],
                title: "First session".into(),
                started_at: started[0].clone(),
            },
        ]
    );
}
