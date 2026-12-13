use wsldesktop_core::diagnostic::{CommandOrigin, DiagnosticContext};

pub fn title(command: &DiagnosticContext) -> String {
    std::iter::once(command.program())
        .chain(command.args().iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn status(command: &DiagnosticContext) -> String {
    crate::tr!(if command.is_failed() {
        "diagnostics.failed"
    } else if command.exit_code().is_some() {
        "diagnostics.completed"
    } else {
        "diagnostics.running"
    })
}

pub fn duration(command: &DiagnosticContext) -> String {
    if command.exit_code().is_none() && !command.is_failed() {
        crate::tr!("common.not_available")
    } else {
        format!("{} ms", command.duration_ms())
    }
}

pub fn details(command: &DiagnosticContext) -> String {
    let environment = command
        .environment()
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}: {}\n\n{}\n{}\n\n{}\n{}\n\n{}\n{}",
        crate::tr!("diagnostics.command_id"),
        command.command_id().value(),
        crate::tr!("diagnostics.command"),
        title(command),
        crate::tr!("tasks.state"),
        status(command),
        crate::tr!("diagnostics.origin"),
        crate::tr!(match command.origin() {
            CommandOrigin::UserOperation => "diagnostics.user_operation",
            CommandOrigin::BackgroundProbe => "diagnostics.background_probe",
        }),
        crate::tr!("diagnostics.exit_code"),
        command
            .exit_code()
            .map(|code| code.to_string())
            .unwrap_or_else(|| crate::tr!("common.not_available")),
        crate::tr!("diagnostics.duration"),
        duration(command),
        crate::tr!("diagnostics.stdin"),
        command
            .stdin_summary()
            .unwrap_or_else(|| crate::tr!("common.not_available")),
        crate::tr!("diagnostics.environment"),
        environment,
        crate::tr!("diagnostics.stdout"),
        command.stdout(),
        crate::tr!("diagnostics.stderr"),
        command.stderr()
    )
}
