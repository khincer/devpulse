use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use devpulse_core::{DeployProvider, DeploymentRecord, Project, ProviderError};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{fs, io::AsyncReadExt};
use zeroize::Zeroizing;

use crate::deployment_cli::{neutral_cwd, resolve_tool, run};

const PAGE: usize = 50;
const PROJECT_CONFIG_LIMIT: u64 = 64 * 1024;
const RAILWAY_CONFIG_LIMIT: u64 = 2 * 1024 * 1024;
const MAX_AWS_TARGETS: usize = 4;

type CloudResult<T> = Result<T, ProviderError>;

pub(crate) async fn fetch(
    project: &Project,
    provider: DeployProvider,
) -> CloudResult<Vec<DeploymentRecord>> {
    let root = &project.root_path;
    if !root.is_absolute() || fs::canonicalize(root).await.ok().as_ref() != Some(root) {
        return Err(ProviderError::NotConfigured);
    }
    match provider {
        DeployProvider::Vercel => fetch_vercel(root).await,
        DeployProvider::Railway => fetch_railway(root).await,
        DeployProvider::Aws => fetch_aws(root).await,
        _ => Err(ProviderError::NotConfigured),
    }
}

async fn read_project_config(root: &Path, relative: &str) -> CloudResult<Zeroizing<Vec<u8>>> {
    let path = root.join(relative);
    let resolved = fs::canonicalize(&path).await.map_err(config_error)?;
    let relative_resolved = resolved
        .strip_prefix(root)
        .map_err(|_| ProviderError::InvalidResponse)?;
    if relative_resolved
        .components()
        .ne(Path::new(relative).components())
    {
        return Err(ProviderError::InvalidResponse);
    }
    read_bounded(&resolved, PROJECT_CONFIG_LIMIT).await
}

async fn read_bounded(path: &Path, limit: u64) -> CloudResult<Zeroizing<Vec<u8>>> {
    let metadata = fs::metadata(path).await.map_err(config_error)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(ProviderError::InvalidResponse);
    }
    let file = fs::File::open(path).await.map_err(config_error)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ProviderError::RequestFailed)?;
    if bytes.len() as u64 > limit {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(bytes)
}

fn config_error(error: std::io::Error) -> ProviderError {
    if error.kind() == ErrorKind::NotFound {
        ProviderError::NotConfigured
    } else {
        ProviderError::RequestFailed
    }
}

fn json<T: DeserializeOwned>(data: &[u8]) -> CloudResult<T> {
    serde_json::from_slice(data).map_err(|_| ProviderError::InvalidResponse)
}

fn atom(value: &str, extra: &[u8], max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
}

fn state(value: &str) -> String {
    if atom(value, b"_-", 48) {
        value.to_ascii_lowercase()
    } else {
        "unknown".into()
    }
}

