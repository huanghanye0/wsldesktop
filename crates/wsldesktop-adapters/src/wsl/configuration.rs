use super::NativeWslGateway;
use crate::{command::decode_output, configuration::ConfigBackups, invalid_id, lock_unpoisoned};
use std::time::Duration;
use wsldesktop_core::{
    configuration::{
        ConfigBackup, ConfigDocument, ConfigFormat, ConfigSnapshot, DistroConfigDocument,
        GuestConfigRequest,
    },
    diagnostic::CommandEngine,
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    ports::{
        CancellationToken, CommandOutput, CommandSpec, DistroState, WslDistro, WslEnvironment,
        WslGateway,
    },
};

const READ_CONFIG: &str = "if [ -L /etc/wsl.conf ]; then exit 43; elif [ -f /etc/wsl.conf ]; then cat /etc/wsl.conf; elif [ -e /etc/wsl.conf ]; then exit 43; else exit 42; fi";

const WRITE_CONFIG: &str = r#"set -eu
command -v sha256sum >/dev/null || exit 45
check_source() {
    if [ -L /etc/wsl.conf ]; then exit 43
    elif [ -f /etc/wsl.conf ]; then
        checksum=$(sha256sum /etc/wsl.conf) || exit 45
        actual=${checksum%% *}
    elif [ -e /etc/wsl.conf ]; then exit 43
    else actual=absent; fi
    [ "$actual" = "$1" ] || exit 44
}
check_source "$1"
temporary=/etc/wsl.conf.wsldesktop.tmp
[ ! -e "$temporary" ] && [ ! -L "$temporary" ] || exit 43
umask 022
(set -C; : > "$temporary") || exit 43
trap 'rm -f "$temporary"' EXIT
trap 'exit 46' HUP INT TERM
cat > "$temporary"
checksum=$(sha256sum "$temporary") || exit 45
[ "${checksum%% *}" = "$2" ] || exit 44
chmod 644 "$temporary"
check_source "$1"
mv -fT "$temporary" /etc/wsl.conf
trap - EXIT HUP INT TERM
"#;

static CONFIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn load(
    gateway: &NativeWslGateway,
    request: &GuestConfigRequest,
) -> DomainResult<ConfigSnapshot> {
    let _lock = lock_unpoisoned(&CONFIG_LOCK);
    let distro = fresh_distro(gateway, request)?;
    let result = read_config(gateway, &distro.name);
    restore_stopped(gateway, &distro, result)
}

