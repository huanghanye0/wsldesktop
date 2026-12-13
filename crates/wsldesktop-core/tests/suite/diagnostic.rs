use wsldesktop_core::{
    diagnostic::{CommandEngine, CommandId, DiagnosticContext, LocalPrivacy},
    ports::CommandSpec,
};

use super::common::assert_absent;

fn diag<I, S>(id: u64, engine: CommandEngine, program: &str, args: I) -> DiagnosticContext
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    DiagnosticContext::new(CommandId::new(id), engine, program, args)
}

fn wslc_logs(id: u64, out: &str, err: &str) -> DiagnosticContext {
    diag(
        id,
        CommandEngine::Wslc,
        "wslc.exe",
        ["logs", "-f", "container"],
    )
    .with_output(out, err)
    .with_exit_code(1)
}

fn shell_ctx(command: &str) -> DiagnosticContext {
    diag(1, CommandEngine::Wslc, "cmd.exe", ["/c", command]).with_output(command, command)
}

#[test]
fn omitted_workload_diagnostics_reject_oversized_engine_error_codes() {
    let oversized = format!("WSLC_E_{}", "A".repeat(16 * 1024));
    let ctx = wslc_logs(1, &"application-data".repeat(2000), &oversized);
    assert!(ctx.stdout().len() + ctx.stderr().len() <= 16 * 1024 && ctx.raw_summary().is_none());
}

#[test]
fn safe_engine_summary_never_promotes_redacted_credentials_to_error_codes() {
    for text in [
        "token=0x1234ABCD",
        "Authorization: Bearer WSLC_E_PRIVATE_TOKEN",
    ] {
        let ctx = wslc_logs(1, "", text);
        assert!(ctx.raw_summary().is_none());
        assert_absent(ctx.stderr(), &["0x1234ABCD", "WSLC_E_PRIVATE_TOKEN"]);
    }
}

#[test]
fn omitted_workload_output_retains_only_known_engine_error_causes() {
    let wsl_write = diag(
        1,
        CommandEngine::Wsl,
        "wsl.exe",
        ["--", "sh", "-c", "cat > /etc/wsl.conf"],
    )
    .with_output(
        "private-guest-configuration",
        "sh: cannot create /etc/wsl.conf: Read-only file system\nprivate-error-detail",
    )
    .with_exit_code(1);
    assert_eq!(
        (wsl_write.raw_summary(), wsl_write.stderr()),
        (Some("Read-only file system"), "Read-only file system")
    );

    let logs = wslc_logs(
        2,
        "private-application-data",
        "WSLC_E_PERMISSION_DENIED private-application-detail",
    );
    assert_eq!(logs.raw_summary(), Some("WSLC_E_PERMISSION_DENIED"));
    assert_absent(
        &serde_json::to_string(&logs).unwrap(),
        &["private-application"],
    );

    let wsl_cat = diag(
        3,
        CommandEngine::Wsl,
        "wsl.exe",
        ["--", "cat", "/etc/wsl.conf"],
    )
    .with_output("错误代码: Wsl/Service/0x80070422 private-detail", "")
    .with_exit_code(1);
    assert_eq!(wsl_cat.raw_summary(), Some("0x80070422"));
}

#[test]
fn command_diagnostics_omit_guest_configuration_and_container_application_output() {
    for (engine, args) in [
        (
            CommandEngine::Wsl,
            vec![
                "-d",
                "Ubuntu",
                "-u",
                "root",
                "--",
                "sh",
                "-c",
                "cat /etc/wsl.conf",
            ],
        ),
        (
            CommandEngine::Wslc,
            vec!["--session", "sandbox", "logs", "-f", "container"],
        ),
    ] {
        let ctx = diag(1, engine, "engine.exe", args)
            .with_output("private-workload-stdout", "private-workload-stderr")
            .with_exit_code(1);
        let exported = serde_json::to_string(&ctx).unwrap();
        assert_absent(
            &exported,
            &["private-workload-stdout", "private-workload-stderr"],
        );
        assert!(exported.contains("omitted workload output") && ctx.raw_summary().is_none());
    }
}