fn revision(value: Option<String>) -> Option<String> {
    value.filter(|value| {
        (6..=64).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VercelLink {
    project_id: String,
    org_id: String,
}

fn vercel_endpoint(link: &VercelLink) -> CloudResult<String> {
    if !link.project_id.starts_with("prj_")
        || !atom(&link.project_id, b"_-", 128)
        || !atom(&link.org_id, b"_-", 128)
    {
        return Err(ProviderError::InvalidResponse);
    }
    let mut endpoint = format!("/v6/deployments?projectId={}&limit={PAGE}", link.project_id);
    if link.org_id.starts_with("team_") {
        endpoint.push_str("&teamId=");
        endpoint.push_str(&link.org_id);
    }
    Ok(endpoint)
}

async fn fetch_vercel(root: &Path) -> CloudResult<Vec<DeploymentRecord>> {
    let config = read_project_config(root, ".vercel/project.json").await?;
    let endpoint = vercel_endpoint(&json(&config)?)?;
    let mut command = resolve_tool("vercel")?;
    command
        .args(["api", &endpoint, "--method", "GET", "--raw"])
        .env_remove("VERCEL_API_URL")
        .env_remove("VERCEL_API_ENDPOINT");
    parse_vercel(&run(command, &neutral_cwd()?).await?)
}

#[derive(Deserialize)]
struct VercelResponse {
    deployments: Vec<VercelDeployment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VercelDeployment {
    uid: String,
    name: String,
    state: Option<String>,
    ready_state: Option<String>,
    created: Option<i64>,
    created_at: Option<i64>,
    target: Option<String>,
    url: Option<String>,
    meta: Option<VercelMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VercelMeta {
    github_commit_sha: Option<String>,
    gitlab_commit_sha: Option<String>,
    bitbucket_commit_sha: Option<String>,
}

fn parse_vercel(data: &[u8]) -> CloudResult<Vec<DeploymentRecord>> {
    let response: VercelResponse = json(data)?;
    response
        .deployments
        .into_iter()
        .take(PAGE)
        .map(|row| {
            let occurred_at = row
                .created_at
                .or(row.created)
                .and_then(DateTime::from_timestamp_millis)
                .ok_or(ProviderError::InvalidResponse)?;
            if !atom(&row.uid, b"_-", 128) {
                return Err(ProviderError::InvalidResponse);
            }
            let title = if atom(&row.name, b"_.-", 160) {
                row.name
            } else {
                "Vercel deployment".into()
            };
            Ok(DeploymentRecord {
                provider: DeployProvider::Vercel,
                external_id: row.uid,
                title,
                state: state(
                    row.ready_state
                        .as_deref()
                        .or(row.state.as_deref())
                        .unwrap_or("unknown"),
                ),
                occurred_at,
                environment: row.target.filter(|target| atom(target, b"_-", 64)),
                revision: revision(row.meta.and_then(|meta| {
                    meta.github_commit_sha
                        .or(meta.gitlab_commit_sha)
                        .or(meta.bitbucket_commit_sha)
                })),
                url: row.url.as_deref().and_then(|value| {
                    let host = value.strip_prefix("https://").unwrap_or(value);
                    (host.ends_with(".vercel.app") && atom(host, b".-", 253))
                        .then(|| format!("https://{host}"))
                }),
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct RailwayConfig {
    projects: BTreeMap<String, RailwayLink>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RailwayLink {
    project: String,
    environment: Option<String>,
    environment_name: Option<String>,
    service: Option<String>,
}

fn home_directory() -> CloudResult<PathBuf> {
    let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(home_key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(ProviderError::NotConfigured)
}

#[cfg(windows)]
fn railway_path(value: &str) -> String {
    let value = value.replace('/', "\\");
    if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
    }
    value
        .strip_prefix(r"\\?\")
        .unwrap_or(&value)
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn same_railway_path(supplied: &str, root: &Path) -> bool {
    if !Path::new(supplied).is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        root.to_str()
            .is_some_and(|root| railway_path(supplied) == railway_path(root))
    }
    #[cfg(not(windows))]
    {
        Path::new(supplied) == root
    }
}

fn railway_link(data: &[u8], root: &Path) -> CloudResult<RailwayLink> {
    let config: RailwayConfig = json(data)?;
    let mut links = config
        .projects
        .into_iter()
        .filter_map(|(path, link)| same_railway_path(&path, root).then_some(link));
    let link = links.next().ok_or(ProviderError::NotConfigured)?;
    if links.next().is_some() || !atom(&link.project, b"_-", 128) {
        return Err(ProviderError::InvalidResponse);
    }
    let (Some(environment), Some(service)) = (&link.environment, &link.service) else {
        return Err(ProviderError::NotConfigured);
    };
    if !atom(environment, b"_-", 128) || !atom(service, b"_-", 128) {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(link)
}

async fn fetch_railway(root: &Path) -> CloudResult<Vec<DeploymentRecord>> {
    let path = home_directory()?.join(".railway/config.json");
    let bytes = read_bounded(&path, RAILWAY_CONFIG_LIMIT).await?;
    let link = railway_link(&bytes, root)?;
    drop(bytes);
    let mut command = resolve_tool("railway")?;
    command
        .args(["deployment", "list", "--json"])
        .arg(format!("--limit={PAGE}"))
        .arg(format!("--project={}", link.project))
        .arg(format!(
            "--environment={}",
            link.environment.as_deref().unwrap_or_default()
        ))
        .arg(format!(
            "--service={}",
            link.service.as_deref().unwrap_or_default()
        ))
        .env_remove("RAILWAY_PROJECT_ID")
        .env_remove("RAILWAY_ENVIRONMENT_ID")
        .env_remove("RAILWAY_SERVICE_ID")
        .env_remove("RAILWAY_ENV")
        .env_remove("RAILWAY_BACKBOARD_URL");
    parse_railway(
        &run(command, &neutral_cwd()?).await?,
        link.environment_name.as_deref(),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RailwayDeployment {
    id: String,
    status: String,
    created_at: DateTime<Utc>,
    meta: Option<RailwayMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RailwayMeta {
    commit_hash: Option<String>,
}

fn parse_railway(data: &[u8], environment: Option<&str>) -> CloudResult<Vec<DeploymentRecord>> {
    let rows: Vec<RailwayDeployment> = json(data)?;
    rows.into_iter()
        .take(PAGE)
        .map(|row| {
            if !atom(&row.id, b"_-", 128) {
                return Err(ProviderError::InvalidResponse);
            }
            Ok(DeploymentRecord {
                provider: DeployProvider::Railway,
                external_id: row.id,
                title: "Railway deployment".into(),
                state: state(&row.status),
                occurred_at: row.created_at,
                environment: environment
                    .filter(|name| name.len() <= 80 && !name.chars().any(char::is_control))
                    .map(str::to_owned),
                revision: revision(row.meta.and_then(|meta| meta.commit_hash)),
                url: None,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct CloudConfig {
    aws: Option<AwsScope>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AwsScope {
    profile: Option<String>,
    region: Option<String>,
    #[serde(default)]
    cloudformation_stacks: Vec<String>,
    #[serde(default)]
    ecs_services: Vec<EcsScope>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EcsScope {
    cluster: String,
    service: String,
}

fn parse_aws_scope(data: &[u8]) -> CloudResult<AwsScope> {
    let config: CloudConfig = json(data)?;
    let scope = config.aws.ok_or(ProviderError::NotConfigured)?;
    let target_count = scope.cloudformation_stacks.len() + scope.ecs_services.len();
    if target_count == 0 {
        return Err(ProviderError::NotConfigured);
    }
    if target_count > MAX_AWS_TARGETS
        || scope
            .profile
            .as_deref()
            .is_some_and(|profile| !atom(profile, b"_-.", 128))
        || scope
            .region
            .as_deref()
            .is_some_and(|region| !atom(region, b"-", 32))
        || scope
            .cloudformation_stacks
            .iter()
            .any(|stack| !atom(stack, b"_-.:/", 256))
        || scope.ecs_services.iter().any(|target| {
            !atom(&target.cluster, b"_-.:/", 256) || !atom(&target.service, b"_-.:/", 256)
        })
    {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(scope)
}

async fn aws_call(scope: &AwsScope, arguments: Vec<OsString>) -> CloudResult<Vec<u8>> {
    let mut command = resolve_tool("aws")?;
    command
        .args(arguments)
        .args(["--output=json", "--no-cli-pager", "--no-cli-auto-prompt"])
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "true")
        .env("AWS_MAX_ATTEMPTS", "1");
    if let Some(profile) = &scope.profile {
        command.arg(format!("--profile={profile}"));
    }
    if let Some(region) = &scope.region {
        command.arg(format!("--region={region}"));
    }
    run(command, &neutral_cwd()?).await
}

async fn fetch_aws(root: &Path) -> CloudResult<Vec<DeploymentRecord>> {
    let config = read_project_config(root, ".devpulse/deployments.json").await?;
    let scope = parse_aws_scope(&config)?;
    aws_call(
        &scope,
        vec![
            "sts".into(),
            "get-caller-identity".into(),
            "--query=Account".into(),
        ],
    )
    .await?;
    let mut records = Vec::new();
    for stack in &scope.cloudformation_stacks {
        let payload = aws_call(&scope, vec![
            "cloudformation".into(),
            "describe-stack-events".into(),
            format!("--stack-name={stack}").into(),
            format!("--max-items={PAGE}").into(),
            "--query={StackEvents:StackEvents[].{StackId:StackId,EventId:EventId,StackName:StackName,LogicalResourceId:LogicalResourceId,PhysicalResourceId:PhysicalResourceId,ResourceType:ResourceType,Timestamp:Timestamp,ResourceStatus:ResourceStatus}}".into(),
        ]).await?;
        records.extend(parse_cloudformation(&payload)?);
    }
    for service in &scope.ecs_services {
        let payload = aws_call(&scope, vec![
            "ecs".into(),
            "list-service-deployments".into(),
            format!("--cluster={}", service.cluster).into(),
            format!("--service={}", service.service).into(),
            format!("--max-results={PAGE}").into(),
            "--query={serviceDeployments:serviceDeployments[].{serviceDeploymentArn:serviceDeploymentArn,serviceArn:serviceArn,createdAt:createdAt,status:status,targetServiceRevisionArn:targetServiceRevisionArn}}".into(),
        ]).await?;
        records.extend(parse_ecs(&payload)?);
    }
    Ok(records)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CloudFormationResponse {
    stack_events: Vec<StackEvent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StackEvent {
    stack_id: String,
    event_id: String,
    stack_name: String,
    logical_resource_id: String,
    physical_resource_id: Option<String>,
    resource_type: String,
    timestamp: DateTime<Utc>,
    resource_status: String,
}

fn parse_cloudformation(data: &[u8]) -> CloudResult<Vec<DeploymentRecord>> {
    let response: CloudFormationResponse = json(data)?;
    Ok(response
        .stack_events
        .into_iter()
        .filter(|event| {
            event.resource_type == "AWS::CloudFormation::Stack"
                && event.logical_resource_id == event.stack_name
                && event
                    .physical_resource_id
                    .as_deref()
                    .is_none_or(|id| id == event.stack_id)
        })
        .take(PAGE)
        .map(|event| DeploymentRecord {
            provider: DeployProvider::Aws,
            external_id: format!("cfn:{}:{}", event.stack_id, event.event_id),
            title: event.stack_name,
            state: state(&event.resource_status),
            occurred_at: event.timestamp,
            environment: Some("CloudFormation".into()),
            revision: None,
            url: None,
        })
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EcsResponse {
    service_deployments: Vec<EcsDeployment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EcsDeployment {
    service_deployment_arn: String,
    service_arn: String,
    created_at: DateTime<Utc>,
    status: String,
    target_service_revision_arn: Option<String>,
}

fn parse_ecs(data: &[u8]) -> CloudResult<Vec<DeploymentRecord>> {
    let response: EcsResponse = json(data)?;
    Ok(response
        .service_deployments
        .into_iter()
        .take(PAGE)
        .map(|row| DeploymentRecord {
            provider: DeployProvider::Aws,
            external_id: format!("ecs:{}", row.service_deployment_arn),
            title: row
                .service_arn
                .rsplit('/')
                .next()
                .unwrap_or("ECS service")
                .to_owned(),
            state: state(&row.status),
            occurred_at: row.created_at,
            environment: Some("ECS".into()),
            revision: row.target_service_revision_arn,
            url: None,
        })
        .collect())
}

#[cfg(test)]
#[path = "deployment_cloud_tests.rs"]
mod tests;
