//! What the window may know about the installed Claude Code.
use serde::Serialize;
use specta::Type;

/// The versions that `scripts/claude-conformance` and `tests/claude_conformance.rs` have passed with.
pub const VERIFIED_VERSIONS: &[&str] = &["2.1.350", "2.1.358"];

/// Never contains the email, organization, plan or path of the program.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Type)]
pub struct ClaudeReadiness {
    pub state: ReadinessState,
    /// The installed version, once a trusted program reported it.
    pub version: Option<String>,
    pub verified_version: String,
    /// The names of set variables for the network that Claude Code is not given. Never a value,
    /// which can contain a password.
    pub not_passed_on: Vec<String>,
}

impl From<ReadinessState> for ClaudeReadiness {
    /// For a state in which no version is known.
    fn from(state: ReadinessState) -> Self {
        Self {
            state,
            version: None,
            verified_version: VERIFIED_VERSIONS.join(", "),
            not_passed_on: vec![],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessState {
    GateClosed,
    NotInstalled,
    UnsupportedInstall,
    UntrustedExecutable,
    VersionNotVerified,
    NotSignedIn,
    UnsupportedSignIn,
    HelperMissing,
    /// `CLAUDE_CONFIG_DIR` names a folder that Devpulse cannot use. Ignoring it would select
    /// another sign-in than the user configured.
    UnsupportedConfigFolder,
    CheckFailed,
    Ready,
}
