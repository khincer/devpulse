//! Consent belongs to one provider. Simulation consent must never start a real one.
#[path = "support/legacy.rs"]
mod legacy;
mod support;
use SessionProviderKind::{Claude, Simulation};
use devpulse_adapters::SqliteProjectRepository;
use devpulse_core::*;
use legacy::database_before;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use support::*;
use uuid::Uuid;

fn claude() -> ScriptedProvider {
    let provider = ScriptedProvider::durable();
    provider.script(|s| s.claude = true);
    provider
}

fn disclosure(provider: SessionProviderKind) -> i64 {
    match provider {
        Simulation => 0,
        Claude => CLAUDE_DISCLOSURE_VERSION,
    }
}

async fn allow(f: &Fixture, provider: SessionProviderKind) -> SessionGrant {
    f.repo
        .set_grant(
            f.project,
            provider,
            true,
            f.grant.root.clone(),
            disclosure(provider),
        )
        .await
        .unwrap()
        .unwrap()
}

async fn withdraw(f: &Fixture, provider: SessionProviderKind) {
    let grant = f
        .repo
        .set_grant(f.project, provider, false, f.grant.root.clone(), 0)
        .await
        .unwrap();
    assert_eq!(grant, None);
}

async fn launch(
    f: &Fixture,
    service: &SessionService<SqliteProjectRepository, ScriptedProvider>,
) -> Result<CodingSession, SessionError> {
    service
        .execute(
            f.project,
            Some(f.task),
            None,
            Uuid::new_v4(),
            start("Explain"),
            now(),
        )
        .await
}

#[tokio::test]
async fn simulation_consent_does_not_start_claude() {
    let f = Fixture::new().await;
    assert_eq!(f.grant.provider, Simulation);
    let provider = claude();
    assert_eq!(
        launch(&f, &f.service(provider.clone())).await,
        Err(SessionError::ConsentRequired)
    );
    assert_eq!(provider.effects(), 0);
    let sessions = f.repo.list_sessions(f.project, None).await.unwrap();
    assert!(sessions.is_empty());
}

#[tokio::test]
async fn one_providers_grant_cannot_be_used_for_another() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    let borrowed = f
        .repo
        .prepare(
            f.project,
            Claude,
            None,
            Some(f.task),
            Uuid::new_v4(),
            f.grant.generation,
            start("Explain"),
            now(),
        )
        .await;
    assert_eq!(borrowed, Err(SessionError::ConsentRequired));
}

#[tokio::test]
async fn claude_consent_does_not_start_a_simulation() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    withdraw(&f, Simulation).await;
    let provider = ScriptedProvider::durable();
    assert_eq!(
        launch(&f, &f.service(provider.clone())).await,
        Err(SessionError::ConsentRequired)
    );
    assert_eq!(provider.effects(), 0);
}

#[tokio::test]
async fn withdrawing_one_consent_leaves_the_other_and_its_approval() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    let simulated = f.start(&f.service(ScriptedProvider::durable())).await;
    let real = f.start(&f.service(claude())).await;
    assert_eq!(real.provider, Claude);
    assert_eq!(f.repo.list_approvals().await.unwrap().len(), 2);

    withdraw(&f, Simulation).await;
    let left = f.repo.list_approvals().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].session_id, real.id);
    assert_eq!(
        f.snapshot(simulated.id).await.approvals[0].state,
        ApprovalState::Unavailable
    );
    assert!(f.repo.grant(f.project, Claude).await.unwrap().is_some());

    allow(&f, Simulation).await;
    withdraw(&f, Claude).await;
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
    assert!(f.repo.grant(f.project, Simulation).await.unwrap().is_some());
}

#[tokio::test]
async fn waiting_approvals_are_listed_oldest_first() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    let (simulated, real) = (f.service(ScriptedProvider::durable()), f.service(claude()));
    let mut asked = vec![];
    for simulate in [true, false, false, true, false, true] {
        let session = if simulate {
            f.start(&simulated).await
        } else {
            f.start(&real).await
        };
        asked.push(session.id);
    }
    let listed = f.repo.list_approvals().await.unwrap();
    let listed: Vec<_> = listed.iter().map(|approval| approval.session_id).collect();
    assert_eq!(listed, asked);
}

