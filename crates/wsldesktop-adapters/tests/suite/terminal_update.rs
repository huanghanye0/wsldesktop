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

#[test]
fn release_assets_and_checksums_are_parsed_and_untrusted_urls_rejected() {
    let setup_hash = "a".repeat(64);
    let portable_hash = "b".repeat(64);
    let payload = serde_json::to_vec(&serde_json::json!({
        "tag_name": "v2.0.0",
        "html_url": "https://github.com/huanghanye0/wsldesktop/releases/tag/v2.0.0",
        "body": "Notes",
        "draft": false,
        "prerelease": false,
        "assets": [
            {
                "name": "WSLDesktop-2.0.0-x64-setup.exe",
                "browser_download_url": "https://github.com/huanghanye0/wsldesktop/releases/download/v2.0.0/WSLDesktop-2.0.0-x64-setup.exe",
                "size": 12345,
                "digest": format!("sha256:{}", setup_hash.to_uppercase())
            },
            {
                "name": "WSLDesktop-2.0.0-x64-portable.zip",
                "browser_download_url": "https://github.com/huanghanye0/wsldesktop/releases/download/v2.0.0/WSLDesktop-2.0.0-x64-portable.zip",
                "size": 23456,
                "digest": format!("sha256:{portable_hash}")
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/huanghanye0/wsldesktop/releases/download/v2.0.0/SHA256SUMS.txt"
            }
        ]
    }))
    .unwrap();
    let release = parse_release_response(&payload, &update_request("1.0.0"))
        .unwrap()
        .unwrap();
    let installer = release.installer_asset.as_ref().unwrap();
    assert_eq!(installer.name, "WSLDesktop-2.0.0-x64-setup.exe");
    assert_eq!(installer.size, Some(12345));
    assert_eq!(installer.sha256.as_deref(), Some(setup_hash.as_str()));
    let portable = release.portable_asset.as_ref().unwrap();
    assert_eq!(portable.name, "WSLDesktop-2.0.0-x64-portable.zip");
    assert_eq!(portable.sha256.as_deref(), Some(portable_hash.as_str()));
    assert_eq!(
        release.checksums_url.as_deref(),
        Some("https://github.com/huanghanye0/wsldesktop/releases/download/v2.0.0/SHA256SUMS.txt")
    );

    let forged = serde_json::to_vec(&serde_json::json!({
        "tag_name": "v2.0.0",
        "html_url": "https://github.com/huanghanye0/wsldesktop/releases/tag/v2.0.0",
        "body": "Notes",
        "draft": false,
        "prerelease": false,
        "assets": [
            {
                "name": "WSLDesktop-2.0.0-x64-setup.exe",
                "browser_download_url": "https://evil.example/WSLDesktop-2.0.0-x64-setup.exe"
            }
        ]
    }))
    .unwrap();
    let forged_release = parse_release_response(&forged, &update_request("1.0.0"))
        .unwrap()
        .unwrap();
    assert!(forged_release.installer_asset.is_none());
}

#[test]
fn sha256sums_and_download_redirect_url_validation_enforce_constraints() {
    use wsldesktop_adapters::update::{parse_allowed_download_url, parse_sha256sums};
    let h1 = "0123456789abcdef".repeat(4);
    let h2 = "fedcba9876543210".repeat(4);
    let sums = format!(
        "{h1}  WSLDesktop-2.0.0-x64-setup.exe\n{h2} *./WSLDesktop-2.0.0-x64-portable.zip\n"
    );
    assert_eq!(
        parse_sha256sums(sums.as_bytes(), "WSLDesktop-2.0.0-x64-setup.exe").as_deref(),
        Some(h1.as_str())
    );
    assert_eq!(
        parse_sha256sums(sums.as_bytes(), "WSLDesktop-2.0.0-x64-portable.zip").as_deref(),
        Some(h2.as_str())
    );
    assert!(parse_sha256sums(sums.as_bytes(), "missing.exe").is_none());

    assert!(
        parse_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo?token=1"
        )
        .is_ok()
    );
    assert!(
        parse_allowed_download_url("https://release-assets.githubusercontent.com/assets/123")
            .is_ok()
    );
    for rejected in [
        "http://github.com/huanghanye0/wsldesktop/releases/download/v2.0.0/file.exe",
        "https://evil.example/file.exe",
        "https://user@github.com/file.exe",
        "https://github.com:8443/file.exe",
        "https://github.com/bad path",
    ] {
        assert!(
            parse_allowed_download_url(rejected).is_err(),
            "expected rejection for {rejected}"
        );
    }
}

