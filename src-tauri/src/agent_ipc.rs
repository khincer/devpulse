use std::{
    future::Future,
    io::{self, Write},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer},
    task::JoinHandle,
    time::{sleep, timeout},
};
use uuid::Uuid;
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

mod windows;
pub(crate) use windows::UserSid;

const PROTOCOL_VERSION: u8 = 1;
const MAX_REQUEST: usize = 16 * 1024;
const MAX_REPLY: usize = 64 * 1024;
const ROUND_TRIP: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRequest {
    ListProjects {
        limit: Option<u32>,
        cursor: Option<String>,
    },
    GetProjectStatus {
        project_id: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "result",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AgentReply {
    ListProjects(AgentProjectPage),
    GetProjectStatus(AgentProjectStatus),
    Unavailable,
    ProjectUnavailable,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProjectPage {
    pub projects: Vec<AgentProject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProject {
    pub project_id: String,
    pub display_name: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProjectStatus {
    pub git: AgentSignal<AgentGitSummary>,
    pub monitors: AgentSignal<AgentMonitorSummary>,
    pub terraform: AgentSignal<AgentTerraformSummary>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSignal<T> {
    pub availability: AgentAvailability,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<T>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAvailability {
    Current,
    Stale,
    NotChecked,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentGitSummary {
    pub dirty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentMonitorSummary {
    pub healthy: u32,
    pub unhealthy: u32,
    pub unavailable: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTerraformSummary {
    ConfigurationRead,
    Warnings,
    NoRootConfiguration,
}

#[derive(Clone)]
pub struct AgentEndpoint {
    name: String,
    user: windows::UserSid,
}

impl AgentEndpoint {
    pub fn configured() -> io::Result<Self> {
        const INSTANCE: &str = "DEVPULSE_AGENT_INSTANCE";
        match std::env::var(INSTANCE) {
            Ok(value) => Uuid::parse_str(&value)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid agent instance"))
                .and_then(Self::for_instance),
            Err(std::env::VarError::NotPresent)
                if std::env::var_os("DEVPULSE_DATA_DIR").is_none() =>
            {
                Self::new(None)
            }
            Err(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "An isolated data directory requires an agent instance",
            )),
        }
    }

    /// Use a distinct namespace for an isolated app instance.
    pub fn for_instance(instance: Uuid) -> io::Result<Self> {
        Self::new(Some(instance))
    }

    fn new(instance: Option<Uuid>) -> io::Result<Self> {
        let user = windows::UserSid::current()?;
        let mut name = format!(r"\\.\pipe\devpulse-agent-{}", user.as_str());
        if let Some(instance) = instance {
            name.push('-');
            name.push_str(&instance.to_string());
        }
        Ok(Self { name, user })
    }

    pub fn pipe_name(&self) -> &str {
        &self.name
    }

    pub async fn request(&self, request: AgentRequest) -> AgentReply {
        let result = timeout(ROUND_TRIP, async {
            let mut pipe = self.connect().await?;
            write_frame(
                &mut pipe,
                &RequestFrame {
                    version: PROTOCOL_VERSION,
                    request,
                },
                MAX_REQUEST,
            )
            .await?;
            let reply: ReplyFrame = read_frame(&mut pipe, MAX_REPLY).await?;
            if reply.version != PROTOCOL_VERSION {
                return Err(invalid_frame());
            }
            Ok(reply.reply)
        })
        .await;
        match result {
            Ok(Ok(reply)) => reply,
            _ => AgentReply::Unavailable,
        }
    }

    async fn connect(&self) -> io::Result<NamedPipeClient> {
        loop {
            match self.user.open_client(&self.name) {
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    sleep(Duration::from_millis(20)).await;
                }
                result => return result,
            }
        }
    }
}

pub struct AgentPipeServer {
    task: Option<JoinHandle<()>>,
}

impl AgentPipeServer {
    pub fn start<F, R>(endpoint: &AgentEndpoint, dispatch: F) -> io::Result<Self>
    where
        F: Fn(AgentRequest) -> R + Send + Sync + 'static,
        R: Future<Output = AgentReply> + Send + 'static,
    {
        let pipe = endpoint.user.create_server(&endpoint.name)?;
        let task = tokio::spawn(serve(pipe, dispatch));
        Ok(Self { task: Some(task) })
    }

    pub async fn shutdown(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for AgentPipeServer {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

async fn serve<F, R>(mut pipe: NamedPipeServer, dispatch: F)
where
    F: Fn(AgentRequest) -> R,
    R: Future<Output = AgentReply>,
{
    loop {
        if pipe.connect().await.is_err() {
            return;
        }
        let _ = timeout(ROUND_TRIP, exchange(&mut pipe, &dispatch)).await;
        if pipe.disconnect().is_err() {
            return;
        }
    }
}

async fn exchange<F, R>(pipe: &mut NamedPipeServer, dispatch: &F) -> io::Result<()>
where
    F: Fn(AgentRequest) -> R,
    R: Future<Output = AgentReply>,
{
    let frame: RequestFrame = read_frame(pipe, MAX_REQUEST).await?;
    if frame.version != PROTOCOL_VERSION {
        return Err(invalid_frame());
    }
    write_frame(
        pipe,
        &ReplyFrame {
            version: PROTOCOL_VERSION,
            reply: dispatch(frame.request).await,
        },
        MAX_REPLY,
    )
    .await?;
    // DisconnectNamedPipe discards unread reply bytes. Let the client close after
    // reading them, without using an unbounded, blocking FlushFileBuffers call.
    let _ = pipe.read_u8().await;
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestFrame {
    version: u8,
    request: AgentRequest,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyFrame {
    version: u8,
    reply: AgentReply,
}

pub(crate) async fn read_frame<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> io::Result<T> {
    let size = stream.read_u32().await? as usize;
    if size == 0 || size > max {
        return Err(invalid_frame());
    }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|_| invalid_frame())
}

pub(crate) async fn write_frame<T: Serialize>(
    stream: &mut (impl AsyncWrite + Unpin),
    message: &T,
    max: usize,
) -> io::Result<()> {
    let mut frame = BoundedFrame {
        bytes: Vec::new(),
        max,
    };
    serde_json::to_writer(&mut frame, message).map_err(|_| invalid_frame())?;
    stream.write_u32(frame.bytes.len() as u32).await?;
    stream.write_all(&frame.bytes).await
}

struct BoundedFrame {
    bytes: Vec<u8>,
    max: usize,
}

impl Write for BoundedFrame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.max - self.bytes.len() {
            return Err(invalid_frame());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn invalid_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid agent IPC frame")
}
