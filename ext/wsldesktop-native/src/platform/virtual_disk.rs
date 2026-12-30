//! Fast native VHD and VHDX header/metadata inspection without full-disk scans.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Parsed virtual disk metadata returned by [`inspect_virtual_disk`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VirtualDiskInfo {
    /// Virtual disk capacity in bytes.
    pub capacity_bytes: Option<u64>,
    /// Disk allocation mode: `"fixed"`, `"dynamic"`, `"differencing"`, or `"unknown"`.
    pub allocation: String,
    /// Estimated logical allocated bytes derived from BAT/metadata when available.
    pub logical_bytes: Option<u64>,
    /// Physical bytes allocated on the host filesystem.
    pub allocated_bytes: Option<u64>,
    /// Whether the NTFS sparse attribute is set on the host file.
    pub is_sparse: bool,
    /// Whether the disk uses fixed allocation.
    pub is_fixed: bool,
}

const VHDX_SIGNATURE: &[u8; 8] = b"vhdxfile";
const VHDX_HEADER_SIG: &[u8; 4] = b"head";
const VHDX_REGION_SIG: &[u8; 4] = b"regi";
const VHDX_META_SIG: &[u8; 8] = b"metadata";
const VHD_FOOTER_SIG: &[u8; 8] = b"conectix";

// Region Table GUIDs (little-endian bytes).
const GUID_METADATA_REGION: [u8; 16] = [
    0x06, 0xA2, 0x7C, 0x8B, 0x90, 0x47, 0x9A, 0x4B, 0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88, 0x6E,
];
const GUID_BAT_REGION: [u8; 16] = [
    0x66, 0x77, 0xC2, 0x2D, 0x23, 0xF6, 0x00, 0x42, 0x9D, 0x64, 0x11, 0x5E, 0x9B, 0xFD, 0x4A, 0x08,
];

// Metadata Item GUIDs (little-endian bytes).
const GUID_FILE_PARAMS: [u8; 16] = [
    0x37, 0x67, 0xA1, 0xCA, 0x36, 0xFA, 0x43, 0x4D, 0xB3, 0xB6, 0x33, 0xF0, 0xAA, 0x44, 0xE7, 0x6B,
];
const GUID_VIRTUAL_DISK_SIZE: [u8; 16] = [
    0x24, 0x42, 0xA5, 0x2F, 0x1B, 0xCD, 0x76, 0x48, 0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4, 0xB8,
];

