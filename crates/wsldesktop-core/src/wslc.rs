use crate::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{WslcEnvironment, WslcResource, WslcSession, WslcSnapshot},
    resource_lock::WslcResourceKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub mod run;

pub fn format_inspect(records: &[Map<String, Value>]) -> DomainResult<String> {
    serde_json::to_string_pretty(records).map_err(|_| invalid_json())
}

pub mod activity;
pub mod credentials;
pub mod resources;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageTransfer {
    Pull(String),
    Push(String),
    Load(std::path::PathBuf),
    Save {
        images: Vec<String>,
        destination: std::path::PathBuf,
    },
}

pub trait TransferProgressSink: Send + Sync {
    fn progress(&self, progress: crate::task::TaskProgress) -> DomainResult<()>;
    fn diagnostic(&self, _: crate::diagnostic::DiagnosticContext) -> DomainResult<()> {
        Ok(())
    }
}
pub mod progress;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WslcStreamRequest {
    Events,
    Logs { container: String, tail: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WslcStreamMessage {
    Event(WslcEvent),
    Line {
        stream: crate::ports::CommandStream,
        text: String,
    },
    Finished {
        result: DomainResult<()>,
        failure: Option<WslcFailure>,
    },
}

pub trait WslcStreamSink: Send + Sync {
    fn publish(
        &self,
        message: WslcStreamMessage,
        cancellation: &crate::ports::CancellationToken,
    ) -> DomainResult<()>;
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VersionResponse {
    client: ClientVersion,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ClientVersion {
    version: String,
}

pub fn parse_version(bytes: &[u8]) -> DomainResult<String> {
    let response: VersionResponse = serde_json::from_slice(bytes).map_err(|_| invalid_json())?;
    version_numbers(&response.client.version)?;
    Ok(response.client.version)
}

pub fn is_supported_version(version: &str) -> bool {
    version_numbers(version).is_ok_and(|version| version >= [3, 0, 1, 0])
}

fn version_numbers(version: &str) -> DomainResult<[u32; 4]> {
    let mut numbers = [0; 4];
    let segments: Vec<_> = version.split('.').collect();
    if !(3..=4).contains(&segments.len()) {
        return Err(invalid_json());
    }
    for (ix, segment) in segments.into_iter().enumerate() {
        if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid_json());
        }
        numbers[ix] = segment.parse().map_err(|_| invalid_json())?;
    }
    Ok(numbers)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InfoResponse {
    client: InfoClient,
    server: InfoServer,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InfoClient {
    version: String,
    settings_file: std::path::PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InfoServer {
    sessions: Vec<SessionRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SessionRecord {
    name: String,
    creator_pid: u32,
    #[serde(rename = "ID")]
    runtime_id: u64,
}

pub fn parse_info(
    bytes: &[u8],
    current_user: &str,
    is_accessible_creator: impl Fn(u32) -> bool,
) -> DomainResult<WslcSnapshot> {
    let response: InfoResponse = serde_json::from_slice(bytes).map_err(|_| invalid_json())?;
    version_numbers(&response.client.version)?;
    if response.client.settings_file.as_os_str().is_empty() {
        return Err(invalid_json());
    }
    let mut sessions = Vec::with_capacity(response.server.sessions.len());
    for record in response.server.sessions {
        if record.name.is_empty()
            || sessions
                .iter()
                .any(|session: &WslcSession| session.id.eq_ignore_ascii_case(&record.name))
        {
            return Err(invalid_json());
        }
        let mut session = WslcSession::new(&record.name);
        session.is_active = true;
        session.creator_pid = Some(record.creator_pid);
        session.runtime_id = Some(record.runtime_id);
        session.is_accessible = if record.name.to_ascii_lowercase().starts_with("wslc-cli-") {
            record
                .name
                .eq_ignore_ascii_case(&format!("wslc-cli-{current_user}"))
                && !record
                    .name
                    .to_ascii_lowercase()
                    .starts_with("wslc-cli-admin-")
        } else {
            is_accessible_creator(record.creator_pid)
        };
        sessions.push(session);
    }
    let environment = if sessions.is_empty() {
        WslcEnvironment::Standby
    } else {
        WslcEnvironment::Ready
    };
    let mut snapshot = WslcSnapshot::new(environment);
    snapshot.version = Some(response.client.version);
    snapshot.settings_file = Some(response.client.settings_file);
    snapshot.sessions = sessions;
    Ok(snapshot)
}

fn invalid_json() -> DomainError {
    DomainError::new(ErrorKind::SerializationFailed)
}

pub fn parse_resources(
    session: &str,
    kind: WslcResourceKind,
    bytes: &[u8],
) -> DomainResult<Vec<WslcResource>> {
    parse_ndjson(bytes)?
        .into_iter()
        .map(|properties| {
            let (id, name) = match kind {
                WslcResourceKind::Container => (
                    string_field(&properties, "ID")?.to_owned(),
                    string_field(&properties, "Names")?.to_owned(),
                ),
                WslcResourceKind::Image => {
                    let id = string_field(&properties, "ID")?.to_owned();
                    let repository = string_field(&properties, "Repository")?;
                    let tag = string_field(&properties, "Tag")?;
                    let name = if repository == "<none>" {
                        id.clone()
                    } else if tag == "<none>" {
                        repository.to_owned()
                    } else {
                        format!("{repository}:{tag}")
                    };
                    (id, name)
                }
                WslcResourceKind::Volume => {
                    let name = string_field(&properties, "Name")?.to_owned();
                    (name.clone(), name)
                }
                WslcResourceKind::Network => (
                    string_field(&properties, "ID")?.to_owned(),
                    string_field(&properties, "Name")?.to_owned(),
                ),
                WslcResourceKind::Registry => {
                    return Err(DomainError::new(ErrorKind::UnsupportedCapability));
                }
            };
            Ok(WslcResource::new(session, kind, id, name).with_properties(properties))
        })
        .collect()
}

pub fn parse_ndjson(bytes: &[u8]) -> DomainResult<Vec<Map<String, Value>>> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid_json())?;
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).map_err(|_| invalid_json()))
        .collect()
}

pub fn parse_inspect(bytes: &[u8]) -> DomainResult<Vec<Map<String, Value>>> {
    serde_json::from_slice(bytes).map_err(|_| invalid_json())
}

fn string_field<'a>(properties: &'a Map<String, Value>, key: &str) -> DomainResult<&'a str> {
    properties
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(invalid_json)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WslcFailure {
    DisabledByPolicy,
    RuntimeUpdateNeeded,
    SdkUpdateNeeded,
    ServiceUnavailable,
    SessionNotFound,
    ElevationRequired,
    AccessDenied,
    RegistryBlockedByPolicy,
    EventsLost,
}

impl WslcFailure {
    pub fn error_kind(self) -> ErrorKind {
        match self {
            Self::DisabledByPolicy => ErrorKind::WslcDisabledByPolicy,
            Self::RuntimeUpdateNeeded | Self::SdkUpdateNeeded => ErrorKind::UnsupportedCapability,
            Self::ServiceUnavailable => ErrorKind::WslServiceUnavailable,
            Self::ElevationRequired | Self::AccessDenied => ErrorKind::PermissionDenied,
            Self::SessionNotFound | Self::RegistryBlockedByPolicy | Self::EventsLost => {
                ErrorKind::CommandFailed
            }
        }
    }
}

pub fn classify_failure(stderr: &str) -> Option<WslcFailure> {
    stderr
        .split(|character: char| {
            !(character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_')
        })
        .find_map(|symbol| match symbol {
            "WSLC_E_CONTAINER_DISABLED" => Some(WslcFailure::DisabledByPolicy),
            "WSLC_E_RUNTIME_UPDATE_NEEDED" => Some(WslcFailure::RuntimeUpdateNeeded),
            "WSLC_E_SDK_UPDATE_NEEDED" => Some(WslcFailure::SdkUpdateNeeded),
            "RPC_S_SERVER_UNAVAILABLE" | "REGDB_E_CLASSNOTREG" | "CO_E_SERVER_EXEC_FAILURE" => {
                Some(WslcFailure::ServiceUnavailable)
            }
            "WSLC_E_SESSION_NOT_FOUND" => Some(WslcFailure::SessionNotFound),
            "ERROR_ELEVATION_REQUIRED" => Some(WslcFailure::ElevationRequired),
            "E_ACCESSDENIED" => Some(WslcFailure::AccessDenied),
            "WSLC_E_REGISTRY_BLOCKED_BY_POLICY" => Some(WslcFailure::RegistryBlockedByPolicy),
            "WSLC_E_EVENTS_LOST" => Some(WslcFailure::EventsLost),
            _ => None,
        })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct WslcStats {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "PIDs")]
    pub pids: u64,
    #[serde(rename = "CPUPerc")]
    pub cpu_percent: String,
    #[serde(rename = "MemPerc")]
    pub memory_percent: String,
    #[serde(rename = "MemUsage")]
    pub memory_usage: String,
    #[serde(rename = "NetIO")]
    pub network_io: String,
    #[serde(rename = "BlockIO")]
    pub block_io: String,
}

pub fn parse_stats(bytes: &[u8]) -> DomainResult<Vec<WslcStats>> {
    parse_ndjson(bytes)?
        .into_iter()
        .map(|value| {
            let stats: WslcStats =
                serde_json::from_value(Value::Object(value)).map_err(|_| invalid_json())?;
            if stats.id.is_empty() || stats.name.is_empty() {
                return Err(invalid_json());
            }
            Ok(stats)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslcEvent {
    kind: WslcResourceKind,
    action: String,
    id: String,
    attributes: std::collections::BTreeMap<String, String>,
    time_nano: u64,
}

impl WslcEvent {
    pub fn kind(&self) -> WslcResourceKind {
        self.kind
    }
    pub fn action(&self) -> &str {
        &self.action
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn attributes(&self) -> &std::collections::BTreeMap<String, String> {
        &self.attributes
    }
    pub fn time_nano(&self) -> u64 {
        self.time_nano
    }
}

#[derive(Deserialize)]
struct EventRecord {
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "Action")]
    action: String,
    #[serde(rename = "Actor")]
    actor: EventActor,
    #[serde(rename = "timeNano")]
    time_nano: u64,
}

#[derive(Deserialize)]
struct EventActor {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Attributes")]
    attributes: std::collections::BTreeMap<String, String>,
}

pub fn parse_events(bytes: &[u8]) -> DomainResult<Vec<WslcEvent>> {
    parse_ndjson(bytes)?
        .into_iter()
        .map(|value| {
            let record: EventRecord =
                serde_json::from_value(Value::Object(value)).map_err(|_| invalid_json())?;
            let kind = match record.kind.as_str() {
                "container" => WslcResourceKind::Container,
                "volume" => WslcResourceKind::Volume,
                "network" => WslcResourceKind::Network,
                "image" => WslcResourceKind::Image,
                _ => return Err(DomainError::new(ErrorKind::UnsupportedCapability)),
            };
            if record.actor.id.is_empty() || record.action.is_empty() {
                return Err(invalid_json());
            }
            Ok(WslcEvent {
                kind,
                action: record.action,
                id: record.actor.id,
                attributes: record.actor.attributes,
                time_nano: record.time_nano,
            })
        })
        .collect()
}