pub(super) fn save(
    gateway: &NativeWslGateway,
    request: &GuestConfigRequest,
    expected: &ConfigSnapshot,
    bytes: &[u8],
) -> DomainResult<ConfigSnapshot> {
    if expected.document().format() != ConfigFormat::WslConf {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    if bytes.len() as u64 > crate::wsl_config::MAX_BYTES {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let normalized = DistroConfigDocument::from_bytes(bytes.to_vec())?.with_changes(&[])?;
    if normalized.len() as u64 > crate::wsl_config::MAX_BYTES {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let saved = ConfigSnapshot::from_bytes(ConfigFormat::WslConf, Some(normalized))?;
    let _lock = lock_unpoisoned(&CONFIG_LOCK);
    let distro = fresh_distro(gateway, request)?;
    let result = (|| {
        let original = read_config(gateway, &distro.name)?;
        if original.fingerprint() != expected.fingerprint() {
            return Err(DomainError::new(ErrorKind::ConfigConflict));
        }
        if original.bytes() == saved.bytes() {
            return Ok(original);
        }
        if let ConfigDocument::WslConf(document) = saved.document()
            && let Some(user) = document.value("user", "default")?
        {
            if user.is_empty()
                || user.starts_with('-')
                || user.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err(DomainError::new(ErrorKind::ValidationFailed {
                    field: "user.default".into(),
                    code: ValidationCode::InvalidValue,
                }));
            }
            let (command, output) = run_wsl(
                gateway,
                &["-d", &distro.name, "-u", "root", "--", "id", "-u", &user],
                None,
            )?;
            if output.exit_code() == Some(1) {
                if !request.is_default_user_approved(&user, saved.bytes().unwrap()) {
                    return Err(DomainError::new(ErrorKind::DefaultUserUnverified { user })
                        .with_diagnostic(crate::command::output_context(
                            &command,
                            &output,
                            CommandEngine::Wsl,
                        )));
                }
            } else if output.exit_code() != Some(0)
                || decode_output(output.stdout())
                    .trim()
                    .parse::<u32>()
                    .is_err()
            {
                return Err(command_error(&command, &output));
            }
        }
        verify_identity(gateway, &distro)?;
        if let Some(bytes) = original.bytes() {
            backups(request).record(bytes)?;
        }
        let expected_hash = original
            .fingerprint()
            .map(hex_digest)
            .unwrap_or_else(|| "absent".into());
        let payload_hash = hex_digest(saved.fingerprint().unwrap());
        let (command, output) = run_wsl(
            gateway,
            &[
                "-d",
                &distro.name,
                "-u",
                "root",
                "--",
                "sh",
                "-c",
                WRITE_CONFIG,
                "wsldesktop-config",
                &expected_hash,
                &payload_hash,
            ],
            Some(saved.bytes().unwrap().to_vec()),
        )?;
        match output.exit_code() {
            Some(0) => Ok(saved),
            Some(44) => Err(DomainError::new(ErrorKind::ConfigConflict)),
            _ => Err(command_error(&command, &output)),
        }
    })();
    restore_stopped(gateway, &distro, result)
}

pub(super) fn backups(request: &GuestConfigRequest) -> ConfigBackups {
    ConfigBackups::new(
        request.backups_directory().to_owned(),
        ConfigFormat::WslConf,
    )
}

pub(super) fn restore(
    gateway: &NativeWslGateway,
    request: &GuestConfigRequest,
    expected: &ConfigSnapshot,
    backup: &ConfigBackup,
) -> DomainResult<ConfigSnapshot> {
    let snapshot = backups(request).preview(backup)?;
    save(
        gateway,
        request,
        expected,
        snapshot
            .bytes()
            .ok_or_else(|| DomainError::new(ErrorKind::ConfigConflict))?,
    )
}

fn run_wsl(
    gateway: &NativeWslGateway,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> DomainResult<(CommandSpec, CommandOutput)> {
    let mut command = CommandSpec::new(&gateway.executable)
        .with_args(args.iter().copied())
        .with_timeout(Some(Duration::from_secs(10)));
    if let Some(stdin) = stdin {
        command = command.with_stdin(stdin);
    }
    let output = gateway
        .runner
        .run(&command, &CancellationToken::default())?;
    Ok((command, output))
}

fn hex_digest(hash: [u8; 32]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn verify_identity(gateway: &NativeWslGateway, distro: &WslDistro) -> DomainResult<()> {
    if gateway.registry.list_wsl_distros()?.iter().any(|current| {
        current.name.eq_ignore_ascii_case(&distro.name)
            && Some(&current.id) == distro.registry_id.as_ref()
            && Some(&current.base_path) == distro.base_path.as_ref()
            && current.flags & 8 == distro.flags & 8
    }) {
        Ok(())
    } else {
        Err(DomainError::new(ErrorKind::ConfigConflict))
    }
}

fn fresh_distro(
    gateway: &NativeWslGateway,
    request: &GuestConfigRequest,
) -> DomainResult<WslDistro> {
    let expected = request.distro();
    if expected.name.is_empty()
        || expected.name.starts_with('-')
        || expected.name.chars().any(char::is_control)
    {
        return Err(invalid_id(&expected.name));
    }
    if expected.registry_id.is_none() || expected.is_orphaned {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    let snapshot = gateway.discover()?;
    if let Some(error) = snapshot.diagnostic {
        return Err(error);
    }
    if snapshot.environment != WslEnvironment::Ready {
        return Err(DomainError::new(ErrorKind::WslServiceUnavailable));
    }
    let current = snapshot
        .distros
        .into_iter()
        .find(|distro| distro.name.eq_ignore_ascii_case(&expected.name))
        .ok_or_else(|| invalid_id(&expected.name))?;
    if current.registry_id != expected.registry_id
        || current.base_path != expected.base_path
        || current.version != expected.version
    {
        return Err(DomainError::new(ErrorKind::ConfigConflict));
    }
    if !matches!(current.state, DistroState::Running | DistroState::Stopped) {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    if current.state == DistroState::Stopped && !request.is_wakeup_allowed() {
        return Err(DomainError::new(ErrorKind::ConfirmationRequired));
    }
    Ok(current)
}

fn read_config(gateway: &NativeWslGateway, name: &str) -> DomainResult<ConfigSnapshot> {
    let (command, output) = run_wsl(
        gateway,
        &["-d", name, "-u", "root", "--", "sh", "-c", READ_CONFIG],
        None,
    )?;
    match output.exit_code() {
        Some(0) => {
            if output.stdout().len() as u64 > crate::wsl_config::MAX_BYTES {
                return Err(DomainError::new(ErrorKind::SerializationFailed));
            }
            ConfigSnapshot::from_bytes(ConfigFormat::WslConf, Some(output.stdout().to_vec()))
        }
        Some(42) => ConfigSnapshot::from_bytes(ConfigFormat::WslConf, None),
        _ => Err(command_error(&command, &output)),
    }
}

fn restore_stopped<T>(
    gateway: &NativeWslGateway,
    distro: &WslDistro,
    result: DomainResult<T>,
) -> DomainResult<T> {
    if distro.state == DistroState::Stopped {
        let restored = (|| {
            verify_identity(gateway, distro)?;
            let (command, output) = run_wsl(gateway, &["--terminate", &distro.name], None)?;
            if output.exit_code() != Some(0) {
                return Err(command_error(&command, &output));
            }
            Ok(())
        })();
        if let Err(restore_error) = restored {
            let diagnostic = restore_error.diagnostic().cloned();
            let error = DomainError::new(ErrorKind::StoppedStateRestoreFailed {
                distro: distro.name.clone(),
                operation_error: result.err().map(Box::new),
                restore_error: Box::new(restore_error),
            });
            return Err(match diagnostic {
                Some(diagnostic) => error.with_diagnostic(diagnostic),
                None => error,
            });
        }
    }
    result
}

fn command_error(command: &CommandSpec, output: &CommandOutput) -> DomainError {
    DomainError::new(ErrorKind::CommandFailed).with_diagnostic(crate::command::output_context(
        command,
        output,
        CommandEngine::Wsl,
    ))
}
