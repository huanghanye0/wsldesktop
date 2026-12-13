use std::collections::{BTreeMap, BTreeSet};
use wsldesktop_ui::{tr, tr_count};

#[test]
fn every_translation_has_matching_nonempty_locales_and_placeholders() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    assert_eq!(files.len(), 11);
    let mut keys = BTreeSet::new();
    for path in files {
        let table: BTreeMap<String, serde_yaml::Value> =
            serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(table["_version"].as_u64(), Some(2));
        for (key, value) in table.into_iter().filter(|(key, _)| key != "_version") {
            assert!(keys.insert(key.clone()), "Duplicate key: {key}");
            let locales = value.as_mapping().unwrap();
            let tags: BTreeSet<_> = locales.keys().map(|key| key.as_str().unwrap()).collect();
            assert_eq!(tags, BTreeSet::from(["en", "zh-CN"]), "{key}");
            let en = locales["en"].as_str().unwrap();
            let zh = locales["zh-CN"].as_str().unwrap();
            assert_eq!(tr!(key.as_str(), locale = "en"), en, "{key}");
            assert_eq!(tr!(key.as_str(), locale = "zh-CN"), zh, "{key}");
            for text in [en, zh] {
                assert!(!text.trim().is_empty(), "{key}");
                assert!(!text.contains("..."), "ASCII ellipsis: {key}");
            }
            assert!(
                !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                "CJK English text: {key}"
            );
            for banned in [
                "绿色版",
                "免安装版",
                "幽灵发行版",
                "宿主机卷",
                "后台常驻任务",
                "Account Setting",
                "Sure",
            ] {
                assert!(
                    !en.contains(banned) && !zh.contains(banned),
                    "Forbidden term: {key}"
                );
            }
            assert_eq!(placeholders(en), placeholders(zh), "{key}");
        }
    }
    assert_eq!(tr!("wslc.guest_volume", locale = "zh-CN"), "会话卷");
    assert_eq!(
        tr!("tasks.kind.disk_compaction", locale = "zh-CN"),
        "磁盘压缩"
    );
}

fn placeholders(text: &str) -> BTreeSet<&str> {
    text.split("%{")
        .skip(1)
        .map(|part| part.split_once('}').unwrap().0)
        .collect()
}

#[test]
fn translations_are_available_across_crates_and_counts_follow_the_locale() {
    wsldesktop_ui::i18n::init();
    wsldesktop_ui::i18n::init();
    assert_eq!(
        gpui_kit::component::_rust_i18n_translate("en", "Input.placeholder"),
        "Enter text"
    );
    assert_eq!(
        gpui_kit::component::_rust_i18n_translate("zh-CN", "Input.placeholder"),
        "输入文本"
    );
    assert_eq!(tr!("shell.overview", locale = "en"), "Overview");
    assert_eq!(tr!("shell.overview", locale = "zh-CN"), "总览");
    assert_eq!(
        tr_count!("tasks.active_count", 1, locale = "en"),
        "1 active task"
    );
    assert_eq!(
        tr_count!("tasks.active_count", 2, locale = "en"),
        "2 active tasks"
    );
    assert_eq!(
        tr_count!("tasks.active_count", 2, locale = "zh-CN"),
        "2 个活跃任务"
    );
}

