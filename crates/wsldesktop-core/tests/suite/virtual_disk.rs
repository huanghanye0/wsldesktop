use std::io::{self, Cursor, Read, Seek, SeekFrom};

use proptest::prelude::*;
use wsldesktop_core::virtual_disk::{DiskAllocation, VirtualDiskInfo, parse_virtual_disk};

fn vhdx_fixture() -> Vec<u8> {
    decode_fixture(include_str!("../../fixtures/vhdx/dynamic.json"))
}

fn logged_fixture() -> Vec<u8> {
    decode_fixture(include_str!("../../fixtures/vhdx/logged.json"))
}

fn decode_fixture(text: &str) -> Vec<u8> {
    let fixture: serde_json::Value = serde_json::from_str(text).unwrap();
    let mut bytes = vec![0; fixture["length"].as_u64().unwrap() as usize];
    for segment in fixture["segments"].as_array().unwrap() {
        let offset = segment["offset"].as_u64().unwrap() as usize;
        let hex = segment["hex"].as_str().unwrap();
        for ix in 0..hex.len() / 2 {
            bytes[offset + ix] = u8::from_str_radix(&hex[ix * 2..ix * 2 + 2], 16).unwrap();
        }
    }
    bytes
}

fn parse(bytes: impl AsRef<[u8]>) -> io::Result<VirtualDiskInfo> {
    parse_virtual_disk(&mut Cursor::new(bytes))
}

fn assert_replay_capacity(fixture: &str, expected: u64) {
    let bytes = decode_fixture(fixture);
    let original = bytes.clone();
    let mut reader = Cursor::new(bytes);
    assert_eq!(
        parse_virtual_disk(&mut reader).unwrap().capacity_bytes(),
        expected
    );
    assert_eq!(reader.into_inner(), original);
}

struct ChangingDisk {
    reader: Cursor<Vec<u8>>,
    change_offset: usize,
    changed: bool,
}

impl Read for ChangingDisk {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.reader.position();
        let n = self.reader.read(buf)?;
        if pos == 1_048_576 && !self.changed {
            self.reader.get_mut()[self.change_offset] ^= 1;
            self.changed = true;
        }
        Ok(n)
    }
}

impl Seek for ChangingDisk {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.reader.seek(pos)
    }
}

#[test]
fn running_vhdx_replays_the_active_log_in_memory_without_modifying_the_disk() {
    for fixture in [
        include_str!("../../fixtures/vhdx/logged.json"),
        include_str!("../../fixtures/vhdx/logged-wrap.json"),
    ] {
        assert_replay_capacity(fixture, 2_199_023_255_552);
    }
}