#[test]
fn external_diagnostics_anonymize_sessions_dns_identity_and_equal_user_host_contexts() {
    type AnonymizeCase<'a> = ((&'a str, &'a str, &'a str), &'a [(&'a str, &'a str)]);
    let cases: &[AnonymizeCase<'_>] = &[
        (
            ("sample", "SAMPLE", "S-1-5-21-123"),
            &[
                (
                    "wslc-cli-sample, wslc-cli-admin-sample. wslc-cli-sample-extra",
                    "wslc-cli-<USER>, wslc-cli-admin-<USER>. wslc-cli-sample-extra",
                ),
                (
                    r"C:\Sessions\wslc-cli-sample\disk.vhdx",
                    r"C:\Sessions\wslc-cli-<USER>\disk.vhdx",
                ),
                (
                    "C:\\Users\\sample\\data on SAMPLE; username=sample",
                    "C:\\Users\\<USER>\\data on <HOST>; username=<USER>",
                ),
                (
                    r#"{"path":"C:\\Users\\sample\\data","username":"sample","host":"SAMPLE"}"#,
                    r#"{"path":"C:\\Users\\<USER>\\data","username":"<USER>","host":"<HOST>"}"#,
                ),
            ],
        ),
        (
            ("alice", "MY-PC", "S-1-5-21-123"),
            &[
                ("Host: MY-PC.", "Host: <HOST>."),
                (r"\\MY-PC.example.com\share", r"\\<HOST>.example.com\share"),
                (
                    "User: alice. SID: S-1-5-21-123.",
                    "User: <USER>. SID: <SID>.",
                ),
                (
                    "MY-PC-backup and alice-other",
                    "MY-PC-backup and alice-other",
                ),
            ],
        ),
        (
            ("sample-user", "sample-host", "S-1-5-21-123"),
            &[(
                "C:\\Users\\SAMPLE-USER\\data on SAMPLE-HOST for S-1-5-21-123; token=sample-secret; other-sample-user-name",
                "C:\\Users\\<USER>\\data on <HOST> for <SID>; token=<REDACTED>; other-sample-user-name",
            )],
        ),
        (
            ("", "", ""),
            &[(
                "Authorization: Bearer sample-secret",
                "Authorization: <REDACTED>",
            )],
        ),
    ];
    for &((user, host, sid), pairs) in cases {
        let privacy = LocalPrivacy::new(user, host, sid);
        for &(input, expected) in pairs {
            assert_eq!(privacy.anonymize(input), expected);
        }
    }
}

#[test]
fn diagnostics_keep_only_safe_environment_and_a_combined_output_budget() {
    let ctx = CommandSpec::new("wsl.exe")
        .with_env("WSL_DISTRO_NAME", "Ubuntu")
        .with_env("API_KEY", "sample-secret")
        .diagnostic_context(CommandId::new(1), CommandEngine::Wsl)
        .with_output(&"a".repeat(20_000), &"界".repeat(6_000));
    assert_absent(
        &serde_json::to_string(&ctx).unwrap(),
        &["API_KEY", "sample-secret"],
    );
    assert_eq!(
        ctx.environment().get("WSL_DISTRO_NAME").map(String::as_str),
        Some("Ubuntu")
    );
    assert!(ctx.stdout().len() + ctx.stderr().len() <= 16 * 1024);
}

#[test]
fn diagnostics_never_retain_credentials_or_stdin_payloads() {
    let ctx = diag(
        42,
        CommandEngine::Wslc,
        "wslc.exe",
        [
            "login",
            "--password",
            "sample-password",
            "https://sample-user:sample-password@registry.example",
        ],
    )
    .with_output("token=sample-token", "Authorization: Bearer sample-auth")
    .with_stdin_bytes(128);
    assert_absent(
        &serde_json::to_string(&ctx).unwrap(),
        &[
            "sample-password",
            "sample-user",
            "sample-token",
            "sample-auth",
        ],
    );
    assert_eq!(
        ctx.stdin_summary().as_deref(),
        Some("<redacted stdin: 128 bytes>")
    );
    assert_eq!(ctx.command_id(), CommandId::new(42));
}

