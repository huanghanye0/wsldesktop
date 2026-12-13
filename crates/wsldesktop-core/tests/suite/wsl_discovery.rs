use std::collections::BTreeMap;

use wsldesktop_core::{
    migration::WslVersion,
    ports::{DistroState, RegistryDistro, WslEnvironment},
    wsl::{
        DiskObservation, WslCapabilities, classify_environment, merge_discovery, parse_list,
        parse_status, parse_version,
    },
};

use super::common::caps;

#[test]
fn all_multilingual_wsl_and_lxss_fixtures_match_their_domain_contracts() {
    let diagnostics: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../fixtures/wsl/diagnostics.json")).unwrap();
    for c in diagnostics {
        let expected: WslEnvironment = serde_json::from_value(c["environment"].clone()).unwrap();
        assert_eq!(
            classify_environment(
                c["exit_code"].as_i64().unwrap() as i32,
                c["text"].as_str().unwrap(),
                c["registry_count"].as_u64().unwrap() as usize,
            ),
            expected
        );
    }
    let versions: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../fixtures/wsl/versions.json")).unwrap();
    for c in versions {
        assert_eq!(
            parse_version(c["version"].as_str().unwrap()).as_deref(),
            Some("3.0.5.0")
        );
        assert_eq!(
            parse_status(c["status"].as_str().unwrap()).default_version(),
            Some(WslVersion::Wsl2)
        );
    }
    let entries: Vec<RegistryDistro> =
        serde_json::from_str(include_str!("../../fixtures/lxss/registry.json")).unwrap();
    let rows = merge_discovery(
        parse_list(include_str!("../../fixtures/wsl/list-utf8.txt")).unwrap(),
        &entries,
        &BTreeMap::new(),
    );
    let debian = rows.iter().find(|r| r.name == "Debian Work").unwrap();
    assert_eq!(
        (
            debian.flavor.as_deref(),
            debian.os_version.as_deref(),
            debian.flags
        ),
        (Some("debian"), Some("13"), 15)
    );
    assert_eq!(rows.last().unwrap().name, "docker-desktop");
}

#[test]
fn registry_flags_paths_and_missing_files_are_authoritative() {
    let mut entry = RegistryDistro::new("{1}", "Debian Work", r"\\?\D:\WSL\Debian");
    entry.flags = 0xf;
    entry.default_uid = 1000;
    entry.is_default = true;
    entry.vhd_file_name = Some("custom.vhdx".into());
    let rows = merge_discovery(
        parse_list("NAME STATE VERSION\nDebian Work Stopped 1").unwrap(),
        &[entry],
        &BTreeMap::new(),
    );
    assert_eq!(
        (rows[0].version, rows[0].default_uid),
        (WslVersion::Wsl2, 1000)
    );
    assert_eq!(
        rows[0].disk_path.as_ref().unwrap().to_string_lossy(),
        r"\\?\D:\WSL\Debian\custom.vhdx"
    );

    let mut missing = DiskObservation::default();
    missing.path_exists = Some(false);
    let rows = merge_discovery(
        vec![],
        &[RegistryDistro::new(
            "{2}",
            "rancher-desktop",
            r"D:\WSL\Rancher",
        )],
        &BTreeMap::from([("{2}".into(), missing)]),
    );
    assert!(rows[0].is_managed && rows[0].is_orphaned && rows[0].state == DistroState::Unknown);
}

#[test]
fn localized_diagnostics_distinguish_empty_missing_and_failed_service() {
    for text in [
        "Windows Subsystem for Linux has no installed distributions.",
        "适用于 Linux 的 Windows 子系统没有已安装的分发。",
        "Linux 用 Windows サブシステムには、インストールされたディストリビューションがありません。",
    ] {
        assert_eq!(classify_environment(-1, text, 0), WslEnvironment::Ready);
        assert_eq!(
            classify_environment(-1, text, 1),
            WslEnvironment::ServiceUnavailable
        );
    }
    assert_eq!(
        classify_environment(-1, "Error: Wsl/Service/0x80080005", 0),
        WslEnvironment::ServiceUnavailable
    );
    assert_eq!(
        classify_environment(-1, "WSL_E_WSL_OPTIONAL_COMPONENT_REQUIRED", 0),
        WslEnvironment::NotInstalled
    );
}

#[test]
fn localized_version_and_status_do_not_mistake_the_kernel_for_wsl() {
    for label in ["WSL version", "WSL 版本", "WSL バージョン"] {
        assert_eq!(
            parse_version(&format!("{label}: 3.0.5.0\nKernel version: 6.6.87.2")),
            Some("3.0.5.0".into())
        );
    }
    assert_eq!(
        parse_status("默认分发: Debian\n默认版本: 2\n").default_version(),
        Some(WslVersion::Wsl2)
    );
    assert!(parse_version("Kernel version: 6.6.87.2").is_none());
}

#[test]
fn capabilities_use_the_specified_thresholds_and_fail_closed_for_inbox() {
    assert!(!WslCapabilities::from_version(None).has_vhd_export());
    assert!(!caps("2.4.3.0").has_install_location() && caps("2.4.4.0").has_install_location());
    assert!(!caps("2.7.11").has_native_move() && caps("2.7.12").has_native_move());
    assert!(!caps("2.9.7").has_native_compact() && caps("2.9.8").has_native_compact());
}

#[test]
fn verbose_listing_preserves_names_and_all_seven_states() {
    let rows = parse_list(concat!(
        "  NAME                  STATE           VERSION\r\n",
        "* Debian Work           Running         2\r\n",
        "  Ubuntu                Stopped         1\r\n",
        "  Install               Installing      2\r\n",
        "  Remove                Uninstalling    2\r\n",
        "  Convert               Converting      2\r\n",
        "  Export                Exporting       2\r\n",
        "  Compact               Compacting      2\r\n",
    ))
    .unwrap();
    assert!(rows[0].name == "Debian Work" && rows[0].is_default);
    assert_eq!(
        rows.iter().map(|r| r.state).collect::<Vec<_>>(),
        vec![
            DistroState::Running,
            DistroState::Stopped,
            DistroState::Installing,
            DistroState::Uninstalling,
            DistroState::Converting,
            DistroState::Exporting,
            DistroState::Compacting
        ]
    );
}
