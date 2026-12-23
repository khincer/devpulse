use crate::*;
use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use uuid::Uuid;

const PROVIDER_TIMEOUT: Duration = Duration::from_secs(5);

async fn bounded<T>(
    request: impl Future<Output = Result<T, SessionError>>,
) -> Result<T, SessionError> {
    tokio::time::timeout(PROVIDER_TIMEOUT, request)
        .await
        .unwrap_or(Err(SessionError::Unavailable))
}

pub struct SessionService<R, P> {
    pub repository: R,
    pub provider: P,
    /// One command at a time across all projects. Revisit before real providers.
    gate: tokio::sync::Mutex<()>,
    recovered: AtomicBool,
}

impl<R: SessionRepository, P: SessionProvider> SessionService<R, P> {
    pub fn new(repository: R, provider: P) -> Self {
        Self {
            repository,
            provider,
            gate: tokio::sync::Mutex::new(()),
            recovered: AtomicBool::new(true),
        }
    }

    /// For startup: every control is refused until one recovery pass succeeds.
    pub fn awaiting_recovery(repository: R, provider: P) -> Self {
        Self {
            recovered: AtomicBool::new(false),
            ..Self::new(repository, provider)
        }
    }

    pub async fn execute(
        &self,
        project_id: Uuid,
        task_id: Option<Uuid>,
        session_id: Option<Uuid>,
        key: Uuid,
        kind: CommandKind,
        now: String,
    ) -> Result<CodingSession, SessionError> {
        let _gate = self.gate.lock().await;
        self.recover_once(&now).await?;
        let generation = self
            .repository
            .grant(project_id)
            .await?
            .map_or(Uuid::nil(), |grant| grant.generation);
        let operation = self
            .repository
            .prepare(
                project_id,
                session_id,
                task_id,
                key,
                generation,
                kind,
                now.clone(),
            )
            .await?;
        match operation.state {
            CommandState::Acknowledged => return self.current(&operation).await,
            CommandState::Prepared => {}
            _ => return Err(SessionError::Conflict),
        }
        if let Err(error) = self.repository.mark_dispatching(operation.id).await {
            // Nothing was sent, so do not leave an intent for a later pass to find.
            self.repository.cancel_prepared(operation.id, now).await?;
            return Err(error);
        }
        let session = self.current(&operation).await?;
        let result = match bounded(self.provider.dispatch(operation.clone(), session)).await {
            Ok(events) => {
                self.repository
                    .apply(operation.id, events, now.clone())
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            self.repository.mark_uncertain(operation.id, now).await?;
            return Err(error);
        }
        self.current(&operation).await
    }

    pub async fn recover(&self, now: String) -> Result<(), SessionError> {
        let _gate = self.gate.lock().await;
        self.reconcile(&now).await
    }

    /// Retries a failed startup recovery; does nothing once a pass has succeeded.
    pub async fn ensure_recovered(&self, now: String) -> Result<(), SessionError> {
        let _gate = self.gate.lock().await;
        self.recover_once(&now).await
    }

    async fn recover_once(&self, now: &str) -> Result<(), SessionError> {
        if self.recovered.load(Ordering::Acquire) {
            return Ok(());
        }
        self.reconcile(now)
            .await
            .map_err(|_| SessionError::Recovering)
    }

    async fn current(&self, operation: &SessionOperation) -> Result<CodingSession, SessionError> {
        Ok(self
            .repository
            .snapshot(operation.project_id, operation.session_id)
            .await?
            .session)
    }

    /// Asks the provider what happened. Never dispatches. Bad provider answers only
    /// affect their own session; storage failures abort the pass.
    async fn reconcile(&self, now: &str) -> Result<(), SessionError> {
        for operation in self.repository.pending_operations().await? {
            let id = operation.id;
            if operation.state == CommandState::Prepared {
                self.repository.cancel_prepared(id, now.into()).await?;
                continue;
            }
            let session = self.current(&operation).await?;
            match bounded(self.provider.inspect(operation, session)).await {
                Ok(truth) if truth.status == TruthStatus::Applied => {
                    match self.repository.apply(id, truth.events, now.into()).await {
                        Err(SessionError::Storage) => return Err(SessionError::Storage),
                        Err(_) => self.repository.mark_uncertain(id, now.into()).await?,
                        Ok(()) => {}
                    }
                }
                // A process-local provider also "never saw" actions it forgot in a restart.
                Ok(truth)
                    if truth.status == TruthStatus::NotDispatched
                        && self.provider.permissions_durable() =>
                {
                    self.repository.mark_not_dispatched(id, now.into()).await?
                }
                _ => self.repository.mark_uncertain(id, now.into()).await?,
            }
        }
        for session in self.repository.recovery_sessions().await? {
            let id = session.id;
            let unknown = || ProviderTruth {
                status: TruthStatus::Unknown,
                events: vec![],
            };
            let truth = bounded(self.provider.inspect_session(session))
                .await
                .unwrap_or_else(|_| unknown());
            match self
                .repository
                .reconcile_session(id, truth, now.into())
                .await
            {
                Err(SessionError::Storage) => return Err(SessionError::Storage),
                Err(_) => {
                    self.repository
                        .reconcile_session(id, unknown(), now.into())
                        .await?
                }
                Ok(()) => {}
            }
        }
        self.recovered.store(true, Ordering::Release);
        Ok(())
    }
}
