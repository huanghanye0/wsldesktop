use crate::error::{DomainError, DomainResult, ErrorKind, ValidationCode};
use std::{collections::BTreeMap, net::IpAddr, path::PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RestartPolicy {
    #[default]
    No,
    Always,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunMode {
    #[default]
    Detached,
    Interactive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortProtocol {
    #[default]
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PortMapping {
    pub host_ip: Option<IpAddr>,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: PortProtocol,
}

impl PortMapping {
    pub fn new(host_port: u16, container_port: u16) -> Self {
        Self {
            host_ip: None,
            host_port,
            container_port,
            protocol: PortProtocol::Tcp,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MountSource {
    HostDirectory(PathBuf),
    NamedVolume(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContainerMount {
    pub source: MountSource,
    pub target: String,
    pub readonly: bool,
}

impl ContainerMount {
    pub fn new(source: MountSource, target: impl Into<String>) -> Self {
        Self {
            source,
            target: target.into(),
            readonly: false,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunContainerOptions {
    pub image: String,
    pub name: String,
    pub ports: Vec<PortMapping>,
    pub mounts: Vec<ContainerMount>,
    pub environment: BTreeMap<String, String>,
    pub restart: RestartPolicy,
    pub command: Vec<String>,
    pub entrypoint: String,
    pub working_directory: String,
    pub user: String,
    pub network: String,
    pub cpu_millis: Option<u32>,
    pub memory_bytes: Option<u64>,
    pub remove_after_exit: bool,
    pub labels: BTreeMap<String, String>,
    pub mode: RunMode,
}

impl RunContainerOptions {
    pub fn new(image: impl Into<String>) -> Self {
        Self {
            image: image.into(),
            ..Self::default()
        }
    }

    pub fn validate(&self) -> DomainResult<()> {
        if self.image.is_empty() {
            return Err(invalid("image", ValidationCode::Required));
        }
        if self.image.starts_with('-') || self.image.chars().any(|c| c.is_whitespace() || c == '\0')
        {
            return Err(invalid("image", ValidationCode::InvalidValue));
        }
        if !self.name.is_empty() && !is_name(&self.name) {
            return Err(invalid("name", ValidationCode::InvalidValue));
        }
        if self.remove_after_exit && self.restart == RestartPolicy::Always {
            return Err(invalid("restart", ValidationCode::IncompatibleOptions));
        }
        if self.cpu_millis == Some(0) || self.memory_bytes == Some(0) {
            return Err(invalid("limits", ValidationCode::OutOfRange));
        }
        for port in &self.ports {
            if port.host_port == 0 || port.container_port == 0 {
                return Err(invalid("ports", ValidationCode::OutOfRange));
            }
        }
        for mount in &self.mounts {
            let source = match &mount.source {
                MountSource::HostDirectory(path) => path
                    .to_str()
                    .ok_or_else(|| invalid("mounts", ValidationCode::InvalidValue))?,
                MountSource::NamedVolume(name) if is_name(name) => name,
                MountSource::NamedVolume(_) => {
                    return Err(invalid("mounts", ValidationCode::InvalidValue));
                }
            };
            if source.is_empty()
                || source.contains([',', '\0'])
                || !mount.target.starts_with('/')
                || mount.target.contains([',', '\0'])
            {
                return Err(invalid("mounts", ValidationCode::InvalidValue));
            }
        }
        for (key, value) in &self.environment {
            if !is_environment_key(key) || value.contains('\0') {
                return Err(invalid("environment", ValidationCode::InvalidValue));
            }
        }
        for (key, value) in &self.labels {
            if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                return Err(invalid("labels", ValidationCode::InvalidValue));
            }
        }
        for value in [
            &self.entrypoint,
            &self.working_directory,
            &self.user,
            &self.network,
        ]
        .into_iter()
        .chain(&self.command)
        {
            if value.contains('\0') {
                return Err(invalid("command", ValidationCode::InvalidValue));
            }
        }
        if !self.working_directory.is_empty() && !self.working_directory.starts_with('/') {
            return Err(invalid("working_directory", ValidationCode::InvalidValue));
        }
        Ok(())
    }

    pub fn import_environment(&mut self, text: &str) -> DomainResult<()> {
        let mut environment = self.environment.clone();
        for line in text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| invalid("environment", ValidationCode::InvalidValue))?;
            let key = key.trim();
            if !is_environment_key(key) || value.contains('\0') {
                return Err(invalid("environment", ValidationCode::InvalidValue));
            }
            let value = value.trim();
            let value = value
                .strip_prefix('\'')
                .and_then(|value| value.strip_suffix('\''))
                .or_else(|| {
                    value
                        .strip_prefix('"')
                        .and_then(|value| value.strip_suffix('"'))
                })
                .unwrap_or(value);
            environment.insert(key.to_owned(), value.to_owned());
        }
        self.environment = environment;
        Ok(())
    }

    pub fn arguments(&self) -> DomainResult<Vec<String>> {
        self.validate()?;
        let mut args = vec!["run".to_owned()];
        match self.mode {
            RunMode::Detached => args.push("-d".into()),
            RunMode::Interactive => args.extend(["-i".into(), "-t".into()]),
        }
        if !self.name.is_empty() {
            args.push(format!("--name={}", self.name));
        }
        for port in &self.ports {
            let protocol = match port.protocol {
                PortProtocol::Tcp => "tcp",
                PortProtocol::Udp => "udp",
            };
            let ip = match port.host_ip {
                Some(IpAddr::V4(ip)) => format!("{ip}:"),
                Some(IpAddr::V6(ip)) => format!("[{ip}]:"),
                None => String::new(),
            };
            args.push(format!(
                "--publish={ip}{}:{}/{protocol}",
                port.host_port, port.container_port
            ));
        }
        for mount in &self.mounts {
            let (kind, source) = match &mount.source {
                MountSource::HostDirectory(path) => ("bind", path.to_string_lossy().into_owned()),
                MountSource::NamedVolume(name) => ("volume", name.clone()),
            };
            args.push(format!(
                "--mount=type={kind},source={source},target={}{}",
                mount.target,
                if mount.readonly { ",readonly" } else { "" }
            ));
        }
        for (key, value) in &self.environment {
            args.push(format!("--env={key}={value}"));
        }
        args.push(format!(
            "--restart={}",
            match self.restart {
                RestartPolicy::No => "no",
                RestartPolicy::Always => "always",
            }
        ));
        for (flag, value) in [
            ("entrypoint", &self.entrypoint),
            ("workdir", &self.working_directory),
            ("user", &self.user),
            ("network", &self.network),
        ] {
            if !value.is_empty() {
                args.push(format!("--{flag}={value}"));
            }
        }
        if let Some(millis) = self.cpu_millis {
            let fraction = format!("{:03}", millis % 1000);
            let fraction = fraction.trim_end_matches('0');
            args.push(if fraction.is_empty() {
                format!("--cpus={}", millis / 1000)
            } else {
                format!("--cpus={}.{fraction}", millis / 1000)
            });
        }
        if let Some(bytes) = self.memory_bytes {
            args.push(format!("--memory={bytes}"));
        }
        if self.remove_after_exit {
            args.push("--rm".into());
        }
        for (key, value) in &self.labels {
            args.push(format!("--label={key}={value}"));
        }
        args.push(self.image.clone());
        args.extend(self.command.clone());
        Ok(args)
    }
}

impl std::fmt::Debug for RunContainerOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RunContainerOptions")
            .field("image", &crate::diagnostic::redact_text(&self.image))
            .field("name", &self.name)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

fn is_name(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn is_environment_key(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn invalid(field: &str, code: ValidationCode) -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: field.into(),
        code,
    })
}

pub fn parse_command(text: &str) -> DomainResult<Vec<String>> {
    let mut args = Vec::new();
    let mut arg = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\0' {
            return Err(invalid("command", ValidationCode::InvalidValue));
        }
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    arg.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\'
                    && chars
                        .peek()
                        .is_some_and(|ch| ['"', '$', '\\', '\n'].contains(ch))
                {
                    let escaped = chars.next().unwrap();
                    if escaped != '\n' {
                        arg.push(escaped);
                    }
                } else {
                    arg.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None if matches!(ch, '\'' | '"') => {
                quote = Some(ch);
                started = true;
            }
            None if ch == '\\' => {
                let escaped = chars
                    .next()
                    .ok_or_else(|| invalid("command", ValidationCode::InvalidValue))?;
                if escaped == '\0' {
                    return Err(invalid("command", ValidationCode::InvalidValue));
                }
                if escaped != '\n' {
                    arg.push(escaped);
                    started = true;
                }
            }
            None if ch.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut arg));
                    started = false;
                }
            }
            None => {
                arg.push(ch);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(invalid("command", ValidationCode::InvalidValue));
    }
    if started {
        args.push(arg);
    }
    Ok(args)
}