#[tokio::test]
async fn granting_consent_again_closes_what_the_old_consent_asked() {
    let f = Fixture::new().await;
    let session = f.start(&f.service(ScriptedProvider::durable())).await;
    assert_eq!(f.repo.list_approvals().await.unwrap().len(), 1);
    assert_ne!(allow(&f, Simulation).await.generation, f.grant.generation);
    let after = f.snapshot(session.id).await;
    assert_eq!(after.approvals[0].state, ApprovalState::Unavailable);
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_session_stays_with_the_provider_that_created_it() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    let own = f.service(ScriptedProvider::durable());
    let other = claude();
    let wrong = f.service(other.clone());
    let session = f.start(&own).await;
    let pending = f.repo.list_approvals().await.unwrap().remove(0);
    for kind in [reply(&pending, Decision::Once), CommandKind::Stop] {
        assert_eq!(
            f.run(&wrong, session.id, kind).await,
            Err(SessionError::Conflict)
        );
    }
    // Another provider's recovery knows nothing about this run.
    wrong.recover(now()).await.unwrap();
    assert_eq!(
        f.snapshot(session.id).await.session.state,
        SessionState::AwaitingApproval
    );

    f.run(&own, session.id, CommandKind::Stop).await.unwrap();
    assert_eq!(
        f.run(&wrong, session.id, resume("Continue")).await,
        Err(SessionError::Conflict)
    );
    assert_eq!(other.effects(), 0);
}

#[tokio::test]
async fn losing_trust_or_moving_the_folder_ends_every_consent() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    f.start(&f.service(claude())).await;
    f.repo.set_trust(f.project, false).await.unwrap();
    // Trusting the folder again must not bring any consent back.
    f.repo.set_trust(f.project, true).await.unwrap();
    for provider in [Simulation, Claude] {
        assert_eq!(f.repo.grant(f.project, provider).await.unwrap(), None);
        allow(&f, provider).await;
    }
    assert!(f.repo.list_approvals().await.unwrap().is_empty());

    let moved = tempfile::tempdir().unwrap();
    f.repo
        .relocate_project(f.project, moved.path())
        .await
        .unwrap();
    f.repo
        .relocate_project(f.project, f.dir.path())
        .await
        .unwrap();
    for provider in [Simulation, Claude] {
        assert_eq!(f.repo.grant(f.project, provider).await.unwrap(), None);
    }
}

