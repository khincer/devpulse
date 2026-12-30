use super::{SqliteProjectRepository, erasure::ErasingWrite};
use async_trait::async_trait;
use devpulse_core::*;
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;
fn er(_: sqlx::Error) -> SessionError {
    SessionError::Storage
}
/// A provider reusing an identity is its protocol error, not a storage failure.
fn duplicate(error: sqlx::Error) -> SessionError {
    match error.as_database_error() {
        Some(e) if e.is_unique_violation() => SessionError::Conflict,
        _ => SessionError::Storage,
    }
}
fn event(s: &CodingSession, payload: SessionEventPayload) -> ProviderEvent {
    ProviderEvent {
        id: Uuid::new_v4(),
        session_id: s.id,
        run_id: s.run_id,
        payload,
    }
}
fn state_changed(state: SessionState, outcome: RunOutcome) -> SessionEventPayload {
    SessionEventPayload::StateChanged { state, outcome }
}
/// Whose the session `s` is. One that does not say it counts as Claude's, so that it never
/// blocks the simulation. SQL that reads broken JSON fails as a whole, so that is checked first.
macro_rules! owner {
    () => {
        "CASE CASE WHEN json_valid(s.payload) THEN json_extract(s.payload,'$.provider') END WHEN 'fake' THEN 'fake' ELSE 'claude' END"
    };
}
fn enc<T: serde::Serialize>(v: &T) -> Result<String, SessionError> {
    serde_json::to_string(v).map_err(|_| SessionError::Storage)
}
fn dec<T: serde::de::DeserializeOwned>(s: String) -> Result<T, SessionError> {
    serde_json::from_str(&s).map_err(|_| SessionError::Storage)
}
async fn session(
    c: &mut SqliteConnection,
    p: Uuid,
    id: Uuid,
) -> Result<CodingSession, SessionError> {
    dec(
        sqlx::query_scalar("SELECT payload FROM coding_sessions WHERE project_id=? AND id=?")
            .bind(p.to_string())
            .bind(id.to_string())
            .fetch_optional(c)
            .await
            .map_err(er)?
            .ok_or(SessionError::NotFound)?,
    )
}
async fn grant(
    c: &mut SqliteConnection,
    p: Uuid,
    provider: SessionProviderKind,
) -> Result<Option<SessionGrant>, SessionError> {
    let r=sqlx::query("SELECT generation,root,disclosure_version FROM session_grants g JOIN projects p ON p.id=g.project_id WHERE project_id=? AND g.provider=? AND p.trusted=1 AND p.root_path=g.root").bind(p.to_string()).bind(provider.as_str()).fetch_optional(c).await.map_err(er)?;
    // Consent to an older disclosure is no consent.
    let current = |r: &sqlx::sqlite::SqliteRow| {
        let accepted: i64 = r.get(2);
        provider.required_disclosure().is_none_or(|v| v == accepted)
    };
    r.filter(current)
        .map(|r| {
            Ok(SessionGrant {
                project_id: p,
                provider,
                generation: r
                    .get::<String, _>(0)
                    .parse()
                    .map_err(|_| SessionError::Storage)?,
                root: r.get(1),
            })
        })
        .transpose()
}
async fn store(c: &mut SqliteConnection, s: &CodingSession) -> Result<(), SessionError> {
    sqlx::query("UPDATE coding_sessions SET payload=? WHERE id=?")
        .bind(enc(s)?)
        .bind(s.id.to_string())
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
async fn operation(c: &mut SqliteConnection, id: Uuid) -> Result<SessionOperation, SessionError> {
    dec(
        sqlx::query_scalar("SELECT payload FROM session_commands WHERE id=?")
            .bind(id.to_string())
            .fetch_one(c)
            .await
            .map_err(er)?,
    )
}
async fn save_op(c: &mut SqliteConnection, o: &SessionOperation) -> Result<(), SessionError> {
    sqlx::query("UPDATE session_commands SET payload=? WHERE id=?")
        .bind(enc(o)?)
        .bind(o.id.to_string())
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
async fn void_pending(c: &mut SqliteConnection, session: Uuid) -> Result<(), SessionError> {
    sqlx::query("UPDATE session_approvals SET payload=json_set(payload,'$.state','unavailable') WHERE session_id=? AND json_extract(payload,'$.state')='pending'")
        .bind(session.to_string())
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
/// Closes requests that show a change once nobody can answer them, so its text does not stay.
/// Closing a request deletes its detail.
async fn void_detailed(c: &mut SqliteConnection, session: Uuid) -> Result<(), SessionError> {
    sqlx::query("UPDATE session_approvals SET payload=json_set(payload,'$.state','unavailable') WHERE session_id=? AND json_extract(payload,'$.state')='pending' AND id IN(SELECT approval_id FROM session_approval_details)")
        .bind(session.to_string())
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
/// Closes the approval of a reply that may or may not have arrived: nobody can answer it again.
async fn void_answered(c: &mut SqliteConnection, o: &SessionOperation) -> Result<(), SessionError> {
    if let CommandKind::Reply { approval_id, .. } = &o.kind {
        sqlx::query("UPDATE session_approvals SET payload=json_set(payload,'$.state','unavailable') WHERE id=? AND json_extract(payload,'$.state')='pending'")
            .bind(approval_id.to_string())
            .execute(c)
            .await
            .map_err(er)?;
    }
    Ok(())
}
/// Undoes [`void_answered`] once the provider confirms that the reply never arrived, unless
/// the request was withdrawn or its consent was lost in the meantime. A Claude request stays
/// closed: the change it showed was deleted, so nobody could judge it.
async fn reopen_unanswered(
    c: &mut SqliteConnection,
    o: &SessionOperation,
    s: &CodingSession,
) -> Result<(), SessionError> {
    let CommandKind::Reply { approval_id, .. } = &o.kind else {
        return Ok(());
    };
    let consent = grant(c, s.project_id, s.provider).await?;
    if s.provider == SessionProviderKind::Claude
        || o.run_id != s.run_id
        || s.state.is_settled()
        || consent.is_none_or(|g| g.generation != s.grant_generation || g.root != s.root)
    {
        return Ok(());
    }
    sqlx::query("UPDATE session_approvals SET payload=json_set(payload,'$.state','pending') WHERE id=?1 AND json_extract(payload,'$.state')='unavailable' AND NOT EXISTS(SELECT 1 FROM session_events WHERE session_id=?2 AND json_extract(payload,'$.payload.type')='approval_withdrawn' AND json_extract(payload,'$.payload.approval_id')=?1)")
        .bind(approval_id.to_string())
        .bind(s.id.to_string())
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
/// Records a command's final state. History belongs to the session's current run, so a
/// superseded command settles silently instead of altering the run that replaced it.
async fn settle(
    c: &mut SqliteConnection,
    o: &mut SessionOperation,
    s: &mut CodingSession,
    state: CommandState,
    now: &str,
) -> Result<(), SessionError> {
    if o.state == state {
        return Ok(());
    }
    o.state = state.clone();
    save_op(c, o).await?;
    if o.run_id == s.run_id {
        let changed = SessionEventPayload::CommandChanged {
            operation_id: o.id,
            state,
        };
        let changed = event(s, changed);
        append(c, s, changed, Some(o.id), now).await?;
    }
    Ok(())
}
/// Settles a command that never took effect. Only an unsent launch ends its run; an
/// unsent stop or reply leaves the run as it was.
async fn settle_unsent(
    c: &mut SqliteConnection,
    o: &mut SessionOperation,
    state: CommandState,
    now: &str,
) -> Result<(), SessionError> {
    let mut s = session(c, o.project_id, o.session_id).await?;
    settle(c, o, &mut s, state, now).await?;
    if o.run_id == s.run_id
        && matches!(
            o.kind,
            CommandKind::Start { .. } | CommandKind::Resume { .. }
        )
    {
        let ended = event(
            &s,
            state_changed(SessionState::Interrupted, RunOutcome::Cancelled),
        );
        append(c, &mut s, ended, Some(o.id), now).await?;
    }
    Ok(())
}
/// The state a run's full provider history ends in, if it says anything about state.
fn projected(events: &[ProviderEvent]) -> Option<(SessionState, RunOutcome)> {
    let mut last = None;
    for e in events {
        match &e.payload {
            SessionEventPayload::StateChanged { state, outcome } => {
                last = Some((state.clone(), outcome.clone()));
            }
            SessionEventPayload::ApprovalAsked { .. } => {
                last = Some((SessionState::AwaitingApproval, RunOutcome::None));
            }
            _ => {}
        }
    }
    last
}
async fn close_approval(
    c: &mut SqliteConnection,
    s: &CodingSession,
    id: Uuid,
    state: ApprovalState,
) -> Result<(), SessionError> {
    let row: Option<String> =
        sqlx::query_scalar("SELECT payload FROM session_approvals WHERE id=? AND session_id=?")
            .bind(id.to_string())
            .bind(s.id.to_string())
            .fetch_optional(&mut *c)
            .await
            .map_err(er)?;
    let mut a: SessionApproval = dec(row.ok_or(SessionError::Conflict)?)?;
    let answered = a.state == ApprovalState::Resolved && state != ApprovalState::Resolved;
    if a.run_id != s.run_id || answered {
        return Err(SessionError::Conflict);
    }
    if a.state == state {
        return Ok(());
    }
    a.state = state;
    a.revision = a.revision.checked_add(1).ok_or(SessionError::Conflict)?;
    sqlx::query("UPDATE session_approvals SET payload=? WHERE id=?")
        .bind(enc(&a)?)
        .bind(a.id.to_string())
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
/// Whether this exact event is already in the log. Reusing its identity for anything else
/// is a conflict. The log has no approval details, so a detail is compared with the one the
/// waiting request shows. Once the request is closed there is nothing left to compare, and a
/// redelivered detail is ignored.
async fn recorded(c: &mut SqliteConnection, e: &ProviderEvent) -> Result<bool, SessionError> {
    let old: Option<String> = sqlx::query_scalar("SELECT payload FROM session_events WHERE id=?")
        .bind(e.id.to_string())
        .fetch_optional(&mut *c)
        .await
        .map_err(er)?;
    let Some(old) = old else {
        return Ok(false);
    };
    let old: SessionEvent = dec(old)?;
    let mut stored = e.clone();
    let detail = stored.take_detail();
    if old.payload != stored.payload || old.session_id != e.session_id || old.run_id != e.run_id {
        return Err(SessionError::Conflict);
    }
    if let SessionEventPayload::ApprovalAsked { approval } = &stored.payload {
        let shown: Option<Option<String>> = sqlx::query_scalar("SELECT d.payload FROM session_approvals a LEFT JOIN session_approval_details d ON d.approval_id=a.id WHERE a.id=? AND json_extract(a.payload,'$.state')='pending'")
            .bind(approval.id.to_string())
            .fetch_optional(c)
            .await
            .map_err(er)?;
        if let Some(shown) = shown
            && shown.map(dec).transpose()? != detail
        {
            return Err(SessionError::Conflict);
        }
    }
    Ok(true)
}
async fn append(
    c: &mut SqliteConnection,
    s: &mut CodingSession,
    mut e: ProviderEvent,
    op: Option<Uuid>,
    now: &str,
) -> Result<(), SessionError> {
    e.validate()?;
    if e.session_id != s.id || e.run_id != s.run_id {
        return Err(SessionError::Conflict);
    }
    if recorded(c, &e).await? {
        return Ok(());
    }
    let detail = e.take_detail();
    match &e.payload {
        SessionEventPayload::StateChanged { state, outcome } => {
            s.state = state.clone();
            s.outcome = outcome.clone();
            if s.state.is_settled() {
                void_pending(c, s.id).await?;
            } else if s.state == SessionState::Unknown {
                void_detailed(c, s.id).await?;
            }
        }
        SessionEventPayload::ApprovalAsked { approval: a } => {
            if a.project_id != s.project_id || a.session_id != s.id || a.run_id != s.run_id {
                return Err(SessionError::Conflict);
            }
            if a.state != ApprovalState::Pending || a.revision != 1 {
                return Err(SessionError::InvalidInput);
            }
            sqlx::query("INSERT INTO session_approvals VALUES(?,?,?)")
                .bind(a.id.to_string())
                .bind(s.id.to_string())
                .bind(enc(a)?)
                .execute(&mut *c)
                .await
                .map_err(duplicate)?;
            if let Some(detail) = detail {
                sqlx::query(
                    "INSERT INTO session_approval_details(approval_id,payload) VALUES(?,?)",
                )
                .bind(a.id.to_string())
                .bind(enc(&detail)?)
                .execute(&mut *c)
                .await
                .map_err(er)?;
            }
            s.state = SessionState::AwaitingApproval;
        }
        SessionEventPayload::ApprovalResolved { approval_id, .. } => {
            close_approval(c, s, *approval_id, ApprovalState::Resolved).await?;
        }
        SessionEventPayload::ApprovalWithdrawn { approval_id, .. } => {
            close_approval(c, s, *approval_id, ApprovalState::Unavailable).await?;
        }
        SessionEventPayload::ConversationStarted => {
            // Every run of a conversation confirms it again. Only the first is news, and the
            // ID of a later one is not stored.
            if s.conversation_started {
                return Ok(());
            }
            s.conversation_started = true;
        }
        _ => {}
    }
    s.revision = s.revision.checked_add(1).ok_or(SessionError::Conflict)?;
    let mut ev = SessionEvent {
        id: e.id,
        project_id: s.project_id,
        session_id: s.id,
        run_id: s.run_id,
        seq: String::new(),
        schema_version: SESSION_SCHEMA_VERSION,
        operation_id: op,
        causation_id: None,
        occurred_at: now.into(),
        payload: e.payload,
    };
    let n = sqlx::query("INSERT INTO session_events(id,session_id,payload) VALUES(?,?,?)")
        .bind(ev.id.to_string())
        .bind(s.id.to_string())
        .bind(enc(&ev)?)
        .execute(&mut *c)
        .await
        .map_err(er)?
        .last_insert_rowid();
    ev.seq = n.to_string();
    sqlx::query("UPDATE session_events SET payload=? WHERE seq=?")
        .bind(enc(&ev)?)
        .bind(n)
        .execute(&mut *c)
        .await
        .map_err(er)?;
    store(c, s).await
}
fn with_detail(
    (approval, detail): (String, Option<String>),
) -> Result<SessionApproval, SessionError> {
    let mut approval: SessionApproval = dec(approval)?;
    approval.detail = detail.map(dec).transpose()?;
    Ok(approval)
}
/// Everything that belongs to the session goes with it, through the foreign keys.
async fn delete(c: &mut SqliteConnection, id: &str) -> Result<(), SessionError> {
    sqlx::query("DELETE FROM coding_sessions WHERE id=?")
        .bind(id)
        .execute(c)
        .await
        .map_err(er)?;
    Ok(())
}
impl SqliteProjectRepository {
    /// Whether the user agreed to other terms than the current ones. Such consent does not count,
    /// so [`SessionRepository::grant`] does not report it.
    pub async fn consent_is_outdated(
        &self,
        project_id: Uuid,
        provider: SessionProviderKind,
    ) -> Result<bool, SessionError> {
        let Some(current) = provider.required_disclosure() else {
            return Ok(false);
        };
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM session_grants g JOIN projects p ON p.id=g.project_id WHERE g.project_id=? AND g.provider=? AND p.trusted=1 AND p.root_path=g.root AND g.disclosure_version<>?)")
            .bind(project_id.to_string())
            .bind(provider.as_str())
            .bind(current)
            .fetch_one(&self.pool)
            .await
            .map_err(er)
    }
}
#[async_trait]
impl SessionRepository for SqliteProjectRepository {
    async fn grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
    ) -> Result<Option<SessionGrant>, SessionError> {
        grant(&mut *self.pool.acquire().await.map_err(er)?, p, provider).await
    }
    async fn set_grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        on: bool,
        root: String,
        disclosure_version: i64,
    ) -> Result<Option<SessionGrant>, SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let r = sqlx::query("SELECT trusted,root_path FROM projects WHERE id=?")
            .bind(p.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(er)?
            .ok_or(SessionError::NotFound)?;
        if on && (!r.get::<bool, _>(0) || r.get::<String, _>(1) != root) {
            return Err(SessionError::NotTrusted);
        }
        sqlx::query("DELETE FROM session_grants WHERE project_id=? AND provider=?")
            .bind(p.to_string())
            .bind(provider.as_str())
            .execute(&mut *tx)
            .await
            .map_err(er)?;
        if on {
            sqlx::query(
                "INSERT INTO session_grants(project_id,provider,generation,root,disclosure_version) VALUES(?,?,?,?,?)",
            )
            .bind(p.to_string())
            .bind(provider.as_str())
            .bind(Uuid::new_v4().to_string())
            .bind(root)
            .bind(disclosure_version)
            .execute(&mut *tx)
            .await
            .map_err(er)?;
        }
        // Requests belong to the consent they were made under, even if a new one follows.
        sqlx::query(concat!("UPDATE session_approvals SET payload=json_set(payload,'$.state','unavailable') WHERE session_id IN(SELECT s.id FROM coding_sessions s WHERE s.project_id=? AND ", owner!(), "=?) AND json_extract(payload,'$.state')='pending'")).bind(p.to_string()).bind(provider.as_str()).execute(&mut *tx).await.map_err(er)?;
        let g = grant(&mut tx, p, provider).await?;
        tx.commit().await.map_err(er)?;
        Ok(g)
    }
    async fn list_sessions(
        &self,
        p: Uuid,
        t: Option<Uuid>,
    ) -> Result<Vec<CodingSession>, SessionError> {
        let rows=sqlx::query_scalar::<_,String>("SELECT s.payload FROM coding_sessions s WHERE s.project_id=? AND (? IS NULL OR EXISTS(SELECT 1 FROM task_session_links l WHERE l.session_id=s.id AND l.task_id=?)) ORDER BY s.id").bind(p.to_string()).bind(t.map(|t|t.to_string())).bind(t.map(|t|t.to_string())).fetch_all(&self.pool).await.map_err(er)?;
        rows.into_iter().map(dec).collect()
    }
    async fn link_task(&self, p: Uuid, t: Uuid, s: Uuid) -> Result<(), SessionError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(er)?;
        session(&mut tx, p, s).await?;
        let task: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM project_tasks WHERE id=? AND project_id=?")
                .bind(t.to_string())
                .bind(p.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(er)?;
        task.ok_or(SessionError::NotFound)?;
        sqlx::query("INSERT OR IGNORE INTO task_session_links VALUES(?,?,?)")
            .bind(t.to_string())
            .bind(s.to_string())
            .bind(p.to_string())
            .execute(&mut *tx)
            .await
            .map_err(er)?;
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn prepare(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        sid: Option<Uuid>,
        tid: Option<Uuid>,
        key: Uuid,
        g: Uuid,
        kind: CommandKind,
        now: String,
    ) -> Result<SessionOperation, SessionError> {
        kind.validate()?;
        chrono::DateTime::parse_from_rfc3339(&now).map_err(|_| SessionError::InvalidInput)?;
        let stop = matches!(kind, CommandKind::Stop);
        // Stopping needs no consent, so its retry must survive a consent change.
        let consent = if stop { Uuid::nil() } else { g };
        let fingerprint = enc(&(p, sid, tid, consent, &kind))?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(er)?;
        if let Some(r) = sqlx::query("SELECT fingerprint,payload FROM session_commands WHERE key=?")
            .bind(key.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(er)?
        {
            if r.get::<String, _>(0) != fingerprint {
                return Err(SessionError::Conflict);
            }
            let o: SessionOperation = dec(r.get(1))?;
            if session(&mut tx, p, o.session_id).await?.provider != provider {
                return Err(SessionError::Conflict);
            }
            return Ok(o);
        }
        let gr = grant(&mut tx, p, provider).await?;
        if !stop && gr.as_ref().is_none_or(|x| x.generation != g) {
            return Err(SessionError::ConsentRequired);
        }
        let mut s = if let CommandKind::Start { .. } = &kind {
            if sid.is_some() || tid.is_none() {
                return Err(SessionError::InvalidInput);
            }
            let gr = gr.ok_or(SessionError::ConsentRequired)?;
            CodingSession {
                id: Uuid::new_v4(),
                project_id: p,
                run_id: Uuid::new_v4(),
                provider,
                external_id: Some(Uuid::new_v4().to_string()),
                root: gr.root,
                grant_generation: g,
                revision: 1,
                state: SessionState::Starting,
                outcome: RunOutcome::None,
                conversation_started: false,
            }
        } else {
            let mut s = session(&mut tx, p, sid.ok_or(SessionError::InvalidInput)?).await?;
            if s.provider != provider {
                return Err(SessionError::Conflict);
            }
            if !stop && s.grant_generation != g {
                return Err(SessionError::ConsentRequired);
            }
            let allowed = match &kind {
                CommandKind::Resume { .. } => {
                    matches!(s.state, SessionState::Idle | SessionState::Interrupted)
                }
                CommandKind::Reply { .. } => s.state == SessionState::AwaitingApproval,
                _ => !s.state.is_settled(),
            };
            if !allowed {
                return Err(SessionError::Conflict);
            }
            if matches!(kind, CommandKind::Resume { .. }) {
                s.run_id = Uuid::new_v4();
            }
            s
        };
        if let CommandKind::Reply {
            approval_id,
            expected_revision,
            ..
        } = &kind
        {
            let a: SessionApproval = dec(sqlx::query_scalar(
                "SELECT payload FROM session_approvals WHERE id=? AND session_id=?",
            )
            .bind(approval_id.to_string())
            .bind(s.id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(er)?
            .ok_or(SessionError::Conflict)?)?;
            if a.state != ApprovalState::Pending
                || a.revision != *expected_revision
                || a.run_id != s.run_id
            {
                return Err(SessionError::Conflict);
            }
        }
        if matches!(kind, CommandKind::Start { .. }) {
            sqlx::query("INSERT INTO coding_sessions VALUES(?,?,?)")
                .bind(s.id.to_string())
                .bind(p.to_string())
                .bind(enc(&s)?)
                .execute(&mut *tx)
                .await
                .map_err(er)?;
            let n=sqlx::query("INSERT INTO task_session_links SELECT id,?,project_id FROM project_tasks WHERE id=? AND project_id=?").bind(s.id.to_string()).bind(tid.unwrap().to_string()).bind(p.to_string()).execute(&mut *tx).await.map_err(er)?.rows_affected();
            if n == 0 {
                return Err(SessionError::NotFound);
            }
        }
        let o = SessionOperation {
            id: Uuid::new_v4(),
            project_id: p,
            session_id: s.id,
            run_id: s.run_id,
            grant_generation: s.grant_generation,
            key,
            kind,
            state: CommandState::Prepared,
        };
        sqlx::query(
            "INSERT INTO session_commands(id,session_id,key,fingerprint,payload) VALUES(?,?,?,?,?)",
        )
        .bind(o.id.to_string())
        .bind(o.session_id.to_string())
        .bind(key.to_string())
        .bind(fingerprint)
        .bind(enc(&o)?)
        .execute(&mut *tx)
        .await
        .map_err(er)?;
        let opening = match &o.kind {
            CommandKind::Start { .. } => Some(SessionEventPayload::SessionCreated),
            CommandKind::Resume { .. } => {
                Some(state_changed(SessionState::Starting, RunOutcome::None))
            }
            _ => None,
        };
        let prepared = SessionEventPayload::CommandChanged {
            operation_id: o.id,
            state: CommandState::Prepared,
        };
        for payload in opening.into_iter().chain([prepared]) {
            let e = event(&s, payload);
            append(&mut tx, &mut s, e, Some(o.id), &now).await?;
        }
        tx.commit().await.map_err(er)?;
        Ok(o)
    }
    async fn mark_dispatching(&self, id: Uuid) -> Result<(), SessionError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(er)?;
        let mut o = operation(&mut tx, id).await?;
        if o.state != CommandState::Prepared {
            return Err(SessionError::Conflict);
        }
        let s = session(&mut tx, o.project_id, o.session_id).await?;
        if !matches!(o.kind, CommandKind::Stop)
            && grant(&mut tx, o.project_id, s.provider)
                .await?
                .is_none_or(|g| g.generation != o.grant_generation || g.root != s.root)
        {
            return Err(SessionError::ConsentRequired);
        }
        if let CommandKind::Reply {
            approval_id,
            expected_revision,
            ..
        } = &o.kind
        {
            let a: SessionApproval = dec(sqlx::query_scalar(
                "SELECT payload FROM session_approvals WHERE id=?",
            )
            .bind(approval_id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(er)?)?;
            if a.state != ApprovalState::Pending
                || a.revision != *expected_revision
                || a.run_id != o.run_id
            {
                return Err(SessionError::Conflict);
            }
            let mut claimed = a;
            claimed.revision = claimed
                .revision
                .checked_add(1)
                .ok_or(SessionError::Conflict)?;
            sqlx::query("UPDATE session_approvals SET payload=? WHERE id=?")
                .bind(enc(&claimed)?)
                .bind(claimed.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(er)?;
        }
        o.state = CommandState::Dispatching;
        save_op(&mut tx, &o).await?;
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn apply(
        &self,
        id: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let mut o = operation(&mut tx, id).await?;
        if !matches!(o.state, CommandState::Dispatching | CommandState::Unknown) {
            return Err(SessionError::Conflict);
        }
        let mut s = session(&mut tx, o.project_id, o.session_id).await?;
        for e in events {
            append(&mut tx, &mut s, e, Some(id), &now).await?;
        }
        settle(&mut tx, &mut o, &mut s, CommandState::Acknowledged, &now).await?;
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn ingest(
        &self,
        id: Uuid,
        run: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let row: Option<String> =
            sqlx::query_scalar("SELECT payload FROM coding_sessions WHERE id=?")
                .bind(id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(er)?;
        let mut s: CodingSession = dec(row.ok_or(SessionError::NotFound)?)?;
        if s.run_id != run {
            return Err(SessionError::Conflict);
        }
        for e in events {
            if recorded(&mut tx, &e).await? {
                continue;
            }
            // A repeated start was skipped the first time too, so its ID is not in the log and
            // it can only be recognized by what it says, even after the run has settled.
            if s.conversation_started && e.payload == SessionEventPayload::ConversationStarted {
                continue;
            }
            // A stop can settle a run before its start is read. That the conversation exists is
            // then still news, because the next run has to continue it.
            if s.state.is_settled() && e.payload != SessionEventPayload::ConversationStarted {
                return Err(SessionError::Conflict);
            }
            match &e.payload {
                SessionEventPayload::ApprovalAsked { .. } => {
                    let g = grant(&mut tx, s.project_id, s.provider).await?;
                    if g.is_none_or(|g| g.generation != s.grant_generation || g.root != s.root) {
                        return Err(SessionError::ConsentRequired);
                    }
                }
                SessionEventPayload::StateChanged { .. }
                | SessionEventPayload::ApprovalWithdrawn { .. }
                | SessionEventPayload::RequestRefused { .. }
                | SessionEventPayload::OutputAdded { .. }
                | SessionEventPayload::ToolStarted { .. }
                | SessionEventPayload::ToolFinished { .. }
                | SessionEventPayload::UsageReported { .. }
                | SessionEventPayload::ErrorReported { .. }
                | SessionEventPayload::RetryReported
                | SessionEventPayload::ConversationStarted => {}
                // Decisions and command results only come from commands.
                _ => return Err(SessionError::InvalidInput),
            }
            append(&mut tx, &mut s, e, None, &now).await?;
        }
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn cancel_prepared(&self, id: Uuid, now: String) -> Result<(), SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let mut o = operation(&mut tx, id).await?;
        if o.state != CommandState::Prepared {
            return Err(SessionError::Conflict);
        }
        settle_unsent(&mut tx, &mut o, CommandState::Cancelled, &now).await?;
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn mark_not_dispatched(&self, id: Uuid, now: String) -> Result<(), SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let mut o = operation(&mut tx, id).await?;
        if !matches!(o.state, CommandState::Dispatching | CommandState::Unknown) {
            return Err(SessionError::Conflict);
        }
        settle_unsent(&mut tx, &mut o, CommandState::Failed, &now).await?;
        let s = session(&mut tx, o.project_id, o.session_id).await?;
        reopen_unanswered(&mut tx, &o, &s).await?;
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn mark_uncertain(&self, id: Uuid, now: String) -> Result<(), SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let mut o = operation(&mut tx, id).await?;
        if !matches!(o.state, CommandState::Dispatching | CommandState::Unknown) {
            return Err(SessionError::Conflict);
        }
        let mut s = session(&mut tx, o.project_id, o.session_id).await?;
        settle(&mut tx, &mut o, &mut s, CommandState::Unknown, &now).await?;
        void_answered(&mut tx, &o).await?;
        if o.run_id == s.run_id && !s.state.is_settled() && s.state != SessionState::Unknown {
            let e = event(
                &s,
                state_changed(SessionState::Unknown, RunOutcome::Unknown),
            );
            append(&mut tx, &mut s, e, Some(id), &now).await?;
        }
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn pending_operations(
        &self,
        provider: SessionProviderKind,
    ) -> Result<Vec<SessionOperation>, SessionError> {
        let rows: Vec<(String, String)> = sqlx::query_as(concat!("SELECT c.payload,s.payload FROM session_commands c JOIN coding_sessions s ON s.id=c.session_id WHERE ", owner!(), "=? AND CASE WHEN json_valid(c.payload) THEN json_extract(c.payload,'$.state') IN('prepared','dispatching','unknown') ELSE 1 END ORDER BY c.rowid"))
            .bind(provider.as_str())
            .fetch_all(&self.pool)
            .await
            .map_err(er)?;
        let mut pending = vec![];
        for (o, s) in rows {
            let Ok(s) = dec::<CodingSession>(s) else {
                continue;
            };
            let o: SessionOperation = dec(o)?;
            // An unknown command stays unknown in history, but once its run has ended
            // or been replaced there is nothing left to reconcile.
            if o.state != CommandState::Unknown || (o.run_id == s.run_id && !s.state.is_settled()) {
                pending.push(o);
            }
        }
        Ok(pending)
    }
    async fn active_sessions(
        &self,
        provider: SessionProviderKind,
        p: Option<Uuid>,
    ) -> Result<ActiveSessions, SessionError> {
        let rows: Vec<String> = sqlx::query_scalar(concat!(
            "SELECT s.payload FROM coding_sessions s WHERE ",
            owner!(),
            "=?1 AND (?2 IS NULL OR s.project_id=?2) ORDER BY s.id"
        ))
        .bind(provider.as_str())
        .bind(p.map(|p| p.to_string()))
        .fetch_all(&self.pool)
        .await
        .map_err(er)?;
        let mut active = ActiveSessions::default();
        for row in rows {
            match dec::<CodingSession>(row) {
                Ok(session) if session.state.is_settled() => {}
                Ok(session) => active.sessions.push(session),
                Err(_) => active.unreadable += 1,
            }
        }
        Ok(active)
    }
    async fn reconcile_session(
        &self,
        id: Uuid,
        truth: ProviderTruth,
        now: String,
    ) -> Result<(), SessionError> {
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        let mut s: CodingSession = dec(sqlx::query_scalar(
            "SELECT payload FROM coding_sessions WHERE id=?",
        )
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(er)?)?;
        let next = match truth.status {
            TruthStatus::Applied => {
                let next = projected(&truth.events);
                for e in truth.events {
                    append(&mut tx, &mut s, e, None, &now).await?;
                }
                next
            }
            TruthStatus::PermissionUnavailable => {
                Some((SessionState::Interrupted, RunOutcome::Unknown))
            }
            _ => Some((SessionState::Unknown, RunOutcome::Unknown)),
        };
        if let Some((state, outcome)) = next
            && (state != s.state || outcome != s.outcome)
        {
            let e = event(&s, state_changed(state, outcome));
            append(&mut tx, &mut s, e, None, &now).await?;
        }
        tx.commit().await.map_err(er)?;
        Ok(())
    }
    async fn snapshot(&self, p: Uuid, id: Uuid) -> Result<SessionSnapshot, SessionError> {
        let mut tx = self.pool.begin().await.map_err(er)?;
        let s = session(&mut tx, p, id).await?;
        let log: String = sqlx::query_scalar("SELECT id FROM session_log_identity")
            .fetch_one(&mut *tx)
            .await
            .map_err(er)?;
        let n: i64 = sqlx::query_scalar(
            // Not the highest stored event: deleting a session must not move the log back.
            "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name='session_events'),0)",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(er)?;
        // A change is shown only to a user who can still decide about it.
        let consented = grant(&mut tx, p, s.provider)
            .await?
            .is_some_and(|g| g.generation == s.grant_generation && g.root == s.root);
        let approvals = sqlx::query_as("SELECT a.payload,d.payload FROM session_approvals a LEFT JOIN session_approval_details d ON d.approval_id=a.id AND ? AND json_extract(a.payload,'$.state')='pending' WHERE a.session_id=?")
            .bind(consented)
            .bind(id.to_string())
            .fetch_all(&mut *tx)
            .await
            .map_err(er)?
            .into_iter()
            .map(with_detail)
            .collect::<Result<_, _>>()?;
        // Ended here, because a forgotten reader would keep deleted text in the log.
        tx.commit().await.map_err(er)?;
        Ok(SessionSnapshot {
            session: s,
            approvals,
            cursor: SessionCursor {
                log_id: log.parse().map_err(|_| SessionError::Storage)?,
                session_id: id,
                schema_version: SESSION_SCHEMA_VERSION,
                after_seq: n.to_string(),
                as_of_seq: n.to_string(),
            },
        })
    }
    async fn page(
        &self,
        p: Uuid,
        mut c: SessionCursor,
        limit: u32,
    ) -> Result<SessionPage, SessionError> {
        let snap = self.snapshot(p, c.session_id).await?;
        let a = c
            .after_seq
            .parse::<i64>()
            .map_err(|_| SessionError::CursorReset)?;
        let high = c
            .as_of_seq
            .parse::<i64>()
            .map_err(|_| SessionError::CursorReset)?;
        let latest = snap
            .cursor
            .as_of_seq
            .parse::<i64>()
            .map_err(|_| SessionError::Storage)?;
        if c.log_id != snap.cursor.log_id
            || c.schema_version != SESSION_SCHEMA_VERSION
            || a < 0
            || high < a
            || high > latest
        {
            return Err(SessionError::CursorReset);
        }
        if limit == 0 || limit > 100 {
            return Err(SessionError::InvalidInput);
        }
        if a == high {
            c.as_of_seq = latest.to_string();
        }
        let high = c.as_of_seq.parse::<i64>().unwrap();
        let mut events:Vec<SessionEvent>=sqlx::query_scalar::<_,String>("SELECT payload FROM session_events WHERE session_id=? AND seq>? AND seq<=? ORDER BY seq LIMIT ?").bind(c.session_id.to_string()).bind(a).bind(high).bind(limit+1).fetch_all(&self.pool).await.map_err(er)?.into_iter().map(dec).collect::<Result<_,_>>()?;
        let has_more = events.len() > limit as usize;
        events.truncate(limit as usize);
        c.after_seq = if has_more {
            events.last().unwrap().seq.clone()
        } else {
            high.to_string()
        };
        Ok(SessionPage {
            events,
            cursor: c,
            has_more,
        })
    }
    async fn prompts(
        &self,
        p: Uuid,
        s: Uuid,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SessionPromptPage, SessionError> {
        if limit == 0 || limit > 100 {
            return Err(SessionError::InvalidInput);
        }
        let mut tx = self.pool.begin().await.map_err(er)?;
        session(&mut tx, p, s).await?;
        let after: i64 = match after {
            Some(id) => {
                sqlx::query_scalar("SELECT rowid FROM session_commands WHERE id=? AND session_id=?")
                    .bind(id.to_string())
                    .bind(s.to_string())
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(er)?
                    .ok_or(SessionError::CursorReset)?
            }
            None => 0,
        };
        let mut prompts = sqlx::query_scalar::<_, String>("SELECT payload FROM session_commands WHERE session_id=? AND rowid>? AND json_extract(payload,'$.kind.kind') IN('start','resume') ORDER BY rowid LIMIT ?")
            .bind(s.to_string())
            .bind(after)
            .bind(limit + 1)
            .fetch_all(&mut *tx)
            .await
            .map_err(er)?
            .into_iter()
            .map(|payload| {
                let o: SessionOperation = dec(payload)?;
                match o.kind {
                    CommandKind::Start { prompt } | CommandKind::Resume { prompt } => {
                        Ok(SessionPrompt {
                            operation_id: o.id,
                            run_id: o.run_id,
                            text: prompt,
                        })
                    }
                    _ => Err(SessionError::Storage),
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Ended here, because a forgotten reader would keep deleted text in the log.
        tx.commit().await.map_err(er)?;
        let has_more = prompts.len() > limit as usize;
        prompts.truncate(limit as usize);
        Ok(SessionPromptPage { prompts, has_more })
    }
    async fn titles(&self, p: Uuid) -> Result<Vec<SessionTitle>, SessionError> {
        sqlx::query_as::<_, (String, String, Option<String>)>("SELECT c.session_id,substr(json_extract(c.payload,'$.kind.prompt'),1,?),(SELECT json_extract(e.payload,'$.occurred_at') FROM session_events e WHERE e.session_id=c.session_id ORDER BY e.seq LIMIT 1) FROM session_commands c JOIN coding_sessions s ON s.id=c.session_id WHERE s.project_id=? AND json_extract(c.payload,'$.kind.kind')='start' ORDER BY c.rowid DESC")
            .bind(SESSION_TITLE_LIMIT as i64)
            .bind(p.to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(er)?
            .into_iter()
            .map(|(id, title, started_at)| {
                Ok(SessionTitle {
                    session_id: id.parse().map_err(|_| SessionError::Storage)?,
                    title,
                    started_at,
                })
            })
            .collect()
    }
    async fn list_approvals(&self) -> Result<Vec<SessionApproval>, SessionError> {
        sqlx::query_as("SELECT a.payload,d.payload FROM session_approvals a LEFT JOIN session_approval_details d ON d.approval_id=a.id JOIN(SELECT id,project_id,CASE WHEN json_valid(payload) THEN payload END payload FROM coding_sessions) s ON s.id=a.session_id JOIN session_grants g ON g.project_id=s.project_id AND g.provider=json_extract(s.payload,'$.provider') WHERE json_extract(a.payload,'$.state')='pending' AND json_extract(s.payload,'$.state')='awaiting_approval' AND json_extract(a.payload,'$.run_id')=json_extract(s.payload,'$.run_id') AND g.generation=json_extract(s.payload,'$.grant_generation') AND (g.provider<>?1 OR g.disclosure_version=?2) ORDER BY a.rowid")
            .bind(SessionProviderKind::Claude.as_str())
            .bind(CLAUDE_DISCLOSURE_VERSION)
            .fetch_all(&self.pool)
            .await
            .map_err(er)?
            .into_iter()
            .map(with_detail)
            .collect()
    }
    async fn reply_outcome(
        &self,
        s: Uuid,
        approval: Uuid,
    ) -> Result<Option<ReplyOutcome>, SessionError> {
        let last: Option<String> = sqlx::query_scalar("SELECT payload FROM session_events WHERE session_id=? AND json_extract(payload,'$.payload.type') IN('approval_resolved','approval_withdrawn') AND json_extract(payload,'$.payload.approval_id')=? ORDER BY seq DESC LIMIT 1")
            .bind(s.to_string())
            .bind(approval.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(er)?;
        let Some(last) = last else {
            return Ok(None);
        };
        Ok(match dec::<SessionEvent>(last)?.payload {
            SessionEventPayload::ApprovalResolved { decision, .. } => Some(match decision {
                Decision::Once => ReplyOutcome::Applied,
                Decision::Reject => ReplyOutcome::Denied,
            }),
            SessionEventPayload::ApprovalWithdrawn { reason, .. } => {
                Some(ReplyOutcome::NotApplied { reason })
            }
            _ => None,
        })
    }
    async fn delete_session(&self, p: Uuid, id: Uuid) -> Result<(), SessionError> {
        // The write lock keeps the session from being resumed between the check and the delete.
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        if !session(&mut tx, p, id).await?.state.is_settled() {
            return Err(SessionError::Conflict);
        }
        delete(&mut tx, &id.to_string()).await?;
        tx.sessions_removed();
        tx.commit().await.map_err(er)
    }
    async fn delete_expired_claude_sessions(&self, before: String) -> Result<u64, SessionError> {
        let before = chrono::DateTime::parse_from_rfc3339(&before)
            .map_err(|_| SessionError::InvalidInput)?;
        let mut tx = ErasingWrite::begin(&self.pool).await.map_err(er)?;
        // SQL that reads broken JSON fails as a whole, so each value is checked first.
        let sessions: Vec<(String, String, Option<String>)> = sqlx::query_as("SELECT s.id,s.payload,(SELECT CASE WHEN json_valid(e.payload) THEN CAST(json_extract(e.payload,'$.occurred_at') AS TEXT) END FROM session_events e WHERE e.session_id=s.id ORDER BY e.seq DESC LIMIT 1) FROM coding_sessions s WHERE CASE WHEN json_valid(s.payload) THEN json_extract(s.payload,'$.provider')=? ELSE 1 END")
            .bind(SessionProviderKind::Claude.as_str())
            .fetch_all(&mut *tx)
            .await
            .map_err(er)?;
        let (mut deleted, mut unreadable) = (0, 0);
        for (id, payload, last_event) in sessions {
            let session = dec::<CodingSession>(payload).ok();
            let last_event =
                last_event.and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok());
            let (Some(session), Some(last_event)) = (session, last_event) else {
                unreadable += 1;
                continue;
            };
            if session.state.is_settled() && last_event < before {
                delete(&mut tx, &id).await?;
                tx.sessions_removed();
                deleted += 1;
            }
        }
        tx.commit().await.map_err(er)?;
        if unreadable > 0 {
            tracing::warn!(
                unreadable,
                "Some sessions could not be read and were not expired"
            );
        }
        Ok(deleted)
    }
}
