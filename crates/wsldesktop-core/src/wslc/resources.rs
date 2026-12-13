use crate::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    resource_lock::WslcResourceKind,
};
use std::net::IpAddr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VolumeAllocation {
    #[default]
    Dynamic,
    Fixed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeCreateOptions {
    name: String,
    vhd: Option<(u64, VolumeAllocation)>,
}

impl VolumeCreateOptions {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            vhd: None,
        }
    }
    pub fn with_vhd(mut self, bytes: u64, allocation: VolumeAllocation) -> Self {
        self.vhd = Some((bytes, allocation));
        self
    }
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetworkCreateOptions {
    pub name: String,
    pub subnet: String,
    pub gateway: String,
    pub internal: bool,
}

impl NetworkCreateOptions {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            subnet: String::new(),
            gateway: String::new(),
            internal: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceOperation {
    CreateVolume(VolumeCreateOptions),
    CreateNetwork(NetworkCreateOptions),
    Remove { kind: WslcResourceKind, id: String },
    Prune(WslcResourceKind),
}

impl ResourceOperation {
    pub fn arguments(&self) -> DomainResult<Vec<String>> {
        match self {
            Self::CreateVolume(options) => {
                validate_name(&options.name, false)?;
                let mut args = vec!["volume".into(), "create".into()];
                if let Some((bytes, allocation)) = options.vhd {
                    if bytes == 0 {
                        return Err(invalid("capacity", ValidationCode::OutOfRange));
                    }
                    args.extend([
                        "--driver=vhd".into(),
                        format!("--opt=SizeBytes={bytes}"),
                        format!("--opt=Fixed={}", allocation == VolumeAllocation::Fixed),
                    ]);
                } else {
                    args.push("--driver=guest".into());
                }
                if !options.name.is_empty() {
                    args.push(options.name.clone());
                }
                Ok(args)
            }
            Self::CreateNetwork(options) => {
                validate_name(&options.name, true)?;
                let mut args = vec!["network".into(), "create".into(), "--driver=bridge".into()];
                let subnet = if options.subnet.is_empty() {
                    None
                } else {
                    let (address, prefix) = options
                        .subnet
                        .split_once('/')
                        .ok_or_else(|| invalid("subnet", ValidationCode::InvalidValue))?;
                    let address = address
                        .parse::<IpAddr>()
                        .map_err(|_| invalid("subnet", ValidationCode::InvalidValue))?;
                    let prefix = prefix
                        .parse::<u8>()
                        .map_err(|_| invalid("subnet", ValidationCode::InvalidValue))?;
                    if prefix == 0 || prefix > if address.is_ipv4() { 32 } else { 128 } {
                        return Err(invalid("subnet", ValidationCode::OutOfRange));
                    }
                    if address.is_ipv6() {
                        args.push("--ipv6".into());
                    }
                    args.push(format!("--subnet={}", options.subnet));
                    Some(address)
                };
                if !options.gateway.is_empty() {
                    let gateway = options
                        .gateway
                        .parse::<IpAddr>()
                        .map_err(|_| invalid("gateway", ValidationCode::InvalidValue))?;
                    if subnet.is_none_or(|subnet| subnet.is_ipv4() != gateway.is_ipv4()) {
                        return Err(invalid("gateway", ValidationCode::IncompatibleOptions));
                    }
                    args.push(format!("--gateway={}", options.gateway));
                }
                if options.internal {
                    args.push("--internal".into());
                }
                args.push(options.name.clone());
                Ok(args)
            }
            Self::Remove { kind, id } => {
                validate_argument(id, "resource")?;
                Ok(vec![
                    resource_command(*kind)?.into(),
                    "remove".into(),
                    id.clone(),
                ])
            }
            Self::Prune(kind)
                if matches!(kind, WslcResourceKind::Image | WslcResourceKind::Volume) =>
            {
                Ok(vec![
                    resource_command(*kind)?.into(),
                    "prune".into(),
                    "--force".into(),
                ])
            }
            _ => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
        }
    }
}

pub fn prune_preview_arguments(kind: WslcResourceKind) -> DomainResult<Vec<String>> {
    Ok(match kind {
        WslcResourceKind::Image => vec![
            "image",
            "list",
            "--all",
            "--no-trunc",
            "--verbose",
            "--filter",
            "dangling=true",
            "--format",
            "json",
        ],
        WslcResourceKind::Volume => vec![
            "volume",
            "list",
            "--filter",
            "dangling=true",
            "--filter",
            "driver=guest",
            "--filter",
            "label=com.docker.volume.anonymous",
            "--format",
            "json",
        ],
        _ => return Err(DomainError::new(ErrorKind::UnsupportedCapability)),
    }
    .into_iter()
    .map(str::to_owned)
    .collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSearchResult {
    pub name: String,
    pub description: String,
    pub star_count: u64,
    pub is_official: bool,
}

pub fn validate_registry(server: &str, username: &str, password: &[u8]) -> DomainResult<()> {
    validate_registry_server(server)?;
    validate_argument(username, "username")?;
    if password.is_empty()
        || password
            .iter()
            .any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
        || std::str::from_utf8(password).is_err()
    {
        return Err(invalid("password", ValidationCode::InvalidValue));
    }
    Ok(())
}

pub fn validate_registry_server(server: &str) -> DomainResult<()> {
    validate_argument(server, "registry")?;
    if server.contains('@') || server.chars().any(char::is_whitespace) {
        return Err(invalid("registry", ValidationCode::InvalidValue));
    }
    Ok(())
}

pub fn normalize_default_image_registry(input: &str) -> DomainResult<Option<String>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let without_scheme = if trimmed
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        &trimmed[8..]
    } else if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        &trimmed[7..]
    } else {
        trimmed
    };
    let cleaned = without_scheme.trim_end_matches('/');
    if cleaned.is_empty()
        || cleaned.starts_with('-')
        || cleaned.starts_with('/')
        || cleaned.contains("//")
        || cleaned
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '@' | '?' | '#' | '\\'))
    {
        return Err(invalid("registry", ValidationCode::InvalidValue));
    }
    let host = cleaned.split('/').next().unwrap_or_default();
    if host.is_empty() || (!host.contains('.') && !host.contains(':') && host != "localhost") {
        return Err(invalid("registry", ValidationCode::InvalidValue));
    }
    Ok(Some(cleaned.to_owned()))
}