#[tokio::test]
async fn upgrading_keeps_existing_consent_for_the_simulation_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("released.db");
    let pool = database_before("0010", dir.path(), &path).await;
    let (project, session, approval) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let (generation, run) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query("INSERT INTO projects(id,name,root_path,trusted) VALUES(?,'Old','D:/old',1)")
        .bind(project.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_grants VALUES(?,?,'D:/old')")
        .bind(project.to_string())
        .bind(generation.to_string())
        .execute(&pool)
        .await
        .unwrap();
    // Payloads as the released version wrote them.
    sqlx::query("INSERT INTO coding_sessions VALUES(?,?,?)")
        .bind(session.to_string())
        .bind(project.to_string())
        .bind(
            serde_json::json!({
                "id": session, "project_id": project, "run_id": run, "provider": "fake",
                "external_id": null, "root": "D:/old", "grant_generation": generation,
                "revision": 4, "state": "awaiting_approval", "outcome": "none"
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_approvals VALUES(?,?,?)")
        .bind(approval.to_string())
        .bind(session.to_string())
        .bind(
            serde_json::json!({
                "id": approval, "project_id": project, "session_id": session, "run_id": run,
                "revision": 1, "provider_request_id": "old", "action": "Inspect",
                "resources": [], "state": "pending"
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let repo = SqliteProjectRepository::open(&path).await.unwrap();
    assert_eq!(
        repo.grant(project, Simulation).await.unwrap(),
        Some(SessionGrant {
            project_id: project,
            provider: Simulation,
            generation,
            root: "D:/old".into(),
        })
    );
    assert_eq!(repo.grant(project, Claude).await.unwrap(), None);
    let sessions = repo.list_sessions(project, None).await.unwrap();
    assert_eq!(sessions[0].provider, Simulation);
    assert_eq!(repo.list_approvals().await.unwrap()[0].id, approval);

    repo.set_trust(project, false).await.unwrap();
    assert_eq!(repo.grant(project, Simulation).await.unwrap(), None);
    assert!(repo.list_approvals().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_older_disclosure_no_longer_counts_as_consent() {
    let f = Fixture::new().await;
    let provider = claude();
    let service = f.service(provider.clone());
    let root = || f.grant.root.clone();
    for outdated in [CLAUDE_DISCLOSURE_VERSION - 1, CLAUDE_DISCLOSURE_VERSION + 1] {
        let grant = f
            .repo
            .set_grant(f.project, Claude, true, root(), outdated)
            .await
            .unwrap();
        assert_eq!(grant, None);
        assert_eq!(f.repo.grant(f.project, Claude).await.unwrap(), None);
        assert_eq!(
            launch(&f, &service).await,
            Err(SessionError::ConsentRequired)
        );
    }

    let generation = allow(&f, Claude).await.generation;
    let session = f.start(&service).await;
    let asked = |id: &str| {
        let mut approval = approval(&session);
        approval.provider_request_id = id.into();
        approval.detail = Some(ApprovalDetail {
            tool: "Write".into(),
            path: "a.txt".into(),
            before: None,
            after: "content".into(),
            place: None,
            replace_all: false,
            creates_file: true,
            risks: vec![],
            expires_at: "2026-12-22T12:10:00Z".into(),
        });
        let payload = SessionEventPayload::ApprovalAsked { approval };
        vec![event(&session, payload)]
    };
    let ingest = |events| f.repo.ingest(session.id, session.run_id, events, now());
    ingest(asked("change")).await.unwrap();
    let waiting = f.snapshot(session.id).await.approvals;
    let request = waiting.iter().find(|a| a.detail.is_some()).unwrap();
    let prepare = |session: Option<Uuid>, kind| {
        let task = session.is_none().then_some(f.task);
        let key = Uuid::new_v4();
        f.repo.prepare(
            f.project,
            Claude,
            session,
            task,
            key,
            generation,
            kind,
            now(),
        )
    };
    let prepared = prepare(Some(session.id), reply(request, Decision::Once))
        .await
        .unwrap();

    // What an update that raises the constant does to a stored grant.
    let options = SqliteConnectOptions::new().filename(f.dir.path().join("sessions.db"));
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::query(
        "UPDATE session_grants SET disclosure_version=disclosure_version-1 WHERE provider='claude'",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(f.repo.grant(f.project, Claude).await.unwrap(), None);
    assert!(f.repo.list_approvals().await.unwrap().is_empty());
    let shown = f.snapshot(session.id).await.approvals;
    assert!(shown.iter().all(|a| a.detail.is_none()));
    // Not even the grant's own generation is enough: neither to claim, answer, ask or start.
    assert_eq!(
        f.repo.mark_dispatching(prepared.id).await,
        Err(SessionError::ConsentRequired)
    );
    for (session, kind) in [
        (Some(session.id), reply(request, Decision::Once)),
        (None, start("Explain")),
    ] {
        assert_eq!(
            prepare(session, kind).await,
            Err(SessionError::ConsentRequired)
        );
    }
    assert_eq!(
        ingest(asked("late")).await,
        Err(SessionError::ConsentRequired)
    );

    // Stopping needs no consent; continuing does.
    f.run(&service, session.id, CommandKind::Stop)
        .await
        .unwrap();
    assert_eq!(
        prepare(Some(session.id), resume("Again")).await,
        Err(SessionError::ConsentRequired)
    );
    assert!(f.repo.grant(f.project, Simulation).await.unwrap().is_some());
}

#[tokio::test]
async fn deleting_a_project_deletes_its_consent() {
    let f = Fixture::new().await;
    allow(&f, Claude).await;
    let options = SqliteConnectOptions::new()
        .filename(f.dir.path().join("sessions.db"))
        .foreign_keys(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::query("DELETE FROM projects")
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_grants")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn consent_to_other_terms_is_told_apart_from_no_consent() {
    let f = Fixture::new().await;
    let outdated = |provider| f.repo.consent_is_outdated(f.project, provider);
    assert_eq!(outdated(Claude).await, Ok(false), "never given");

    let root = f.grant.root.clone();
    let older = CLAUDE_DISCLOSURE_VERSION - 1;
    let given = f.repo.set_grant(f.project, Claude, true, root, older);
    given.await.unwrap();
    assert_eq!(outdated(Claude).await, Ok(true));
    assert_eq!(outdated(Simulation).await, Ok(false), "has no terms");

    allow(&f, Claude).await;
    assert_eq!(outdated(Claude).await, Ok(false), "accepted again");
    withdraw(&f, Claude).await;
    assert_eq!(outdated(Claude).await, Ok(false), "withdrawn");
}
