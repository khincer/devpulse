use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
/// The event contract that new events and cursors use. Version 2 added run activity, version 3
/// the start of a conversation, requests whose target changed, refused requests and retries.
pub const SESSION_SCHEMA_VERSION: u16 = 3;
/// The text a user accepts before Claude Code may run. Raising it withdraws older consent.
pub const CLAUDE_DISCLOSURE_VERSION: i64 = 1;
/// Limits for one activity event, in characters.
pub const OUTPUT_TEXT_LIMIT: usize = 8_000;
pub const TOOL_NAME_LIMIT: usize = 200;
pub const TOOL_TARGET_LIMIT: usize = 1_024;
pub const ERROR_TEXT_LIMIT: usize = 2_000;
/// Limit for the text of a proposed change, `before` and `after` together, in bytes.
pub const APPROVAL_DETAIL_LIMIT: usize = 48_000;
/// How much of the first prompt names a session in a list, in characters.
pub const SESSION_TITLE_LIMIT: usize = 200;
macro_rules! models {($($i:item)*)=>{$(#[cfg_attr(feature="specta",derive(specta::Type))] #[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)] $i)*}}
models! {
#[serde(rename_all="snake_case")] pub enum SessionState {Starting,Running,AwaitingApproval,Idle,Interrupted,Failed,Unknown}
#[serde(rename_all="snake_case")] pub enum RunOutcome {None,Succeeded,/** The user denied a request. */ Denied,/** The user denied nothing, but not every request was allowed. */ Refused,Cancelled,Failed,Unknown}
#[serde(rename_all="snake_case")] pub enum ApprovalState {Pending,Resolved,Unavailable}
#[serde(rename_all="snake_case")] pub enum Decision {Once,Reject}
#[serde(rename_all="snake_case")] pub enum CommandState {Prepared,Dispatching,Acknowledged,Failed,Unknown,Cancelled}
#[serde(rename_all="snake_case")] pub enum SessionError {NotFound,NotTrusted,ConsentRequired,Conflict,InvalidInput,Unavailable,CursorReset,Recovering,Storage,/** Devpulse does not offer this provider yet. */ GateClosed,/** The accepted disclosure is not the current one. */ DisclosureOutdated}
pub struct SessionGrant {pub project_id:Uuid,pub provider:SessionProviderKind,pub generation:Uuid,pub root:String}
pub struct CodingSession {pub id:Uuid,pub project_id:Uuid,pub run_id:Uuid,pub provider:SessionProviderKind,/** The provider's conversation, chosen by Devpulse and saved before anything is launched. */ pub external_id:Option<String>,pub root:String,pub grant_generation:Uuid,pub revision:i32,pub state:SessionState,pub outcome:RunOutcome,/** False until the provider confirms that the conversation exists. */ #[serde(default)] pub conversation_started:bool}
pub struct SessionApproval {pub id:Uuid,pub project_id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub revision:i32,pub provider_request_id:String,pub action:String,pub resources:Vec<String>,pub state:ApprovalState,/** The proposed change. Present only while the request waits, and never in an event read from the log. */ #[serde(default)] pub detail:Option<ApprovalDetail>}
/// Something about a proposed change that the user should notice.
#[serde(rename_all="snake_case")] pub enum ApprovalRisk {RunsCode,ReplacesWholeFile,ReplacesAllMatches}
#[serde(tag="kind",rename_all="snake_case")] pub enum CommandKind {Start{prompt:String},Resume{prompt:String},Reply{approval_id:Uuid,expected_revision:i32,decision:Decision},Stop}
pub struct SessionOperation {pub id:Uuid,pub project_id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub grant_generation:Uuid,pub key:Uuid,pub kind:CommandKind,pub state:CommandState}
/// How a tool call ended, as the provider reported it.
#[serde(rename_all="snake_case")] pub enum ToolOutcome {Succeeded,Failed}
/// Why a request ended without a user's decision.
#[serde(rename_all="snake_case")] pub enum WithdrawnReason {Expired,ConnectionLost,TargetChanged,/** It could not be checked whether the user still allows the session to work. */ CheckFailed}
/// What became of a user's answer to a request.
#[serde(tag="status",rename_all="snake_case")] pub enum ReplyOutcome {/** The approval was passed on. */ Applied,/** The denial was passed on. */ Denied,/** The request had ended, or could not be approved any more. Nothing was allowed. */ NotApplied{reason:WithdrawnReason}}
// Requests are rare and short-lived, so their size does not justify a box in the contract.
#[allow(clippy::large_enum_variant)] #[serde(tag="type",rename_all="snake_case")] pub enum SessionEventPayload {SessionCreated,StateChanged{state:SessionState,outcome:RunOutcome},ApprovalAsked{approval:SessionApproval},ApprovalResolved{approval_id:Uuid,decision:Decision},ApprovalWithdrawn{approval_id:Uuid,reason:WithdrawnReason},/** Devpulse denied a request without asking the user. The reason is one of its own fixed texts. */ RequestRefused{reason:String},CommandChanged{operation_id:Uuid,state:CommandState},RecoveryBlocked{code:String},OutputAdded{text:String},ToolStarted{call_id:String,tool:String,target:String},ToolFinished{call_id:String,outcome:ToolOutcome},UsageReported{input_tokens:u32,output_tokens:u32,cost_microusd:Option<u32>},ErrorReported{message:String},/** The provider is asking its model again after a request failed. */ RetryReported,ConversationStarted}
pub struct SessionEvent {pub id:Uuid,pub project_id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub seq:String,pub schema_version:u16,pub operation_id:Option<Uuid>,pub causation_id:Option<Uuid>,pub occurred_at:String,pub payload:SessionEventPayload}
pub struct SessionCursor {pub log_id:Uuid,pub session_id:Uuid,pub schema_version:u16,pub after_seq:String,pub as_of_seq:String}
pub struct SessionSnapshot {pub session:CodingSession,pub approvals:Vec<SessionApproval>,pub cursor:SessionCursor}
pub struct SessionPage {pub events:Vec<SessionEvent>,pub cursor:SessionCursor,pub has_more:bool}
/// What the user typed to start or continue a session. For the user's own screen: never for agent tools or logs.
pub struct SessionPrompt {/** Matches the operation of the events that the prompt caused. */ pub operation_id:Uuid,pub run_id:Uuid,pub text:String}
pub struct SessionPromptPage {pub prompts:Vec<SessionPrompt>,pub has_more:bool}
/// The start of a session's first prompt, and when that was sent.
pub struct SessionTitle {pub session_id:Uuid,pub title:String,/** When the session began, in RFC 3339. */ pub started_at:Option<String>}
pub struct ProviderEvent {pub id:Uuid,pub session_id:Uuid,pub run_id:Uuid,pub payload:SessionEventPayload}
#[serde(rename_all="snake_case")] pub enum TruthStatus {NotDispatched,Applied,Unknown,PermissionUnavailable}
pub struct ProviderTruth {pub status:TruthStatus,pub events:Vec<ProviderEvent>}
}
/// Where an edit changes a file. For more than one match, this is about the first.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditPlace {
    /// The line of the file in which the replaced text begins, counted from 1.
    pub line: u32,
    /// How many places are changed.
    pub matches: u32,
    /// Missing if the text around the change cannot be shown exactly.
    pub around: Option<UnchangedText>,
}
/// What stays as it is right before and right after a replaced text: up to three lines on each
/// side, and the rest of the line in which the replaced text begins or ends.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnchangedText {
    pub above: String,
    pub below: String,
}
/// The change a request proposes. `before`, `after` and the text around them can hold secrets:
/// they are shown only while the request waits and never enter the event log.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDetail {
    /// `Edit` or `Write`.
    pub tool: String,
    /// Relative to the project.
    pub path: String,
    /// The text to replace, or the current text of a file that would be rewritten.
    pub before: Option<String>,
    pub after: String,
    /// Missing if the whole file is written.
    pub place: Option<EditPlace>,
    pub replace_all: bool,
    pub creates_file: bool,
    pub risks: Vec<ApprovalRisk>,
    /// RFC 3339, in UTC.
    pub expires_at: String,
}
impl std::fmt::Debug for ApprovalDetail {
    /// Leaves out the file content, so no log or error text can carry it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApprovalDetail")
            .field("tool", &self.tool)
            .field("path", &self.path)
            .field("before_bytes", &self.before.as_ref().map(String::len))
            .field("after_bytes", &self.after.len())
            .finish_non_exhaustive()
    }
}
impl ApprovalDetail {
    fn is_valid(&self) -> bool {
        let place = self.place.as_ref();
        let around = place.and_then(|place| place.around.as_ref());
        let around = around.map_or(0, |text| text.above.len() + text.below.len());
        let content = self.before.as_ref().map_or(0, String::len) + self.after.len() + around;
        content <= APPROVAL_DETAIL_LIMIT
            && place.is_none_or(|place| place.line > 0 && place.matches > 0)
            && !self.tool.is_empty()
            && self.tool.chars().count() <= TOOL_NAME_LIMIT
            && !self.path.is_empty()
            && self.path.chars().count() <= TOOL_TARGET_LIMIT
            && self.risks.len() <= 10
            && chrono::DateTime::parse_from_rfc3339(&self.expires_at).is_ok()
    }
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
    /// The disclosure that consent must have accepted to count, if the provider has one.
    pub fn required_disclosure(self) -> Option<i64> {
        match self {
            Self::Simulation => None,
            Self::Claude => Some(CLAUDE_DISCLOSURE_VERSION),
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
    /// Separates the proposed change from the event, which is stored without it.
    pub fn take_detail(&mut self) -> Option<ApprovalDetail> {
        match &mut self.payload {
            SessionEventPayload::ApprovalAsked { approval } => approval.detail.take(),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<(), SessionError> {
        // The change has its own limit, because it is stored apart from the event.
        let mut stored = self.clone();
        if stored
            .take_detail()
            .is_some_and(|detail| !detail.is_valid())
        {
            return Err(SessionError::InvalidInput);
        }
        let size = serde_json::to_vec(&stored)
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
            SessionEventPayload::RequestRefused { reason } => filled(reason, ERROR_TEXT_LIMIT),
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(SessionError::InvalidInput)
        }
    }
}
/// See [`SessionRepository::active_sessions`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ActiveSessions {
    pub sessions: Vec<CodingSession>,
    /// How many stored sessions cannot be read, so that nobody knows whether they are active.
    /// One that does not say whose it is counts as Claude's.
    pub unreadable: usize,
}

#[async_trait]
pub trait SessionRepository: Send + Sync {
    async fn grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
    ) -> Result<Option<SessionGrant>, SessionError>;
    /// Replaces a provider's consent. Returns `None` if the disclosure is not the one that counts.
    async fn set_grant(
        &self,
        p: Uuid,
        provider: SessionProviderKind,
        enabled: bool,
        root: String,
        disclosure_version: i64,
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
    /// The commands of a provider that still have to be reconciled. Leaves out those of sessions
    /// that cannot be read, which [`Self::active_sessions`] counts.
    async fn pending_operations(
        &self,
        provider: SessionProviderKind,
    ) -> Result<Vec<SessionOperation>, SessionError>;
    /// The unsettled sessions of a provider, in one project or in all of them.
    async fn active_sessions(
        &self,
        provider: SessionProviderKind,
        p: Option<Uuid>,
    ) -> Result<ActiveSessions, SessionError>;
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
    /// What the history of the session says about the answer to a request, if it was answered
    /// or withdrawn.
    async fn reply_outcome(
        &self,
        s: Uuid,
        approval: Uuid,
    ) -> Result<Option<ReplyOutcome>, SessionError>;
    /// Deletes a settled session and everything stored about it.
    async fn delete_session(&self, p: Uuid, s: Uuid) -> Result<(), SessionError>;
    /// Deletes Claude sessions that are settled and whose last event is older than `before`
    /// (RFC 3339), in every project. Returns how many.
    async fn delete_expired_claude_sessions(&self, before: String) -> Result<u64, SessionError>;
}
#[async_trait]
pub trait SessionProvider: Send + Sync {
    fn kind(&self) -> SessionProviderKind;
    /// How long a start or resume may take. Every other call is limited to
    /// [`PROVIDER_TIMEOUT`]. After this, what the provider did is unknown, so a provider that
    /// can say that nothing was launched must do so earlier.
    fn launch_timeout(&self) -> std::time::Duration {
        crate::PROVIDER_TIMEOUT
    }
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
/// Lets services of different providers have the same type.
#[async_trait]
impl SessionProvider for Box<dyn SessionProvider> {
    fn kind(&self) -> SessionProviderKind {
        (**self).kind()
    }
    fn launch_timeout(&self) -> std::time::Duration {
        (**self).launch_timeout()
    }
    async fn dispatch(
        &self,
        o: SessionOperation,
        s: CodingSession,
    ) -> Result<Vec<ProviderEvent>, SessionError> {
        (**self).dispatch(o, s).await
    }
    async fn inspect(
        &self,
        o: SessionOperation,
        s: CodingSession,
    ) -> Result<ProviderTruth, SessionError> {
        (**self).inspect(o, s).await
    }
    async fn inspect_session(&self, s: CodingSession) -> Result<ProviderTruth, SessionError> {
        (**self).inspect_session(s).await
    }
    fn permissions_durable(&self) -> bool {
        (**self).permissions_durable()
    }
}