pub fn apply_default_image_registry(image: &str, default_registry: Option<&str>) -> String {
    let image = image.trim();
    if image.is_empty() {
        return String::new();
    }
    let Some(registry) = default_registry.map(|value| value.trim().trim_end_matches('/')) else {
        return image.to_owned();
    };
    if registry.is_empty() || has_explicit_registry(image) {
        return image.to_owned();
    }
    format!("{registry}/{image}")
}

fn has_explicit_registry(image: &str) -> bool {
    let Some((first, _)) = image.split_once('/') else {
        return false;
    };
    first.contains('.') || first.contains(':') || first == "localhost"
}

pub fn validate_argument(value: &str, field: &str) -> DomainResult<()> {
    if value.is_empty() {
        return Err(invalid(field, ValidationCode::Required));
    }
    if value.starts_with('-') || value.chars().any(char::is_control) {
        return Err(invalid(field, ValidationCode::InvalidValue));
    }
    Ok(())
}

fn validate_name(name: &str, required: bool) -> DomainResult<()> {
    if name.is_empty() && !required {
        return Ok(());
    }
    validate_argument(name, "name")?;
    if !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(invalid("name", ValidationCode::InvalidValue));
    }
    Ok(())
}

fn resource_command(kind: WslcResourceKind) -> DomainResult<&'static str> {
    match kind {
        WslcResourceKind::Image => Ok("image"),
        WslcResourceKind::Volume => Ok("volume"),
        WslcResourceKind::Network => Ok("network"),
        _ => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
    }
}

fn invalid(field: &str, code: ValidationCode) -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: field.into(),
        code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_custom_image_registry_inputs() {
        assert_eq!(normalize_default_image_registry("   ").unwrap(), None);
        assert_eq!(
            normalize_default_image_registry("https://docker.1ms.run/").unwrap(),
            Some("docker.1ms.run".into())
        );
        assert_eq!(
            normalize_default_image_registry("http://localhost:5000/mirror/").unwrap(),
            Some("localhost:5000/mirror".into())
        );
        assert!(normalize_default_image_registry("not-a-host").is_err());
        assert!(normalize_default_image_registry("docker.1ms.run/a b").is_err());
        assert!(normalize_default_image_registry("user@docker.1ms.run").is_err());
    }

    #[test]
    fn applies_default_registry_only_to_unqualified_image_names() {
        assert_eq!(
            apply_default_image_registry("nginx:latest", Some("docker.1ms.run")),
            "docker.1ms.run/nginx:latest"
        );
        assert_eq!(
            apply_default_image_registry("rustfs/rustfs:latest", Some("docker.1ms.run/")),
            "docker.1ms.run/rustfs/rustfs:latest"
        );
        assert_eq!(
            apply_default_image_registry("ghcr.io/org/app:1.0", Some("docker.1ms.run")),
            "ghcr.io/org/app:1.0"
        );
        assert_eq!(
            apply_default_image_registry("localhost:5000/app", Some("docker.1ms.run")),
            "localhost:5000/app"
        );
        assert_eq!(apply_default_image_registry("alpine", None), "alpine");
    }
}
