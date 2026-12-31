//! The private pipe between one run's approval helper and Devpulse. It shares its access
//! rules and framing with the agent bridge, but not its messages: nothing here is a public
//! agent tool.
use std::{io, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::NamedPipeServer,
    time::{sleep, timeout},
};
use uuid::Uuid;
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

use crate::agent_ipc::{UserSid, invalid_frame, read_frame, write_frame};

const PROTOCOL_VERSION: u8 = 1;
/// Far more than can be shown, so that a large request is denied with a reason.
const MAX_REQUEST: usize = 1024 * 1024;
const MAX_ANSWER: usize = 4 * 1024;
const EXCHANGE: Duration = Duration::from_secs(3);
const READ: u8 = 1;
const PIPE_PREFIX: &str = r"\\.\pipe\devpulse-approval-";

/// The arguments of the permission tool. The documentation read for this version does not
/// specify them, so this shape is unproven for a real Claude process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequest {
    pub tool_name: String,
    pub input: Value,
    pub tool_use_id: String,
}

impl ApprovalRequest {
    /// Stands for a request that the helper could not read. Devpulse always denies it.
    pub fn unreadable() -> Self {
        Self {
            tool_name: String::new(),
            input: Value::Null,
            tool_use_id: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Allow,
    Deny(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestFrame {
    version: u8,
    run_id: Uuid,
    request: ApprovalRequest,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerFrame {
    version: u8,
    run_id: Uuid,
    answer: Answer,
}

pub struct ApprovalEndpoint {
    name: String,
    user: UserSid,
}

impl ApprovalEndpoint {
    pub fn random() -> io::Result<Self> {
        Self::named(&format!("{PIPE_PREFIX}{}", Uuid::new_v4()))
    }

    pub fn named(name: &str) -> io::Result<Self> {
        name.strip_prefix(PIPE_PREFIX)
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(Self {
            name: name.into(),
            user: UserSid::current()?,
        })
    }

    pub fn pipe_name(&self) -> &str {
        &self.name
    }

    /// Fails if anything already listens on this name. Only one client connects at a time.
    pub fn listen(&self) -> io::Result<NamedPipeServer> {
        self.user.create_server(&self.name)
    }

    /// Waits as long as Devpulse takes to answer. An answer that could not be confirmed as
    /// read is an error, so Devpulse and the caller never disagree about an approval.
    pub async fn ask(&self, run_id: Uuid, request: ApprovalRequest) -> io::Result<Answer> {
        let mut pipe = loop {
            match self.user.open_client(&self.name) {
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    sleep(Duration::from_millis(20)).await;
                }
                result => break result?,
            }
        };
        let frame = RequestFrame {
            version: PROTOCOL_VERSION,
            run_id,
            request,
        };
        timeout(EXCHANGE, write_frame(&mut pipe, &frame, MAX_REQUEST)).await??;
        let reply: AnswerFrame = read_frame(&mut pipe, MAX_ANSWER).await?;
        if reply.version != PROTOCOL_VERSION || reply.run_id != run_id {
            return Err(invalid_frame());
        }
        timeout(EXCHANGE, pipe.write_u8(READ)).await??;
        Ok(reply.answer)
    }
}

pub async fn receive(pipe: &mut NamedPipeServer, run_id: Uuid) -> io::Result<ApprovalRequest> {
    let frame: RequestFrame = timeout(EXCHANGE, read_frame(pipe, MAX_REQUEST)).await??;
    if frame.version != PROTOCOL_VERSION || frame.run_id != run_id {
        return Err(invalid_frame());
    }
    Ok(frame.request)
}

/// Returns whether the helper confirmed that it read the answer.
pub async fn answer(pipe: &mut NamedPipeServer, run_id: Uuid, answer: Answer) -> bool {
    let frame = AnswerFrame {
        version: PROTOCOL_VERSION,
        run_id,
        answer,
    };
    let exchange = async {
        write_frame(pipe, &frame, MAX_ANSWER).await?;
        pipe.read_u8().await
    };
    matches!(timeout(EXCHANGE, exchange).await, Ok(Ok(READ)))
}
