use crate::invalid_id;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    ports::{CommandSpec, TerminalTarget},
    settings::TerminalProfile,
};

pub struct TerminalLauncher;

impl TerminalLauncher {
    pub fn target_command(target: &TerminalTarget) -> DomainResult<Vec<String>> {
        match target {
            TerminalTarget::DefaultWsl => Ok(vec!["wsl.exe".to_owned()]),
            TerminalTarget::WslDistro(name) => Ok(vec![
                "wsl.exe".into(),
                "--distribution".into(),
                name.clone(),
            ]),
            TerminalTarget::WslcSession(session) => Ok(vec![
                "wslc.exe".into(),
                "--session".into(),
                session.clone(),
                "system".into(),
                "session".into(),
                "shell".into(),
            ]),
            TerminalTarget::WslcContainer { session, id } => {
                if id.is_empty() || id.starts_with('-') {
                    return Err(invalid_id(id));
                }
                Ok(vec![
                    "wslc.exe".into(),
                    "--session".into(),
                    session.clone(),
                    "exec".into(),
                    "-i".into(),
                    "-t".into(),
                    id.clone(),
                    "/bin/sh".into(),
                    "-c".into(),
                    "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi".into(),
                ])
            }
            TerminalTarget::WslcRun { session, options } => {
                if session.is_empty() || session.starts_with('-') || session.contains('\0') {
                    return Err(invalid_id(session));
                }
                let mut options = options.as_ref().clone();
                options.mode = wsldesktop_core::wslc::run::RunMode::Interactive;
                let mut args = vec!["wslc.exe".into(), "--session".into(), session.clone()];
                args.extend(options.arguments()?);
                Ok(args)
            }
        }
    }

    pub fn command_plan(
        target: &TerminalTarget,
        profile: &TerminalProfile,
    ) -> DomainResult<Vec<CommandSpec>> {
        let args = Self::target_command(target)?;
        let fallback = CommandSpec::new("conhost.exe")
            .with_args(&args)
            .with_timeout(None);
        match profile {
            TerminalProfile::Integrated
            | TerminalProfile::WtReuse
            | TerminalProfile::WtNewWindow => {
                let window = if *profile == TerminalProfile::WtNewWindow {
                    "-1"
                } else {
                    "0"
                };
                let mut terminal_args =
                    vec!["-w".into(), window.into(), "new-tab".into(), "--".into()];
                terminal_args.extend(args.iter().map(|arg| arg.replace(';', "\\;")));
                Ok(vec![
                    CommandSpec::new("wt.exe")
                        .with_args(terminal_args)
                        .with_timeout(None),
                    fallback,
                ])
            }
            TerminalProfile::Conhost => Ok(vec![fallback]),
            TerminalProfile::Custom { template } => {
                let words = template_words(template)?;
                if words
                    .first()
                    .is_none_or(|word| word.is_empty() || word.contains(['{', '}']))
                    || words.iter().filter(|word| *word == "{command}").count() != 1
                {
                    return Err(invalid_template());
                }
                let mut expanded = Vec::new();
                for word in &words[1..] {
                    if word == "{command}" {
                        expanded.extend(args.clone());
                    } else if word.contains(['{', '}']) {
                        return Err(invalid_template());
                    } else {
                        expanded.push(word.clone());
                    }
                }
                Ok(vec![
                    CommandSpec::new(&words[0])
                        .with_args(expanded)
                        .with_timeout(None),
                ])
            }
        }
    }

    pub fn launch(&self, target: &TerminalTarget, profile: &TerminalProfile) -> DomainResult<()> {
        let commands = Self::command_plan(target, profile)?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows::Win32::System::Threading::{CREATE_NEW_CONSOLE, CREATE_NO_WINDOW};
            let mut failure = None;
            for command in commands {
                let started = std::time::Instant::now();
                let context = command.diagnostic_context(
                    crate::command::next_id(),
                    wsldesktop_core::diagnostic::CommandEngine::Other,
                );
                let flags = if command.program().file_name() == Some(std::ffi::OsStr::new("wt.exe"))
                {
                    CREATE_NO_WINDOW.0
                } else {
                    CREATE_NEW_CONSOLE.0
                };
                match std::process::Command::new(command.program())
                    .args(command.args())
                    .envs(command.env())
                    .creation_flags(flags)
                    .spawn()
                {
                    Ok(mut child) => {
                        crate::command::record_command(
                            context
                                .with_exit_code(0)
                                .with_duration_ms(crate::command::windows::duration_ms(started)),
                        );
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                        return Ok(());
                    }
                    Err(error) => {
                        let context = context
                            .with_failure()
                            .with_output("", &error.to_string())
                            .with_duration_ms(crate::command::windows::duration_ms(started));
                        crate::command::record_command(context.clone());
                        failure = Some(context);
                    }
                }
            }
            let error = DomainError::new(ErrorKind::CommandFailed);
            Err(if let Some(context) = failure {
                error.with_diagnostic(context)
            } else {
                error
            })
        }
        #[cfg(not(windows))]
        {
            let _ = commands;
            Err(DomainError::new(ErrorKind::UnsupportedCapability))
        }
    }
}

fn invalid_template() -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: "terminal_profile".into(),
        code: ValidationCode::InvalidValue,
    })
}

fn template_words(template: &str) -> DomainResult<Vec<String>> {
    let mut chars = template.chars().peekable();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    while let Some(ch) = chars.next() {
        if ch == '\0' {
            return Err(invalid_template());
        }
        if ch.is_whitespace() && !quoted {
            if started {
                words.push(std::mem::take(&mut word));
                started = false;
            }
            continue;
        }
        started = true;
        if ch == '\\' {
            let mut count = 1;
            while chars.peek() == Some(&'\\') {
                chars.next();
                count += 1;
            }
            if chars.peek() == Some(&'"') {
                chars.next();
                word.extend(std::iter::repeat_n('\\', count / 2));
                if count % 2 == 0 {
                    quoted = !quoted;
                } else {
                    word.push('"');
                }
            } else {
                word.extend(std::iter::repeat_n('\\', count));
            }
        } else if ch == '"' {
            quoted = !quoted;
        } else {
            word.push(ch);
        }
    }
    if quoted {
        return Err(invalid_template());
    }
    if started {
        words.push(word);
    }
    Ok(words)
}