#[test]
fn portable_archive_extract_swap_and_backup_cleanup_preserve_data() {
    use std::io::Write;
    use wsldesktop_adapters::update::{
        apply_portable_swap, cleanup_stale_portable_backup, extract_portable_archive,
        portable_backup_path,
    };

    let root = std::env::temp_dir().join(format!(
        "wsldesktop-portable-update-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let app_dir = root.join("app");
    let staging = root.join("staging");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::create_dir_all(&staging).unwrap();
    let exe_path = app_dir.join("wsldesktop.exe");
    let data_file = app_dir.join("data").join("settings.json");
    std::fs::create_dir_all(data_file.parent().unwrap()).unwrap();
    std::fs::write(&exe_path, b"old-binary").unwrap();
    std::fs::write(&data_file, b"{\"keep\":true}").unwrap();

    let zip_path = root.join("update.zip");
    {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        writer.start_file("wsldesktop.exe", opts).unwrap();
        writer.write_all(b"new-binary").unwrap();
        writer.start_file("LICENSE", opts).unwrap();
        writer.write_all(b"MIT").unwrap();
        writer.start_file("portable.flag", opts).unwrap();
        writer.finish().unwrap();
    }

    let (staged_exe, staged_license) = extract_portable_archive(&zip_path, &staging).unwrap();
    apply_portable_swap(&exe_path, &staged_exe, staged_license.as_deref()).unwrap();
    assert_eq!(std::fs::read(&exe_path).unwrap(), b"new-binary");
    assert_eq!(std::fs::read(app_dir.join("LICENSE")).unwrap(), b"MIT");
    assert_eq!(
        std::fs::read(portable_backup_path(&exe_path)).unwrap(),
        b"old-binary"
    );
    assert_eq!(std::fs::read(&data_file).unwrap(), b"{\"keep\":true}");

    cleanup_stale_portable_backup(&exe_path);
    assert!(!portable_backup_path(&exe_path).exists());

    // Zip with path traversal must be rejected.
    let bad_zip = root.join("bad.zip");
    {
        let file = std::fs::File::create(&bad_zip).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        writer.start_file("../evil.exe", opts).unwrap();
        writer.write_all(b"bad").unwrap();
        writer.finish().unwrap();
    }
    let bad_staging = root.join("bad-staging");
    std::fs::create_dir_all(&bad_staging).unwrap();
    assert!(extract_portable_archive(&bad_zip, &bad_staging).is_err());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn installer_update_args_enable_silent_relaunch_and_respect_locale_and_install_scope() {
    use wsldesktop_adapters::update::installer_update_args;

    assert_eq!(
        installer_update_args("zh-CN", false),
        vec![
            "/SILENT",
            "/NORESTART",
            "/SP-",
            "/RELAUNCH",
            "/LANG=chinesesimplified"
        ]
    );
    assert_eq!(
        installer_update_args("en", false),
        vec![
            "/SILENT",
            "/NORESTART",
            "/SP-",
            "/RELAUNCH",
            "/LANG=english"
        ]
    );
    assert_eq!(
        installer_update_args("zh-CN", true),
        vec![
            "/SILENT",
            "/NORESTART",
            "/SP-",
            "/RELAUNCH",
            "/LANG=chinesesimplified",
            "/ALLUSERS"
        ]
    );
}

#[test]
fn program_files_detection_and_cached_sha256_verification_enforce_boundaries() {
    use std::path::{Path, PathBuf};
    use wsldesktop_adapters::update::{file_matches_sha256, is_path_under_program_files};

    let roots = vec![
        PathBuf::from(r"C:\Program Files"),
        PathBuf::from(r"C:\Program Files (x86)"),
    ];
    assert!(is_path_under_program_files(
        Path::new(r"C:\Program Files\WSLDesktop\wsldesktop.exe"),
        &roots
    ));
    assert!(is_path_under_program_files(
        Path::new(r"c:\program files\wsldesktop\wsldesktop.exe"),
        &roots
    ));
    assert!(!is_path_under_program_files(
        Path::new(r"C:\Program Files2\WSLDesktop\wsldesktop.exe"),
        &roots
    ));
    assert!(!is_path_under_program_files(
        Path::new(r"C:\Users\alice\AppData\Local\Programs\WSLDesktop\wsldesktop.exe"),
        &roots
    ));

    let root = std::env::temp_dir().join(format!(
        "wsldesktop-sha256-cache-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let sample = root.join("setup.exe");
    std::fs::write(&sample, b"hello update").unwrap();
    let expected = "ed70ed98d448ff57ee2b137e52bfcc54729095de8dd049f8432c1bbc06581687";
    assert!(file_matches_sha256(&sample, expected));
    assert!(!file_matches_sha256(&sample, &"0".repeat(64)));
    assert!(!file_matches_sha256(&root.join("missing.exe"), expected));
    let empty = root.join("empty.exe");
    std::fs::write(&empty, b"").unwrap();
    assert!(!file_matches_sha256(
        &empty,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    ));
    let _ = std::fs::remove_dir_all(&root);
}
