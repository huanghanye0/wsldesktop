use super::{ACTION_TIMEOUT, NativeWslcGateway};
use crate::check_cancelled;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, WslcEnvironment, WslcGateway, WslcResource},
    resource_lock::WslcResourceKind,
    wslc::resources::{
        ResourceOperation, prune_preview_arguments, validate_registry, validate_registry_server,
    },
};

pub(super) fn operate(
    gateway: &NativeWslcGateway,
    session: &str,
    operation: &ResourceOperation,
    cancellation: &CancellationToken,
) -> DomainResult<()> {
    check_cancelled(cancellation)?;
    let args = operation.arguments()?;
    gateway.require_session(session)?;
    let suffix: Vec<_> = args.iter().map(String::as_str).collect();
    gateway.session_query(session, &suffix, cancellation, ACTION_TIMEOUT)?;
    Ok(())
}

pub(super) fn prune_candidates(
    gateway: &NativeWslcGateway,
    session: &str,
    kind: WslcResourceKind,
) -> DomainResult<Vec<WslcResource>> {
    let mut args = prune_preview_arguments(kind)?;
    gateway.require_session(session)?;
    args.splice(0..0, ["--session".into(), session.into()]);
    let output = gateway.run_query(gateway.command(args)?, &CancellationToken::default())?;
    let mut resources = wsldesktop_core::wslc::parse_resources(session, kind, output.stdout())?;
    if kind == WslcResourceKind::Image {
        resources.retain(|resource| {
            resource
                .properties()
                .get("Containers")
                .and_then(serde_json::Value::as_str)
                .and_then(|value| value.parse::<u64>().ok())
                == Some(0)
        });
    } else {
        let mut candidates = Vec::new();
        for resource in resources {
            let records = gateway.inspect_resource(session, kind, &resource.id)?;
            if let Some(record) = records.into_iter().find(|record| {
                record.get("Name").and_then(serde_json::Value::as_str) == Some(&resource.id)
                    && record.get("Driver").and_then(serde_json::Value::as_str) == Some("guest")
                    && record.get("Options").is_some_and(|value| {
                        value.is_null()
                            || value.as_object().is_some_and(|options| options.is_empty())
                    })
            }) {
                candidates.push(resource.with_properties(record));
            }
        }
        resources = candidates;
    }
    Ok(resources)
}

pub(super) fn login(
    gateway: &NativeWslcGateway,
    session: Option<&str>,
    server: &str,
    username: &str,
    password: &[u8],
    cancellation: &CancellationToken,
) -> DomainResult<()> {
    check_cancelled(cancellation)?;
    validate_registry(server, username, password)?;
    let mut args = Vec::new();
    if let Some(session) = session {
        gateway.require_session(session)?;
        args.extend(["--session".into(), session.to_owned()]);
    } else {
        let snapshot = gateway.discover()?;
        if let Some(error) = snapshot.diagnostic {
            return Err(error);
        }
        if !matches!(
            snapshot.environment,
            WslcEnvironment::Ready | WslcEnvironment::Standby
        ) {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
    }
    args.extend([
        "login".into(),
        format!("--username={username}"),
        "--password-stdin".into(),
        server.into(),
    ]);
    let mut payload = password.to_vec();
    payload.push(b'\n');
    gateway.run_query(
        gateway
            .command(args)?
            .with_stdin(payload)
            .with_timeout(Some(ACTION_TIMEOUT)),
        cancellation,
    )?;
    Ok(())
}

pub(super) fn logout(
    gateway: &NativeWslcGateway,
    server: &str,
    cancellation: &CancellationToken,
) -> DomainResult<()> {
    check_cancelled(cancellation)?;
    validate_registry_server(server)?;
    gateway.query(&["logout", server], cancellation, ACTION_TIMEOUT)?;
    Ok(())
}