const CRC32C_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let poly: u32 = 0x82F6_3B78;
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            c = if (c & 1) != 0 {
                poly ^ (c >> 1)
            } else {
                c >> 1
            };
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// Computes Castagnoli CRC32C (used by VHDX headers and region tables).
pub fn crc32c(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc = CRC32C_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Validates a VHDX 4 KiB header buffer checksum and returns its sequence number.
fn parse_vhdx_header_seq(buf: &[u8]) -> Option<u64> {
    if buf.len() < 4096 || &buf[0..4] != VHDX_HEADER_SIG {
        return None;
    }
    let stored = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    // Checksum field (bytes 4..8) is treated as zero during CRC32C computation.
    let mut crc = !0u32;
    for &b in &buf[0..4] {
        crc = CRC32C_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    for _ in 0..4 {
        crc = CRC32C_TABLE[(crc & 0xFF) as usize] ^ (crc >> 8);
    }
    for &b in &buf[8..4096] {
        crc = CRC32C_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    if (!crc) != stored {
        return None;
    }
    Some(u64::from_le_bytes(buf[8..16].try_into().ok()?))
}

/// Parses a VHDX file from a positioned reader without scanning data blocks.
pub fn parse_vhdx<R: Read + Seek>(reader: &mut R) -> Result<VirtualDiskInfo, String> {
    let mut id_buf = [0u8; 8];
    reader
        .seek(SeekFrom::Start(0))
        .and_then(|_| reader.read_exact(&mut id_buf))
        .map_err(|e| format!("failed to read VHDX identifier: {e}"))?;
    if &id_buf != VHDX_SIGNATURE {
        return Err("invalid VHDX signature".to_owned());
    }

    // Read both 4 KiB headers (64 KiB and 128 KiB offsets) in separate seeks.
    let mut h1 = [0u8; 4096];
    let mut h2 = [0u8; 4096];
    let seq1 = reader
        .seek(SeekFrom::Start(64 * 1024))
        .and_then(|_| reader.read_exact(&mut h1))
        .ok()
        .and_then(|_| parse_vhdx_header_seq(&h1));
    let seq2 = reader
        .seek(SeekFrom::Start(128 * 1024))
        .and_then(|_| reader.read_exact(&mut h2))
        .ok()
        .and_then(|_| parse_vhdx_header_seq(&h2));
    if seq1.is_none() && seq2.is_none() {
        return Err("no valid VHDX header found".to_owned());
    }

    // Read region table header at 192 KiB.
    let mut reg_buf = [0u8; 4096];
    reader
        .seek(SeekFrom::Start(192 * 1024))
        .and_then(|_| reader.read_exact(&mut reg_buf))
        .map_err(|e| format!("failed to read VHDX region table: {e}"))?;
    if &reg_buf[0..4] != VHDX_REGION_SIG {
        return Err("invalid VHDX region table signature".to_owned());
    }
    let entry_count = u32::from_le_bytes(reg_buf[8..12].try_into().unwrap_or([0; 4])) as usize;
    let max_entries = ((reg_buf.len() - 16) / 32).min(entry_count);

    let mut meta_offset = None;
    let mut meta_len = 0u32;
    let mut bat_offset = None;
    let mut bat_len = 0u32;

    for i in 0..max_entries {
        let base = 16 + i * 32;
        let guid = &reg_buf[base..base + 16];
        let file_offset =
            u64::from_le_bytes(reg_buf[base + 16..base + 24].try_into().unwrap_or([0; 8]));
        let length = u32::from_le_bytes(reg_buf[base + 24..base + 28].try_into().unwrap_or([0; 4]));
        if guid == GUID_METADATA_REGION {
            meta_offset = Some(file_offset);
            meta_len = length;
        } else if guid == GUID_BAT_REGION {
            bat_offset = Some(file_offset);
            bat_len = length;
        }
    }

    let mut info = VirtualDiskInfo {
        allocation: "dynamic".to_owned(),
        ..Default::default()
    };
    let mut block_size: Option<u64> = None;

    if let Some(off) = meta_offset {
        // Metadata items live past 64 KiB in real VHDX files (VHDX metadata table + entries).
        let read_len = (meta_len as usize).clamp(32, 16 * 1024 * 1024);
        let mut meta = vec![0u8; read_len];
        reader
            .seek(SeekFrom::Start(off))
            .and_then(|_| reader.read_exact(&mut meta))
            .map_err(|e| format!("failed to read VHDX metadata region: {e}"))?;
        if meta.len() >= 32 && &meta[0..8] == VHDX_META_SIG {
            let count = u16::from_le_bytes([meta[10], meta[11]]) as usize;
            let available = ((meta.len() - 32) / 32).min(count);
            for i in 0..available {
                let base = 32 + i * 32;
                let guid = &meta[base..base + 16];
                let item_off =
                    u32::from_le_bytes(meta[base + 16..base + 20].try_into().unwrap_or([0; 4]))
                        as usize;
                let item_len =
                    u32::from_le_bytes(meta[base + 20..base + 24].try_into().unwrap_or([0; 4]))
                        as usize;
                if item_off.saturating_add(item_len) > meta.len() {
                    continue;
                }
                if guid == GUID_FILE_PARAMS && item_len >= 8 {
                    block_size = Some(u64::from(u32::from_le_bytes(
                        meta[item_off..item_off + 4].try_into().unwrap_or([0; 4]),
                    )));
                    let params = u32::from_le_bytes(
                        meta[item_off + 4..item_off + 8]
                            .try_into()
                            .unwrap_or([0; 4]),
                    );
                    let leave_blocks = (params & 0x01) != 0;
                    let has_parent = (params & 0x02) != 0;
                    if has_parent {
                        info.allocation = "differencing".to_owned();
                    } else if leave_blocks {
                        info.allocation = "fixed".to_owned();
                        info.is_fixed = true;
                    } else {
                        info.allocation = "dynamic".to_owned();
                    }
                } else if guid == GUID_VIRTUAL_DISK_SIZE && item_len >= 8 {
                    info.capacity_bytes = Some(u64::from_le_bytes(
                        meta[item_off..item_off + 8].try_into().unwrap_or([0; 8]),
                    ));
                }
            }
        }
    }

    // Count present payload blocks across the whole BAT (streamed in 64 KiB chunks).
    if let (Some(off), Some(bsize)) = (bat_offset, block_size)
        && bsize > 0
        && bat_len >= 8
    {
        let entries = u64::from(bat_len / 8);
        let mut chunk = vec![0u8; 64 * 1024];
        let mut remaining = entries;
        let mut pos = off;
        let mut present_blocks = 0u64;
        let mut read_ok = true;
        while remaining > 0 {
            let take_entries = remaining.min((chunk.len() / 8) as u64);
            let bytes = (take_entries * 8) as usize;
            if reader.seek(SeekFrom::Start(pos)).is_err()
                || reader.read_exact(&mut chunk[..bytes]).is_err()
            {
                read_ok = false;
                break;
            }
            for entry_bytes in chunk[..bytes].as_chunks::<8>().0 {
                let entry = u64::from_le_bytes(*entry_bytes);
                let state = entry & 0x7;
                if state == 6 || state == 7 {
                    present_blocks += 1;
                }
            }
            pos += bytes as u64;
            remaining -= take_entries;
        }
        if read_ok && present_blocks > 0 {
            info.logical_bytes = Some(present_blocks.saturating_mul(bsize));
        }
    }

    Ok(info)
}

/// Parses a legacy fixed/dynamic VHD 512-byte footer.
pub fn parse_vhd_footer<R: Read + Seek>(reader: &mut R) -> Result<VirtualDiskInfo, String> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("failed to seek VHD footer: {e}"))?;
    if file_len < 512 {
        return Err("VHD file smaller than 512 bytes".to_owned());
    }
    let mut footer = [0u8; 512];
    reader
        .seek(SeekFrom::Start(file_len - 512))
        .and_then(|_| reader.read_exact(&mut footer))
        .map_err(|e| format!("failed to read VHD footer: {e}"))?;
    if &footer[0..8] != VHD_FOOTER_SIG {
        return Err("invalid VHD footer signature".to_owned());
    }
    // Verify ones-complement checksum over footer bytes with checksum (64..68) zeroed.
    let stored_sum = u32::from_be_bytes(footer[64..68].try_into().unwrap_or([0; 4]));
    let mut sum = 0u32;
    for (idx, &b) in footer.iter().enumerate() {
        if (64..68).contains(&idx) {
            continue;
        }
        sum = sum.wrapping_add(u32::from(b));
    }
    if !sum != stored_sum {
        return Err("VHD footer checksum mismatch".to_owned());
    }
    let capacity = u64::from_be_bytes(footer[48..56].try_into().unwrap_or([0; 8]));
    let disk_type = u32::from_be_bytes(footer[60..64].try_into().unwrap_or([0; 4]));
    let (allocation, is_fixed) = match disk_type {
        2 => ("fixed", true),
        3 => ("dynamic", false),
        4 => ("differencing", false),
        _ => ("unknown", false),
    };
    Ok(VirtualDiskInfo {
        capacity_bytes: Some(capacity),
        allocation: allocation.to_owned(),
        logical_bytes: if is_fixed { Some(capacity) } else { None },
        allocated_bytes: None,
        is_sparse: false,
        is_fixed,
    })
}

/// Inspects a `.vhdx` or `.vhd` file path and gathers Windows physical allocation & sparse status.
pub fn inspect_virtual_disk(path: &Path) -> Result<VirtualDiskInfo, String> {
    let mut file = File::open(path)
        .map_err(|e| format!("failed to open virtual disk {}: {e}", path.display()))?;
    let mut info = if is_vhdx_extension(path) {
        parse_vhdx(&mut file)?
    } else {
        parse_vhd_footer(&mut file)?
    };
    let (allocated, sparse) = host_file_allocation(path);
    info.allocated_bytes = allocated;
    info.is_sparse = sparse;
    if info.logical_bytes.is_none() {
        info.logical_bytes = allocated;
    }
    Ok(info)
}

fn is_vhdx_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("vhdx"))
        .unwrap_or(false)
}

/// Reads physical on-disk bytes (`GetCompressedFileSizeW`) and NTFS sparse flag.
#[cfg(windows)]
pub fn host_file_allocation(path: &Path) -> (Option<u64>, bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_SPARSE_FILE, GetCompressedFileSizeW, GetFileAttributesW,
    };
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), Some(&mut high)) };
    let allocated = if low == u32::MAX {
        // INVALID_FILE_SIZE can be a real size if GetLastError is NO_ERROR; check error.
        let err = unsafe { windows::Win32::Foundation::GetLastError() };
        if err.0 == 0 {
            Some((u64::from(high) << 32) | u64::from(low))
        } else {
            std::fs::metadata(path).ok().map(|m| m.len())
        }
    } else {
        Some((u64::from(high) << 32) | u64::from(low))
    };
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    let is_sparse = attrs != u32::MAX && (attrs & FILE_ATTRIBUTE_SPARSE_FILE.0) != 0;
    (allocated, is_sparse)
}

/// Non-Windows fallback using logical file size.
#[cfg(not(windows))]
pub fn host_file_allocation(path: &Path) -> (Option<u64>, bool) {
    (std::fs::metadata(path).ok().map(|m| m.len()), false)
}
