use serde_json::json;
use wsldesktop_core::{
    diagnostic::LocalPrivacy,
    diagnostic_bundle::{BUNDLE_LIMIT_BYTES, DiagnosticArchive, DiagnosticBundle},
};

use super::common::assert_absent;

fn finish(bundle: DiagnosticBundle) -> DiagnosticArchive {
    bundle.finish(json!({"schema_version": 1})).unwrap()
}

#[test]
fn legacy_debug_command_payloads_are_omitted_from_archived_logs() {
    let mut bundle = DiagnosticBundle::new(LocalPrivacy::default(), false);
    for name in ["logs/app-old.log", "logs/crash-old.log"] {
        bundle.add_text(
            name,
            "host event retained\nCommand completed context=DiagnosticContext { args: [\"logs\"], stdout: \"private-application-log\", stderr: \"private-guest-config\" }\nnext host event\n",
        ).unwrap();
    }
    let archive = finish(bundle);
    for entry in archive.entries().iter().skip(1) {
        let text = String::from_utf8_lossy(entry.bytes());
        assert_absent(&text, &["private-application-log", "private-guest-config"]);
        assert!(text.contains("host event retained") && text.contains("next host event"));
    }
}

#[test]
fn yaml_non_string_credential_aliases_are_redacted() {
    for value in ["123456", "1.25", "true"] {
        let mut bundle = DiagnosticBundle::new(LocalPrivacy::default(), false);
        bundle
            .add_text(
                "configs/settings.yaml",
                &format!("token: &credential {value}\nalias: *credential\n"),
            )
            .unwrap();
        let archive = finish(bundle);
        let doc = yaml_rust2::YamlLoader::load_from_str(
            std::str::from_utf8(archive.entries()[1].bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(doc[0]["alias"].as_str(), Some("<REDACTED>"));
    }
}

#[test]
fn yaml_block_scalars_and_aliases_are_redacted_as_complete_values() {
    let mut bundle = DiagnosticBundle::new(LocalPrivacy::new("alice", "pc", "sid"), true);
    bundle.add_text(
        "configs/settings.yaml",
        "registry:\n  password: &credential |\n    first-private-line\n    second-private-line\n  token: *credential\n  alias: *credential\n  secret: >\n    another-private-line\n  path: C:\\Users\\alice\\disk.vhdx\n",
    ).unwrap();
    let archive = finish(bundle);
    let text = String::from_utf8_lossy(archive.entries()[1].bytes());
    assert_absent(
        &text,
        &[
            "first-private-line",
            "second-private-line",
            "another-private-line",
            "alice",
        ],
    );
    assert!(text.contains("<REDACTED>") && text.contains("<USER>"));
    assert!(yaml_rust2::YamlLoader::load_from_str(&text).is_ok());
    assert!(
        DiagnosticBundle::new(LocalPrivacy::default(), true)
            .add_text("configs/settings.yaml", "secret: [invalid\n")
            .is_err()
    );
}

#[test]
fn archive_json_stays_valid_and_credentials_never_leave_the_boundary() {
    let mut bundle = DiagnosticBundle::new(LocalPrivacy::new("alex", "alex", "S-1-5-21-123"), true);
    bundle
        .add_json(
            "configs/settings.json",
            json!({
                "username": "alex", "host": "alex", "sid": "S-1-5-21-123",
                "path": "C:\\Users\\alex\\disk.vhdx",
                "password": "a secret with spaces", "nested": {"api_key": "another-secret"},
                "message": "Authorization: Bearer hidden-token"
            }),
        )
        .unwrap();
    let archive = finish(bundle);
    let data = archive
        .entries()
        .iter()
        .find(|e| e.name() == "configs/settings.json")
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(data.bytes()).unwrap();
    assert_eq!(
        (
            &value["username"],
            &value["host"],
            &value["password"],
            &value["nested"]["api_key"],
            &value["path"]
        ),
        (
            &json!("<USER>"),
            &json!("<HOST>"),
            &json!("<REDACTED>"),
            &json!("<REDACTED>"),
            &json!("C:\\Users\\<USER>\\disk.vhdx")
        )
    );
    assert_absent(
        std::str::from_utf8(data.bytes()).unwrap(),
        &["alex", "S-1-5-21-123", "hidden-token", "another-secret"],
    );
}

#[test]
fn exceeding_the_budget_discards_old_log_heads_after_redaction() {
    let mut bundle = DiagnosticBundle::new(LocalPrivacy::default(), false);
    let recent = "recent\n".repeat(2 * 1024 * 1024);
    let old = format!(
        "password=never-export-this\n{}",
        "旧\n".repeat(3 * 1024 * 1024)
    );
    bundle.add_text("logs/app-recent.log", &recent).unwrap();
    bundle.add_text("logs/app-old.log", &old).unwrap();
    let archive = finish(bundle);
    assert!(archive.uncompressed_bytes() <= BUNDLE_LIMIT_BYTES);
    let summary: serde_json::Value = serde_json::from_slice(archive.entries()[0].bytes()).unwrap();
    assert_eq!(summary["truncated_logs"][0]["file"], "logs/app-old.log");
    assert_eq!(archive.entries()[1].bytes(), recent.as_bytes());
    let truncated = archive.entries()[2].bytes();
    assert!(truncated.len() < old.len() && std::str::from_utf8(truncated).is_ok());
    assert!(!String::from_utf8_lossy(truncated).contains("never-export-this"));
    let mut invalid = DiagnosticBundle::new(LocalPrivacy::default(), false);
    assert!(
        invalid
            .add_text("configs/wsl.conf", "guest-secret")
            .is_err()
    );
    assert!(invalid.add_text("logs/../app-test.log", "escape").is_err());
}
