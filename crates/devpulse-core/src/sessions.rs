use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
/// The event contract that new events and cursors use. Version 2 added run activity.
pub const SESSION_SCHEMA_VERSION: u16 = 2;
/// Limits for one activity event, in characters.
pub const OUTPUT_TEXT_LIMIT: usize = 8_000;
pub const TOOL_NAME_LIMIT: usize = 200;
pub const TOOL_TARGET_LIMIT: usize = 1_024;
pub const ERROR_TEXT_LIMIT: usize = 2_000;
/// How much of the first prompt names a session in a list, in characters.
pub const SESSION_TITLE_LIMIT: usize = 200;
macro_rules! models {($($i:item)*)=>{$(#[cfg_attr(feature="specta",derive(specta::Type))] #[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)] $i)*}}
models! {
#[serde(rename_all="snake_case")] pub enum SessionState {Starting,Running,AwaitingApproval,Idle,Interrupted,Failed,Unknown}
#[serde(rename_all="snake_case")] pub enum RunOutcome {None,Succeeded,Denied,Cancelled,Failed,Unknown}
#[serde(rename_all="snake_case")] pub enum ApprovalState {Pending,Resolved,Unavailable}
#[serde(rename_all="snake_case")] pub enum Decision {Once,Reject}
#[serde(rename_all="snake_case")] pub enum CommandState {Prepared,Dispatching,Acknowledged,Failed,Unknown,Cancelled}
#[serde(rename_all="snake_case")] pub enum SessionError {NotFound,NotTrusted,ConsentRequired,Conflict,InvalidInput,Unavailable,CursorReset,Recovering,Storage}
pub struct SessionGrant {pub project_id:Uuid,pub provider:SessionProviderKind,pub generation:Uuid,pub root:String}
pub struct CodingSession {pub id:Uuid,pub project_id:Uuid,pub run_id:Uuid,pub provider:SessionProviderKind,/** The provider's conversation, chosen by Devpulse and saved before anything is launched. */ pub external_id:Option<String>,pub root:String,pub grant_generation:Uuid,pub revision:i32,pub state:SessionState,pub outcome:RunOutcome}
pub struct SessionApproval {pub id:Uuid,pub project_id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub revision:i32,pub provider_request_id:String,pub action:String,pub resources:Vec<String>,pub state:ApprovalState}
#[serde(tag="kind",rename_all="snake_case")] pub enum CommandKind {Start{prompt:String},Resume{prompt:String},Reply{approval_id:Uuid,expected_revision:i32,decision:Decision},Stop}
pub struct SessionOperation {pub id:Uuid,pub project_id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub grant_generation:Uuid,pub key:Uuid,pub kind:CommandKind,pub state:CommandState}
/// How a tool call ended, as the provider reported it.
#[serde(rename_all="snake_case")] pub enum ToolOutcome {Succeeded,Failed}
/// Why a request ended without a user's decision.
#[serde(rename_all="snake_case")] pub enum WithdrawnReason {Expired,ConnectionLost}
#[serde(tag="type",rename_all="snake_case")] pub enum SessionEventPayload {SessionCreated,StateChanged{state:SessionState,outcome:RunOutcome},ApprovalAsked{approval:SessionApproval},ApprovalResolved{approval_id:Uuid,decision:Decision},ApprovalWithdrawn{approval_id:Uuid,reason:WithdrawnReason},CommandChanged{operation_id:Uuid,state:CommandState},RecoveryBlocked{code:String},OutputAdded{text:String},ToolStarted{call_id:String,tool:String,target:String},ToolFinished{call_id:String,outcome:ToolOutcome},UsageReported{input_tokens:u32,output_tokens:u32,cost_microusd:Option<u32>},ErrorReported{message:String}}
pub struct SessionEvent {pub id:Uuid,pub project_id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub seq:String,pub schema_version:u16,pub operation_id:Option<Uuid>,pub causation_id:Option<Uuid>,pub occurred_at:String,pub payload:SessionEventPayload}
pub struct SessionCursor {pub log_id:Uuid,pub session_id:Uuid,pub schema_version:u16,pub after_seq:String,pub as_of_seq:String}
pub struct SessionSnapshot {pub session:CodingSession,pub approvals:Vec<SessionApproval>,pub cursor:SessionCursor}
pub struct SessionPage {pub events:Vec<SessionEvent>,pub cursor:SessionCursor,pub has_more:bool}
/// What the user typed to start or continue a session. For the user's own screen: never for agent tools or logs.
pub struct SessionPrompt {/** Matches the operation of the events that the prompt caused. */ pub operation_id:Uuid,pub run_id:Uuid,pub text:String}
pub struct SessionPromptPage {pub prompts:Vec<SessionPrompt>,pub has_more:bool}
/// The start of a session's first prompt.
pub struct SessionTitle {pub session_id:Uuid,pub title:String}
pub struct ProviderEvent {pub id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub payload:SessionEventPayload}
#[serde(rename_all="snake_case")] pub enum TruthStatus {NotDispatched,Applied,Unknown,PermissionUnavailable}
pub struct ProviderTruth {pub status:TruthStatus,pub events:Vec<ProviderEvent>}
}
/// Who runs a session. Consent for one provider never covers another.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionProviderKind {
    #[serde(rename = "fake")]
    Simulation,
    Claude,
}
impl SessionProviderKind {
    /// The stored identity, the same one used in session history.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Simulation => "fake",
            Self::Claude => "claude",
        }
    }
}
impl SessionState {
    /// A settled run needs no supervision and cannot be stopped or approved.
    pub fn is_settled(&self) -> bool {
        matches!(self, Self::Idle | Self::Interrupted | Self::Failed)
    }
}
impl CommandKind {
    pub fn validate(&self) -> Result<(), SessionError> {
        if let Self::Start { prompt } | Self::Resume { prompt } = self
            && (prompt.trim().is_empty() || prompt.chars().count() > 8000)
        {
            return Err(SessionError::InvalidInput);
        }
        Ok(())
    }
}
impl ProviderEvent {
    pub fn validate(&self) -> Result<(), SessionError> {
        let size = serde_json::to_vec(self)
            .map_err(|_| SessionError::InvalidInput)?
            .len();
        if size > 65536 {
            return Err(SessionError::InvalidInput);
        }
        let up_to = |text: &str, limit| text.chars().count() <= limit;
        let filled = |text: &str, limit| !text.is_empty() && up_to(text, limit);
        let valid = match &self.payload {
            SessionEventPayload::ApprovalAsked { approval } => {
                !approval.action.trim().is_empty()
                    && up_to(&approval.action, 200)
                    && approval.resources.len() <= 100
                    && approval.resources.iter().all(|r| up_to(r, 1024))
            }
            SessionEventPayload::OutputAdded { text } => filled(text, OUTPUT_TEXT_LIMIT),
            SessionEventPayload::ToolStarted {
                call_id,
                tool,
                target,
            } => {
                filled(call_id, TOOL_NAME_LIMIT)
                    && filled(tool, TOOL_NAME_LIMIT)
                    && up_to(target, TOOL_TARGET_LIMIT)
            }
            SessionEventPayload::ToolFinished { call_id, .. } => filled(call_id, TOOL_NAME_LIMIT),
            SessionEventPayload::ErrorReported { message } => filled(message, ERROR_TEXT_LIMIT),
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(SessionError::InvalidInput)
        }
    }
}
#[async_trait]
pub trait SessionRepository: Send + Sync {
    async fn grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
    ) -> Result<Option<SessionGrant>, SessionError>;
    async fn set_grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        enabled: bool,
        root: String,
    ) -> Result<Option<SessionGrant>, SessionError>;
    async fn list_sessions(
        &self,
        p: Uuid,
        t: Option<Uuid>,
    ) -> Result<Vec<CodingSession>, SessionError>;
    async fn link_task(&self, p: Uuid, t: Uuid, s: Uuid) -> Result<(), SessionError>;
    #[allow(clippy::too_many_arguments)]
    async fn prepare(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        s: Option<Uuid>,
        t: Option<Uuid>,
        key: Uuid,
        g: Uuid,
        kind: CommandKind,
        now: String,
    ) -> Result<SessionOperation, SessionError>;
    async fn mark_dispatching(&self, id: Uuid) -> Result<(), SessionError>;
    async fn apply(
        &self,
        id: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError>;
    /// Records what a run reported outside any command, all or nothing. Events already
    /// recorded are skipped; a run that ended or was replaced can add nothing.
    async fn ingest(
        &self,
        session: Uuid,
        run: Uuid,
        events: Vec<ProviderEvent>,
        now: String,
    ) -> Result<(), SessionError>;
    async fn cancel_prepared(&self, id: Uuid, now: String) -> Result<(), SessionError>;
    /// The provider confirmed that a claimed command never reached it.
    async fn mark_not_dispatched(&self, id: Uuid, now: String) -> Result<(), SessionError>;
    async fn mark_uncertain(&self, id: Uuid, now: String) -> Result<(), SessionError>;
    async fn pending_operations(&self) -> Result<Vec<SessionOperation>, SessionError>;
    async fn recovery_sessions(&self) -> Result<Vec<CodingSession>, SessionError>;
    async fn reconcile_session(
        &self,
        id: Uuid,
        truth: ProviderTruth,
        now: String,
    ) -> Result<(), SessionError>;
    async fn snapshot(&self, p: Uuid, s: Uuid) -> Result<SessionSnapshot, SessionError>;
    async fn page(
        &self,
        p: Uuid,
        c: SessionCursor,
        limit: u32,
    ) -> Result<SessionPage, SessionError>;
    /// Reads a session's prompts in the order they were sent, after the given operation.
    async fn prompts(
        &self,
        p: Uuid,
        s: Uuid,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SessionPromptPage, SessionError>;
    /// Names a project's sessions, the most recently started first.
    async fn titles(&self, p: Uuid) -> Result<Vec<SessionTitle>, SessionError>;
    async fn list_approvals(&self) -> Result<Vec<SessionApproval>, SessionError>;
}
#[async_trait]
pub trait SessionProvider: Send + Sync {
    fn kind(&self) -> SessionProviderKind;
    async fn dispatch(
        &self,
        o: SessionOperation,
        s: CodingSession,
    ) -> Result<Vec<ProviderEvent>, SessionError>;
    async fn inspect(
        &self,
        o: SessionOperation,
        s: CodingSession,
    ) -> Result<ProviderTruth, SessionError>;
    async fn inspect_session(&self, s: CodingSession) -> Result<ProviderTruth, SessionError>;
    fn permissions_durable(&self) -> bool;
}