#[test]
fn canonical_domain_terms_match_the_v1_glossary() {
    for (key, en, zh) in [
        ("glossary.wsl_distro", "WSL distro", "WSL 发行版"),
        (
            "glossary.default_install_location",
            "Default install location",
            "默认安装位置",
        ),
        (
            "glossary.distro_migration",
            "Distro migration",
            "发行版迁移",
        ),
        ("glossary.managed_distro", "Managed distro", "托管发行版"),
        ("glossary.orphaned_distro", "Orphaned distro", "孤立发行版"),
        ("glossary.disk_compaction", "Disk compaction", "磁盘压缩"),
        (
            "glossary.migration_transaction",
            "Migration transaction",
            "迁移事务",
        ),
        ("glossary.wslc_container", "WSLC container", "WSLC 容器"),
        ("glossary.wslc_image", "WSLC image", "WSLC 镜像"),
        ("glossary.wslc_session", "WSLC session", "WSLC 会话"),
        ("glossary.guest_volume", "Guest volume", "会话卷"),
        ("glossary.vhd_volume", "VHD volume", "VHD 卷"),
        (
            "glossary.app_autostart",
            "Launch app at sign-in",
            "开机自启应用",
        ),
        (
            "glossary.workload_autostart",
            "Auto-start workloads",
            "开机自启工作负载",
        ),
        ("glossary.portable_mode", "Portable mode", "便携模式"),
    ] {
        assert_eq!(tr!(key, locale = "en"), en);
        assert_eq!(tr!(key, locale = "zh-CN"), zh);
    }
    for (label, term) in [
        ("wsl_install.root", "glossary.default_install_location"),
        ("tasks.kind.distro_migration", "glossary.distro_migration"),
        ("tasks.kind.disk_compaction", "glossary.disk_compaction"),
        ("wslc.guest_volume", "glossary.guest_volume"),
        ("wslc.vhd_volume", "glossary.vhd_volume"),
        ("desktop.workloads", "glossary.workload_autostart"),
    ] {
        for locale in ["en", "zh-CN"] {
            assert_eq!(tr!(label, locale = locale), tr!(term, locale = locale));
        }
    }
    assert!(tr!("wsl.managed", locale = "zh-CN").starts_with("托管发行版"));
}

#[test]
fn presentation_literals_are_only_technical_identifiers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut directories = vec![root.join("src"), root.join("../wsldesktop-app/src")];
    let allowed = [
        "WSLDesktop",
        "Ctrl+K",
        "F5",
        ".wslconfig",
        "settings.yaml",
        "Docker Hub",
        "ghcr.io",
        "…",
    ];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                for (ix, line) in source.lines().enumerate() {
                    for prefix in [
                        ".child(\"",
                        ".label(\"",
                        ".title(\"",
                        ".placeholder(\"",
                        ".tooltip(\"",
                        ".accessibility_label(\"",
                        ".aria_label(\"",
                        ".push_notification(\"",
                    ] {
                        let mut remaining = line;
                        while let Some((_, literal)) = remaining.split_once(prefix) {
                            let (value, rest) = literal.split_once('"').unwrap();
                            assert!(
                                allowed.contains(&value),
                                "Hardcoded presentation {:?}:{}: {value}",
                                path,
                                ix + 1
                            );
                            remaining = rest;
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn storage_and_absolute_time_follow_the_specification_formats() {
    for (value, expected) in [
        (1023, "1023 B"),
        (1024, "1.0 KiB"),
        (1024 * 1024, "1.0 MiB"),
        (1024 * 1024 * 1024, "1.0 GiB"),
        (1024 * 1024 * 1024 * 1024, "1.0 TiB"),
    ] {
        assert_eq!(wsldesktop_ui::task::bytes(value), expected);
    }
    let timestamp = wsldesktop_ui::task::timestamp(1_700_000_000_000);
    assert_eq!(timestamp.len(), 19, "unexpected timestamp: {timestamp}");
    assert!(
        timestamp.starts_with("2023-11-14 ") || timestamp.starts_with("2023-11-15 "),
        "millisecond epoch timestamp should format in 2023, got: {timestamp}"
    );
    assert_eq!(&timestamp[4..5], "-");
    assert_eq!(&timestamp[7..8], "-");
    assert_eq!(&timestamp[10..11], " ");
    assert_eq!(&timestamp[13..14], ":");
    assert_eq!(&timestamp[16..17], ":");
    assert!(
        timestamp
            .bytes()
            .enumerate()
            .all(|(ix, byte)| matches!(ix, 4 | 7 | 10 | 13 | 16) || byte.is_ascii_digit())
    );
}