#[test]
fn concurrent_header_or_log_updates_never_publish_a_mixed_snapshot() {
    for (bytes, change_offset) in [
        (vhdx_fixture(), 131_072 + 8),
        (logged_fixture(), 3_145_728 + 16),
    ] {
        let mut reader = ChangingDisk {
            reader: Cursor::new(bytes),
            change_offset,
            changed: false,
        };
        assert_eq!(
            parse_virtual_disk(&mut reader).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn malformed_or_empty_active_logs_fail_safely() {
    let mut bytes = logged_fixture();
    bytes[3_145_728 + 4_104] ^= 1;
    assert!(parse(bytes).is_err());
}

#[test]
fn replay_recovers_region_tables_logical_file_extension_and_stale_entries() {
    for (fixture, cap) in [
        (
            include_str!("../../fixtures/vhdx/logged-region.json"),
            1_099_511_627_776,
        ),
        (
            include_str!("../../fixtures/vhdx/logged-extension.json"),
            1_099_511_627_776,
        ),
        (
            include_str!("../../fixtures/vhdx/logged-stale.json"),
            2_199_023_255_552,
        ),
    ] {
        assert_replay_capacity(fixture, cap);
    }
}

#[test]
fn an_invalid_high_sequence_entry_cannot_replace_the_complete_active_sequence() {
    let bytes = decode_fixture(include_str!("../../fixtures/vhdx/logged-extra-sector.json"));
    assert_eq!(parse(bytes).unwrap().capacity_bytes(), 2_199_023_255_552);
}

#[test]
fn vhdx_redundant_headers_and_region_tables_recover_one_corrupt_copy() {
    let mut bytes = vhdx_fixture();
    bytes[65536] = 0;
    bytes[196608] = 0;
    let info = parse(bytes).unwrap();
    assert_eq!(
        (info.capacity_bytes(), info.allocation()),
        (1_099_511_627_776, DiskAllocation::Dynamic)
    );
}

#[test]
fn vhd_footer_reports_big_endian_capacity_and_allocation() {
    let info = parse(include_bytes!("../../fixtures/vhdx/fixed.vhd")).unwrap();
    assert_eq!(
        (info.capacity_bytes(), info.allocation()),
        (1_073_741_824, DiskAllocation::Fixed)
    );
}

#[test]
fn vhdx_reports_fixed_allocation_and_rejects_dirty_or_ambiguous_headers() {
    let mut bytes = vhdx_fixture();
    bytes[1_114_112 + 4] = 1;
    assert_eq!(parse(&bytes).unwrap().allocation(), DiskAllocation::Fixed);
    bytes[65536] = 0;
    bytes[131072] = 0;
    assert!(parse(bytes).is_err());
}

#[test]
fn vhd_checksums_and_unknown_required_metadata_fail_safely() {
    let mut vhd = include_bytes!("../../fixtures/vhdx/fixed.vhd").to_vec();
    vhd[48] ^= 1;
    assert!(parse(vhd).is_err());
    let mut vhdx = vhdx_fixture();
    vhdx[1_048_576 + 32] = 0;
    assert!(parse(vhdx).is_err());
}

proptest! {
    #[test]
    fn active_log_descriptor_counts_tails_and_ranges_never_panic(
        offset in any::<u64>(),
        count in any::<u32>(),
        tail in any::<u32>(),
    ) {
        let mut bytes = logged_fixture();
        let entry = &mut bytes[3_145_728..3_153_920];
        entry[80..88].copy_from_slice(&offset.to_le_bytes());
        entry[24..28].copy_from_slice(&count.to_le_bytes());
        entry[12..16].copy_from_slice(&tail.to_le_bytes());
        entry[4..8].fill(0);
        let mut crc = u32::MAX;
        for &byte in entry.iter() {
            crc ^= u32::from(byte);
            for _ in 0..8 { crc = (crc >> 1) ^ if crc & 1 != 0 { 0x82f6_3b78 } else { 0 }; }
        }
        entry[4..8].copy_from_slice(&(!crc).to_le_bytes());
        let result = parse(bytes);
        if !(1_048_576..=4_190_208).contains(&offset) && !(196_608..=323_584).contains(&offset)
            || count > 254 || tail >= 1_048_576 || !tail.is_multiple_of(4096)
        {
            prop_assert!(result.is_err());
        }
    }

    #[test]
    fn malformed_metadata_tables_never_panic(
        count in any::<u16>(),
        entries in prop::collection::vec(any::<u8>(), 65_504..=65_504),
    ) {
        let mut bytes = vhdx_fixture();
        bytes[1_048_586..1_048_588].copy_from_slice(&count.to_le_bytes());
        bytes[1_048_608..1_114_112].copy_from_slice(&entries);
        prop_assert!(parse(bytes).is_err());
    }

    #[test]
    fn arbitrary_binary_headers_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..70_000)) {
        let _ = parse(bytes);
    }

    #[test]
    fn truncated_vhdx_never_reports_capacity(length in 0usize..4_194_304) {
        let mut bytes = vhdx_fixture();
        bytes.truncate(length);
        prop_assert!(parse(bytes).is_err());
    }

    #[test]
    fn metadata_offset_and_length_overflow_never_panic(offset in any::<u32>(), length in any::<u32>()) {
        let mut bytes = vhdx_fixture();
        bytes[1_048_624..1_048_628].copy_from_slice(&offset.to_le_bytes());
        bytes[1_048_628..1_048_632].copy_from_slice(&length.to_le_bytes());
        prop_assert!(parse(bytes).is_err());
    }
}
