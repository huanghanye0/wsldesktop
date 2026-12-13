use wsldesktop_core::error::{DomainError, ErrorKind, IoOperation, ValidationCode};
pub fn render(error: &DomainError) -> String {
    match error.kind() {
        ErrorKind::WslNotInstalled => crate::tr!("errors.wsl_not_installed"),
        ErrorKind::WslServiceUnavailable => crate::tr!("errors.wsl_service_unavailable"),
        ErrorKind::WslcNotInstalled => crate::tr!("errors.wslc_not_installed"),
        ErrorKind::WslcDisabledByPolicy => crate::tr!("errors.wslc_disabled_by_policy"),
        ErrorKind::PermissionDenied => crate::tr!("errors.permission_denied"),
        ErrorKind::UacCancelled => crate::tr!("errors.uac_cancelled"),
        ErrorKind::RebootRequired => crate::tr!("errors.reboot_required"),
        ErrorKind::PathNotEmpty => crate::tr!("errors.path_not_empty"),
        ErrorKind::ConfigConflict => crate::tr!("errors.config_conflict"),
        ErrorKind::DefaultUserUnverified { user } => {
            crate::tr!("errors.default_user_unverified", user = user)
        }
        ErrorKind::ConfigSyntaxError { line, column } => {
            crate::tr!("errors.config_syntax", line = line, column = column)
        }
        ErrorKind::StoppedStateRestoreFailed {
            distro,
            operation_error,
            restore_error,
        } => {
            let message = crate::tr!(
                "errors.stopped_state_restore_failed",
                name = distro,
                reason = render(restore_error)
            );
            match operation_error {
                Some(error) => format!("{} {}", render(error), message),
                None => message,
            }
        }
        ErrorKind::CommandTimeout => crate::tr!("errors.command_timeout"),
        ErrorKind::CommandFailed => crate::tr!("errors.command_failed"),
        ErrorKind::Cancelled => crate::tr!("errors.cancelled"),
        ErrorKind::NonInterruptible => crate::tr!("errors.non_interruptible"),
        ErrorKind::UnsupportedCapability => crate::tr!("errors.unsupported_capability"),
        ErrorKind::ConfirmationRequired => crate::tr!("errors.confirmation_required"),
        ErrorKind::SparseRestoreFailed { distro } => {
            crate::tr!("errors.sparse_restore_failed", name = distro)
        }
        ErrorKind::SerializationFailed => crate::tr!("errors.serialization_failed"),
        ErrorKind::DiskSpaceInsufficient {
            required_bytes,
            available_bytes,
        } => crate::tr!(
            "errors.disk_space",
            required = crate::task::bytes(*required_bytes),
            available = crate::task::bytes(*available_bytes)
        ),
        ErrorKind::ValidationFailed { field, code } => crate::tr!(
            "errors.validation",
            field = match field.as_str() {
                "migration_staging" => crate::tr!("migration.staging"),
                "migration_backup" => crate::tr!("migration.backup_label"),
                "migration" => crate::tr!("tasks.kind.distro_migration"),
                "name" => crate::tr!("common.name"),
                "image" => crate::tr!("wslc_run.image"),
                "ports" => crate::tr!("wslc_run.ports"),
                "mounts" => crate::tr!("wslc_run.mounts"),
                "environment" => crate::tr!("wslc_run.environment"),
                "restart" => crate::tr!("wslc_run.restart"),
                "limits" => crate::tr!("wslc_run.limits"),
                "labels" => crate::tr!("wslc_run.labels"),
                "command" => crate::tr!("wslc_run.command"),
                "working_directory" => crate::tr!("wslc_run.workdir"),
                "capacity" => crate::tr!("wslc_resource.capacity"),
                "subnet" => crate::tr!("wslc_resource.subnet"),
                "gateway" => crate::tr!("wslc_resource.gateway"),
                "registry" => crate::tr!("wslc_resource.registry"),
                "username" => crate::tr!("wslc_resource.username"),
                "password" => crate::tr!("wslc_resource.password"),
                "path" => crate::tr!("wslc_resource.path"),
                "resource" => crate::tr!("wslc_resource.name"),
                _ => field.clone(),
            },
            reason = validation(*code)
        ),
        ErrorKind::ResourceLocked {
            holder_task_id,
            holder_kind,
        } => crate::tr!(
            "errors.resource_locked",
            id = holder_task_id.value(),
            task = crate::task::kind(*holder_kind)
        ),
        ErrorKind::InvalidIdentifier { value } => {
            crate::tr!("errors.invalid_identifier", value = value)
        }
        ErrorKind::UnsupportedSchema { found, supported } => crate::tr!(
            "errors.unsupported_schema",
            found = found,
            supported = supported
        ),
        ErrorKind::InvalidPath { path } => crate::tr!("errors.invalid_path", path = path.display()),
        ErrorKind::AppAutostartCommandTooLong => crate::tr!("desktop.command_too_long"),
        ErrorKind::IoFailure {
            operation,
            path,
            code,
        } => crate::tr!(
            "errors.io_failure",
            operation = io_operation(*operation),
            path = path.display(),
            code = code
                .map(|c| c.to_string())
                .unwrap_or_else(|| crate::tr!("common.not_available"))
        ),
    }
}
pub fn validation(code: ValidationCode) -> String {
    crate::tr!(match code {
        ValidationCode::Required => "errors.required",
        ValidationCode::InvalidValue => "errors.invalid_value",
        ValidationCode::OutOfRange => "errors.out_of_range",
        ValidationCode::PathOverlap => "errors.path_overlap",
        ValidationCode::IncompatibleOptions => "errors.incompatible_options",
    })
}
fn io_operation(operation: IoOperation) -> String {
    crate::tr!(match operation {
        IoOperation::CreateDirectory => "errors.create_directory",
        IoOperation::Read => "errors.read",
        IoOperation::Write => "errors.write",
        IoOperation::Flush => "errors.flush",
        IoOperation::Replace => "errors.replace",
        IoOperation::Quarantine => "errors.quarantine",
    })
}