#[test]
fn quoted_credentials_with_escapes_are_redacted_in_full() {
    let ctx = diag(1, CommandEngine::Wslc, "wslc", std::iter::empty::<String>()).with_output(
        r#"{"token":"first\"secret-tail","secret":"first\\secret-tail"}"#,
        "",
    );
    assert!(!ctx.stdout().contains("secret-tail"));
}

#[test]
fn output_limits_preserve_utf8_and_wsl_uses_stdout_when_stderr_is_empty() {
    let ctx = diag(1, CommandEngine::Wsl, "wsl", ["--list"]).with_output(
        &format!("WSL_E_SERVICE_UNAVAILABLE\n{}", "界".repeat(6000)),
        &"界".repeat(6000),
    );
    assert!(ctx.stdout().len() <= 16 * 1024);
    assert!((16 * 1024 - 2..=16 * 1024).contains(&ctx.stderr().len()));
    assert_eq!(
        ctx.with_output("\nWSL_E_SERVICE_UNAVAILABLE\n", "\n ")
            .raw_summary(),
        Some("WSL_E_SERVICE_UNAVAILABLE")
    );
}

#[test]
fn deserialized_diagnostics_are_sanitized_and_ignore_untrusted_summary() {
    let ctx: DiagnosticContext = serde_json::from_str(
        r#"{"command_id":3,"engine":"Wslc","program":"wslc","args":["login","-p","sample-password"],"stdout":"token=sample-token","stderr":"Bearer sample-auth","raw_summary":"sample-password"}"#,
    )
    .unwrap();
    assert_absent(
        &serde_json::to_string(&ctx).unwrap(),
        &["sample-password", "sample-token", "sample-auth"],
    );
    assert_eq!(
        (ctx.command_id(), ctx.raw_summary()),
        (CommandId::new(3), Some("Bearer <REDACTED>"))
    );
}

#[test]
fn command_debug_retains_only_safe_environment_keys_and_stdin_byte_count() {
    let command = CommandSpec::new("wslc")
        .with_args(["login", "-psample-password"])
        .with_stdin(b"sample-stdin".to_vec())
        .with_env("API_KEY", "sample-key");
    let debug = format!("{command:?}");
    assert_absent(
        &debug,
        &["sample-password", "sample-stdin", "sample-key", "API_KEY"],
    );
    assert!(debug.contains("WSL_UTF8"));
    assert_eq!(
        command
            .diagnostic_context(CommandId::new(1), CommandEngine::Wslc)
            .stdin_summary()
            .as_deref(),
        Some("<redacted stdin: 12 bytes>")
    );
}

#[test]
fn authorization_schemes_and_attached_short_passwords_are_redacted() {
    for key in ["--authorization", "Authorization:"] {
        let ctx = diag(
            1,
            CommandEngine::Other,
            "tool",
            [key, "Basic", "sample-auth"],
        );
        assert!(!format!("{ctx:?}").contains("sample-auth"));
    }
    for arg in [
        "-psample-password",
        "-p=sample-password",
        "-p=\"sample-password\"",
        "-p='sample-password'",
    ] {
        let ctx = shell_ctx(&format!("wslc login {arg}"));
        assert!(!ctx.args().iter().any(|a| a.contains("sample-password")));
        assert_absent(ctx.stdout(), &["sample-password"]);
        assert_absent(ctx.stderr(), &["sample-password"]);
    }
    for value in [
        "sample,password-tail",
        "sample;password-tail",
        "sample=password-tail",
        "sample\"password-tail\"",
        "\"sample\"password-tail",
        "'sample value'password-tail",
    ] {
        let ctx = shell_ctx(&format!("wslc login -p={value}"));
        assert_eq!(
            (ctx.args()[1].as_str(), ctx.stdout(), ctx.stderr()),
            (
                "wslc login -p=<REDACTED>",
                "wslc login -p=<REDACTED>",
                "wslc login -p=<REDACTED>"
            )
        );
    }
}
