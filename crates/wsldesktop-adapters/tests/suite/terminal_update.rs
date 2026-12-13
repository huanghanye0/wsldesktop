use wsldesktop_adapters::{terminal::TerminalLauncher, update::parse_release_response};
use wsldesktop_core::{
    ports::{CommandSpec, TerminalTarget, UpdateRequest},
    settings::TerminalProfile,
    wslc::run::RunContainerOptions,
};

fn plan(target: &TerminalTarget, profile: &TerminalProfile) -> Vec<CommandSpec> {
    TerminalLauncher::command_plan(target, profile).unwrap()
}

fn update_request(version: &str) -> UpdateRequest {
    let mut req = UpdateRequest::default();
    req.current_version = version.into();
    req
}

#[test]
fn windows_terminal_escapes_semicolons_and_respects_window_preference() {
    let target = TerminalTarget::WslDistro("Ubuntu; new-tab".into());
    let commands = plan(&target, &TerminalProfile::WtReuse);
    assert_eq!(commands[0].program().to_str(), Some("wt.exe"));
    assert_eq!(
        commands[0].args(),
        [
            "-w",
            "0",
            "new-tab",
            "--",
            "wsl.exe",
            "--distribution",
            "Ubuntu\\; new-tab"
        ]
    );
    assert_eq!(commands[1].program().to_str(), Some("conhost.exe"));
    assert_eq!(
        commands[1].args(),
        ["wsl.exe", "--distribution", "Ubuntu; new-tab"]
    );
    assert_eq!(
        plan(&target, &TerminalProfile::WtNewWindow)[0].args()[1],
        "-1"
    );
}

#[test]
fn custom_templates_expand_argument_vectors_without_reparsing_target_values() {
    let profile = TerminalProfile::Custom {
        template: "\"C:\\Program Files\\WezTerm\\wezterm.exe\" start -- {command}".into(),
    };
    let target = TerminalTarget::WslDistro("Ubuntu \"dev\"; tab".into());
    let commands = plan(&target, &profile);
    assert_eq!(
        commands[0].program().to_str(),
        Some("C:\\Program Files\\WezTerm\\wezterm.exe")
    );
    assert_eq!(
        commands[0].args(),
        [
            "start",
            "--",
            "wsl.exe",
            "--distribution",
            "Ubuntu \"dev\"; tab"
        ]
    );
    let missing_placeholder = TerminalProfile::Custom {
        template: "alacritty --command".into(),
    };
    assert!(TerminalLauncher::command_plan(&target, &missing_placeholder).is_err());
}

#[test]
fn wslc_terminal_targets_place_session_before_the_interactive_command() {
    let shell = plan(
        &TerminalTarget::WslcSession("dev".into()),
        &TerminalProfile::Conhost,
    );
    assert_eq!(
        shell[0].args(),
        ["wslc.exe", "--session", "dev", "system", "session", "shell"]
    );
    let exec = plan(
        &TerminalTarget::WslcContainer {
            session: "dev".into(),
            id: "abc123".into(),
        },
        &TerminalProfile::Conhost,
    );
    assert_eq!(
        exec[0].args(),
        [
            "wslc.exe",
            "--session",
            "dev",
            "exec",
            "-i",
            "-t",
            "abc123",
            "/bin/sh",
            "-c",
            "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi"
        ]
    );
}

#[test]
fn interactive_run_opens_a_real_terminal_with_validated_options() {
    let target = TerminalTarget::WslcRun {
        session: "dev".into(),
        options: Box::new(RunContainerOptions::new("alpine")),
    };
    assert_eq!(
        plan(&target, &TerminalProfile::Conhost)[0].args(),
        [
            "wslc.exe",
            "--session",
            "dev",
            "run",
            "-i",
            "-t",
            "--restart=no",
            "alpine"
        ]
    );
}

#[cfg(windows)]
#[test]
fn failed_terminal_launches_keep_sanitized_command_history() {
    let error = TerminalLauncher
        .launch(
            &TerminalTarget::WslDistro("Ubuntu token=sample-secret".into()),
            &TerminalProfile::Custom {
                template: "D:\\missing-wsldesktop-fixture\\terminal.exe {command}".into(),
            },
        )
        .unwrap_err();
    let context = error.diagnostic().unwrap();
    assert!(
        !serde_json::to_string(context)
            .unwrap()
            .contains("sample-secret")
    );
    let ring = wsldesktop_adapters::command::command_log();
    assert_eq!(
        ring.lock()
            .unwrap()
            .entries()
            .iter()
            .find(|e| e.command_id() == context.command_id()),
        Some(context)
    );
}

#[test]
fn release_selection_uses_semantic_versions_and_excludes_drafts_and_prereleases() {
    let mut request = update_request("1.0.0");
    let bytes = br#"[
        {"tag_name":"v1.2.0-rc.1","html_url":"https://github.com/huanghanye0/wsldesktop/releases/tag/v1.2.0-rc.1","body":"Preview","draft":false,"prerelease":true},
        {"tag_name":"v1.10.0","html_url":"https://github.com/huanghanye0/wsldesktop/releases/tag/v1.10.0","body":"Stable","draft":false,"prerelease":false},
        {"tag_name":"v2.0.0","html_url":"https://github.com/huanghanye0/wsldesktop/releases/tag/v2.0.0","body":"Draft","draft":true,"prerelease":false}
    ]"#;
    let release = parse_release_response(bytes, &request).unwrap().unwrap();
    assert_eq!(
        (release.version.as_str(), release.notes.as_str()),
        ("1.10.0", "Stable")
    );
    request.current_version = "1.10.0".into();
    assert!(parse_release_response(bytes, &request).unwrap().is_none());
    request.include_prerelease = true;
    let preview = br#"{"tag_name":"v1.11.0-rc.1","html_url":"https://github.com/huanghanye0/wsldesktop/releases/tag/v1.11.0-rc.1","body":null,"draft":false,"prerelease":true}"#;
    let release = parse_release_response(preview, &request).unwrap().unwrap();
    assert_eq!(release.version, "1.11.0-rc.1");
    assert!(release.notes.is_empty());
}

#[test]
fn update_payloads_are_bounded_and_downloads_must_point_to_the_matching_release() {
    let request = update_request("1.0.0");
    assert!(parse_release_response(&vec![b' '; 1024 * 1024 + 1], &request).is_err());
    assert!(parse_release_response(b"not json", &request).is_err());
    for url in [
        "javascript:alert(1)",
        "https://github.com/other/repo/releases/tag/v2.0.0",
        "https://github.com/huanghanye0/wsldesktop/releases/tag/v3.0.0",
    ] {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "tag_name": "v2.0.0", "html_url": url, "body": "Notes", "draft": false, "prerelease": false
        }))
        .unwrap();
        assert!(parse_release_response(&bytes, &request).unwrap().is_none());
    }
}

#[test]
fn release_build_metadata_does_not_make_an_equal_version_an_upgrade() {
    let bytes = br#"{"tag_name":"v1.0.0+build.2","html_url":"https://github.com/huanghanye0/wsldesktop/releases/tag/v1.0.0+build.2","body":"Metadata only","draft":false,"prerelease":false}"#;
    assert!(
        parse_release_response(bytes, &update_request("1.0.0"))
            .unwrap()
            .is_none()
    );
}
