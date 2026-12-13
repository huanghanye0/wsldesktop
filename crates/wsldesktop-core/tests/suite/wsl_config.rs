use std::path::{Path, PathBuf};

use proptest::prelude::*;
use wsldesktop_core::wsl_config::WslConfigDocument;

use super::common::{encode_text, utf16le_bom};

fn doc(bytes: &[u8]) -> WslConfigDocument {
    WslConfigDocument::from_bytes(bytes.to_vec()).unwrap()
}

proptest! {
    #[test]
    fn install_location_patch_preserves_generated_comments_unknown_keys_and_encoding(
        note in "[a-zA-Z0-9 #中_]{0,64}",
        component in "[A-Za-z0-9_-]{1,24}",
        whitespace in "[ \\t]{0,5}",
        crlf in any::<bool>(),
        encoding in 0u8..3,
    ) {
        let nl = if crlf { "\r\n" } else { "\n" };
        let prefix = format!("# {note}{nl}[general]{nl}custom-key{whitespace}=42{nl}{whitespace}distributionInstallPath{whitespace}={whitespace}");
        let suffix = format!("{whitespace}# retained {note}{nl}[wsl2]{nl}memory=8GB{nl}");
        let bytes = encode_text(&format!("{prefix}\"D:\\\\Old\"{suffix}"), encoding);
        let document = doc(&bytes);
        let location = PathBuf::from(format!(r"E:\WSL#{component}"));
        let patched = document.with_install_location(&location).unwrap();
        let round_trip = doc(&patched);
        prop_assert_eq!(round_trip.install_location().unwrap(), Some(location.clone()));
        prop_assert_eq!(round_trip.with_install_location(&location).unwrap(), patched.clone());
        prop_assert_eq!(document.bytes(), bytes.as_slice());
        prop_assert!(patched.starts_with(&encode_text(&prefix, encoding)));
        let suffix_bytes = if encoding == 2 {
            suffix.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()
        } else {
            suffix.as_bytes().to_vec()
        };
        prop_assert!(patched.ends_with(&suffix_bytes));
    }
}

#[test]
fn default_install_location_round_trips_escaped_paths_without_changing_other_bytes() {
    let orig = b"\xef\xbb\xbf# keep this\r\n[general]\r\n  distributionInstallPath = \"D:\\\\Old Data\"  # keep path note\r\ncustom = 42\r\n[wsl2]\r\nmemory=8GB\r\n";
    let d = doc(orig);
    assert_eq!(
        d.install_location().unwrap().as_deref(),
        Some(Path::new(r"D:\Old Data"))
    );
    assert_eq!(
        d.with_install_location(Path::new(r"E:\WSL#Data")).unwrap(),
        b"\xef\xbb\xbf# keep this\r\n[general]\r\n  distributionInstallPath = \"E:\\\\WSL#Data\"  # keep path note\r\ncustom = 42\r\n[wsl2]\r\nmemory=8GB\r\n"
    );
    assert_eq!(d.bytes(), orig);
}

#[test]
fn default_install_location_can_be_added_to_new_and_existing_general_sections() {
    let empty = doc(b"");
    assert_eq!(empty.install_location().unwrap(), None);
    assert_eq!(
        empty.with_install_location(Path::new(r"E:\WSL")).unwrap(),
        b"[general]\r\ndistributionInstallPath = \"E:\\\\WSL\"\r\n"
    );
    let existing = doc(b"# note\n[general]\ncustom=1\n\n[wsl2]\nmemory=8GB");
    assert_eq!(
        existing.with_install_location(Path::new(r"E:\WSL")).unwrap(),
        b"# note\n[general]\ndistributionInstallPath = \"E:\\\\WSL\"\ncustom=1\n\n[wsl2]\nmemory=8GB"
    );
}

#[test]
fn default_install_location_preserves_utf16_le_encoding_and_unicode_comments() {
    let bytes = utf16le_bom("# 用户配置\r\n[general]\r\ndistributionInstallPath=\"D:\\\\Old\"\r\n");
    let expected =
        utf16le_bom("# 用户配置\r\n[general]\r\ndistributionInstallPath=\"E:\\\\WSL\"\r\n");
    let d = doc(&bytes);
    assert_eq!(
        d.with_install_location(Path::new(r"E:\WSL")).unwrap(),
        expected
    );
    assert_eq!(d.bytes(), bytes);
}

#[test]
fn configuration_fingerprint_covers_exact_original_bytes() {
    assert_eq!(
        doc(b"hello world").fingerprint(),
        [
            0xb9, 0x4d, 0x27, 0xb9, 0x93, 0x4d, 0x3e, 0x08, 0xa5, 0x2e, 0x52, 0xd7, 0xda, 0x7d,
            0xab, 0xfa, 0xc4, 0x84, 0xef, 0xe3, 0x7a, 0x53, 0x80, 0xee, 0x90, 0x88, 0xf7, 0xac,
            0xe2, 0xef, 0xcd, 0xe9
        ]
    );
}

#[test]
fn install_location_continuations_duplicate_keys_and_relative_repairs_work_losslessly() {
    let d = doc(b"[general]\r\ndistributionInstallPath=\"D:\\\\Data\\\r\nFolder\" # keep\r\ndistributionInstallPath=\"E:\\\\Ignored\"\r\n");
    assert_eq!(
        d.install_location().unwrap().as_deref(),
        Some(Path::new(r"D:\DataFolder"))
    );
    assert_eq!(
        d.with_install_location(Path::new(r"F:\WSL")).unwrap(),
        b"[general]\r\ndistributionInstallPath=\"F:\\\\WSL\" # keep\r\ndistributionInstallPath=\"E:\\\\Ignored\"\r\n"
    );
    let broken = doc(b"[general]\ndistributionInstallPath = relative # keep\ncustom = 42\n");
    assert!(broken.install_location().is_err());
    assert_eq!(
        broken.with_install_location(Path::new(r"D:\WSL")).unwrap(),
        b"[general]\ndistributionInstallPath = \"D:\\\\WSL\" # keep\ncustom = 42\n"
    );
}

#[test]
fn install_root_rejects_guest_aliases_traversals_devices_and_alternate_streams() {
    let d = doc(b"");
    for path in [
        r"\\wsl.localhost\Ubuntu",
        r"\\?\UNC\wsl.localhost\Ubuntu",
        r"D:\..\WSL",
        r"D:\WSL.\Ubuntu",
        r"relative\WSL",
        r"D:\WSL:stream\Ubuntu",
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\WSL",
        r"\\.\PhysicalDrive0",
    ] {
        assert!(d.with_install_location(Path::new(path)).is_err(), "{path}");
    }
    assert!(d.with_install_location(Path::new(r"\\?\D:\WSL")).is_ok());
}
