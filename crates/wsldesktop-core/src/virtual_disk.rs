use std::io::{self, Read, Seek, SeekFrom};
mod log;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskAllocation {
    Dynamic,
    Fixed,
    Differencing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualDiskInfo {
    capacity_bytes: u64,
    allocation: DiskAllocation,
}
impl VirtualDiskInfo {
    pub fn capacity_bytes(self) -> u64 {
        self.capacity_bytes
    }
    pub fn allocation(self) -> DiskAllocation {
        self.allocation
    }
}

pub fn parse_virtual_disk(reader: &mut (impl Read + Seek)) -> io::Result<VirtualDiskInfo> {
    let length = reader.seek(SeekFrom::End(0))?;
    let signature = read_at(reader, 0, 8, length)?;
    if signature == b"vhdxfile" {
        return parse_vhdx(reader, length, false);
    }
    let footer = read_at(
        reader,
        length
            .checked_sub(512)
            .ok_or_else(|| invalid("truncated VHD footer"))?,
        512,
        length,
    )?;
    if &footer[..8] != b"conectix" {
        return Err(invalid("unknown virtual disk format"));
    }
    let checksum = be32(&footer, 64);
    let sum = footer
        .iter()
        .enumerate()
        .filter(|(ix, _)| !(64..68).contains(ix))
        .fold(0u32, |sum, (_, byte)| sum.wrapping_add(u32::from(*byte)));
    if checksum != !sum || be32(&footer, 12) != 0x10000 {
        return Err(invalid("invalid VHD footer"));
    }
    let capacity_bytes = u64::from_be_bytes(footer[48..56].try_into().expect("footer size"));
    if capacity_bytes == 0 || capacity_bytes % 512 != 0 {
        return Err(invalid("invalid VHD capacity"));
    }
    let allocation = match be32(&footer, 60) {
        2 => DiskAllocation::Fixed,
        3 => DiskAllocation::Dynamic,
        4 => DiskAllocation::Differencing,
        _ => return Err(invalid("unknown VHD disk type")),
    };
    Ok(VirtualDiskInfo {
        capacity_bytes,
        allocation,
    })
}

fn read_at(
    reader: &mut (impl Read + Seek),
    offset: u64,
    size: usize,
    length: u64,
) -> io::Result<Vec<u8>> {
    if offset
        .checked_add(size as u64)
        .is_none_or(|end| end > length)
    {
        return Err(invalid("virtual disk range outside file"));
    }
    reader.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn be32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("validated field"),
    )
}

pub fn validate_vhdx_backup(reader: &mut (impl Read + Seek)) -> io::Result<VirtualDiskInfo> {
    let length = reader.seek(SeekFrom::End(0))?;
    if read_at(reader, 0, 8, length)? != b"vhdxfile" {
        return Err(invalid("backup is not VHDX"));
    }
    parse_vhdx(reader, length, true)
}

const MB: u64 = 1_048_576;
const METADATA: [u8; 16] = [
    0x06, 0xa2, 0x7c, 0x8b, 0x90, 0x47, 0x9a, 0x4b, 0xb8, 0xfe, 0x57, 0x5f, 0x05, 0x0f, 0x88, 0x6e,
];
const BAT: [u8; 16] = [
    0x66, 0x77, 0xc2, 0x2d, 0x23, 0xf6, 0x00, 0x42, 0x9d, 0x64, 0x11, 0x5e, 0x9b, 0xfd, 0x4a, 0x08,
];
const PARAMETERS: [u8; 16] = [
    0x37, 0x67, 0xa1, 0xca, 0x36, 0xfa, 0x43, 0x4d, 0xb3, 0xb6, 0x33, 0xf0, 0xaa, 0x44, 0xe7, 0x6b,
];
const CAPACITY: [u8; 16] = [
    0x24, 0x42, 0xa5, 0x2f, 0x1b, 0xcd, 0x76, 0x48, 0xb2, 0x11, 0x5d, 0xbe, 0xd8, 0x3b, 0xf4, 0xb8,
];
const DISK_ID: [u8; 16] = [
    0xab, 0x12, 0xca, 0xbe, 0xe6, 0xb2, 0x23, 0x45, 0x93, 0xef, 0xc3, 0x09, 0xe0, 0x00, 0xc7, 0x46,
];
const LOGICAL_SECTOR: [u8; 16] = [
    0x1d, 0xbf, 0x41, 0x81, 0x6f, 0xa9, 0x09, 0x47, 0xba, 0x47, 0xf2, 0x33, 0xa8, 0xfa, 0xab, 0x5f,
];
const PHYSICAL_SECTOR: [u8; 16] = [
    0xc7, 0x48, 0xa3, 0xcd, 0x5d, 0x44, 0x71, 0x44, 0x9c, 0xc9, 0xe9, 0x88, 0x52, 0x51, 0xc5, 0x56,
];
const PARENT: [u8; 16] = [
    0x2d, 0x5f, 0xd3, 0xa8, 0x0b, 0xb3, 0x4d, 0x45, 0xab, 0xf7, 0xd3, 0xd8, 0x48, 0x34, 0xab, 0x0c,
];

struct VhdxRegions {
    metadata: (u64, u64),
    bat: (u64, u64),
    ranges: Vec<(u64, u64)>,
}

struct VhdxMetadata {
    info: VirtualDiskInfo,
    block_size: u32,
    sector_size: u32,
}

fn parse_vhdx(
    reader: &mut (impl Read + Seek),
    length: u64,
    validate_payload: bool,
) -> io::Result<VirtualDiskInfo> {
    let first = read_at(reader, 65_536, 4096, length)?;
    let second = read_at(reader, 131_072, 4096, length)?;
    let valid = |header: &[u8]| &header[..4] == b"head" && le32(header, 4) == crc32c(header);
    let header = match (valid(&first), valid(&second)) {
        (true, true) if le64(&first, 8) > le64(&second, 8) => &first,
        (true, true) if le64(&second, 8) > le64(&first, 8) => &second,
        (true, false) => &first,
        (false, true) => &second,
        _ => return Err(invalid("no current VHDX header")),
    };
    if le16(header, 66) != 1 {
        return Err(invalid("unsupported VHDX version"));
    }
    let log_offset = le64(header, 72);
    let log_length = u64::from(le32(header, 68));
    if log_offset < MB
        || !log_offset.is_multiple_of(MB)
        || !log_length.is_multiple_of(MB)
        || log_offset
            .checked_add(log_length)
            .is_none_or(|end| end > length)
    {
        return Err(invalid("invalid VHDX log range"));
    }
    let mut replay = log::LogReplay::new(reader, header, length)?;
    let logical_length = replay.length();
    let mut region = None;
    for table_offset in [196_608, 262_144] {
        let table = read_at(&mut replay, table_offset, 65_536, logical_length)?;
        if &table[..4] != b"regi" || le32(&table, 4) != crc32c(&table) {
            continue;
        }
        region = Some(metadata_region(
            &table,
            logical_length,
            log_offset,
            log_length,
        )?);
        break;
    }
    let regions = region.ok_or_else(|| invalid("no valid VHDX region table"))?;
    let metadata = read_metadata(
        &mut replay,
        regions.metadata.0,
        regions.metadata.1,
        logical_length,
    )?;
    if validate_payload {
        validate_bat(
            &mut replay,
            &regions,
            &metadata,
            log_offset,
            log_length,
            logical_length,
        )?;
    }
    replay.verify_stable()?;
    if read_at(&mut replay, 65_536, 4096, length)? != first
        || read_at(&mut replay, 131_072, 4096, length)? != second
    {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "VHDX header changed during discovery",
        ));
    }
    Ok(metadata.info)
}

fn metadata_region(
    table: &[u8],
    length: u64,
    log_offset: u64,
    log_length: u64,
) -> io::Result<VhdxRegions> {
    let count = le32(table, 8) as usize;
    if count > 2047 {
        return Err(invalid("invalid VHDX region count"));
    }
    let mut metadata = None;
    let mut bat = None;
    let mut ranges = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for ix in 0..count {
        let entry = &table[16 + ix * 32..48 + ix * 32];
        let id: [u8; 16] = entry[..16].try_into().expect("region entry size");
        let offset = le64(entry, 16);
        let size = u64::from(le32(entry, 24));
        let required = le32(entry, 28);
        let end = offset
            .checked_add(size)
            .ok_or_else(|| invalid("VHDX region overflow"))?;
        if !ids.insert(id)
            || offset < MB
            || !offset.is_multiple_of(MB)
            || size == 0
            || !size.is_multiple_of(MB)
            || end > length
            || required > 1
            || (log_length != 0 && offset < log_offset + log_length && log_offset < end)
        {
            return Err(invalid("invalid VHDX region range"));
        }
        ranges.push((offset, end));
        if id == METADATA {
            metadata = Some((offset, size));
        } else if id == BAT {
            bat = Some((offset, size));
        } else if required == 1 {
            return Err(invalid("unknown required VHDX region"));
        }
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) || bat.is_none() {
        return Err(invalid("invalid VHDX regions"));
    }
    Ok(VhdxRegions {
        metadata: metadata.ok_or_else(|| invalid("missing VHDX metadata region"))?,
        bat: bat.expect("validated BAT"),
        ranges,
    })
}

fn read_metadata(
    reader: &mut (impl Read + Seek),
    offset: u64,
    size: u64,
    length: u64,
) -> io::Result<VhdxMetadata> {
    let table = read_at(reader, offset, 65_536, length)?;
    if &table[..8] != b"metadata" || le16(&table, 10) > 2047 {
        return Err(invalid("invalid VHDX metadata table"));
    }
    let mut items = std::collections::BTreeMap::new();
    let mut ranges = Vec::new();
    let mut user_count = 0;
    for ix in 0..usize::from(le16(&table, 10)) {
        let entry = &table[32 + ix * 32..64 + ix * 32];
        let id: [u8; 16] = entry[..16].try_into().expect("metadata entry size");
        let start = u64::from(le32(entry, 16));
        let item_length = u64::from(le32(entry, 20));
        let flags = le32(entry, 24);
        if flags & !7 != 0
            || le32(entry, 28) != 0
            || item_length > MB
            || start + item_length > size
            || (item_length == 0 && start != 0)
            || (item_length != 0 && start < 65_536)
        {
            return Err(invalid("invalid VHDX metadata range"));
        }
        user_count += usize::from(flags & 1 != 0);
        if items
            .insert((id, flags & 1), (start, item_length))
            .is_some()
            || user_count > 1024
        {
            return Err(invalid("duplicate VHDX metadata"));
        }
        if item_length != 0 {
            ranges.push((start, start + item_length));
        }
        if flags & 4 != 0
            && (flags & 1 != 0
                || ![
                    PARAMETERS,
                    CAPACITY,
                    DISK_ID,
                    LOGICAL_SECTOR,
                    PHYSICAL_SECTOR,
                    PARENT,
                ]
                .contains(&id))
        {
            return Err(invalid("unknown required VHDX metadata"));
        }
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(invalid("overlapping VHDX metadata"));
    }
    let mut read = |id, size| -> io::Result<Vec<u8>> {
        let (start, item_length) = items
            .get(&(id, 0))
            .ok_or_else(|| invalid("missing required VHDX metadata"))?;
        if *item_length != size {
            return Err(invalid("invalid VHDX metadata length"));
        }
        read_at(reader, offset + start, size as usize, length)
    };
    let parameters = read(PARAMETERS, 8)?;
    let block_size = le32(&parameters, 0);
    let flags = le32(&parameters, 4);
    if !(MB..=256 * MB).contains(&u64::from(block_size))
        || !block_size.is_power_of_two()
        || flags & !3 != 0
    {
        return Err(invalid("invalid VHDX file parameters"));
    }
    let capacity_bytes = le64(&read(CAPACITY, 8)?, 0);
    let sector = le32(&read(LOGICAL_SECTOR, 4)?, 0);
    let physical_sector = le32(&read(PHYSICAL_SECTOR, 4)?, 0);
    read(DISK_ID, 16)?;
    if ![512, 4096].contains(&sector)
        || ![512, 4096].contains(&physical_sector)
        || capacity_bytes == 0
        || capacity_bytes > 64 * 1024 * 1024 * MB
        || !capacity_bytes.is_multiple_of(u64::from(sector))
    {
        return Err(invalid("invalid VHDX virtual capacity or sector size"));
    }
    let allocation = if flags & 2 != 0 {
        if !items.contains_key(&(PARENT, 0)) {
            return Err(invalid("missing VHDX parent locator"));
        }
        DiskAllocation::Differencing
    } else if flags & 1 != 0 {
        DiskAllocation::Fixed
    } else {
        DiskAllocation::Dynamic
    };
    Ok(VhdxMetadata {
        info: VirtualDiskInfo {
            capacity_bytes,
            allocation,
        },
        block_size,
        sector_size: sector,
    })
}

fn validate_bat(
    reader: &mut (impl Read + Seek),
    regions: &VhdxRegions,
    metadata: &VhdxMetadata,
    log_offset: u64,
    log_length: u64,
    length: u64,
) -> io::Result<()> {
    if metadata.info.allocation == DiskAllocation::Differencing {
        return Err(invalid("backup depends on a parent disk"));
    }
    let block_size = u64::from(metadata.block_size);
    let payload_blocks = metadata.info.capacity_bytes.div_ceil(block_size);
    let chunk_ratio = (1u64 << 23) * u64::from(metadata.sector_size) / block_size;
    let entries = payload_blocks + (payload_blocks - 1) / chunk_ratio;
    if entries > regions.bat.1 / 8 {
        return Err(invalid("truncated VHDX BAT"));
    }
    let mut payload_ranges = std::collections::BTreeMap::<u64, u64>::new();
    let mut processed = 0;
    while processed < entries {
        let count = (entries - processed).min(8192);
        let bytes = read_at(
            reader,
            regions.bat.0 + processed * 8,
            (count * 8) as usize,
            length,
        )?;
        for ix in 0..count {
            let entry = le64(&bytes, (ix * 8) as usize);
            let state = entry & 7;
            if entry & 0xffff8 != 0 {
                return Err(invalid("invalid VHDX BAT reserved bits"));
            }
            if (processed + ix + 1).is_multiple_of(chunk_ratio + 1) {
                if state != 0 {
                    return Err(invalid("standalone backup has a sector bitmap"));
                }
                continue;
            }
            if !matches!(state, 0..=3 | 6) {
                return Err(invalid("invalid standalone VHDX payload state"));
            }
            let offset = entry & !0xfffff;
            if state != 6 && !(matches!(state, 1 | 3) && offset != 0) {
                continue;
            }
            let end = offset
                .checked_add(block_size)
                .filter(|end| *end <= length)
                .ok_or_else(|| invalid("truncated VHDX payload block"))?;
            if offset < MB
                || regions
                    .ranges
                    .iter()
                    .any(|(start, finish)| offset < *finish && *start < end)
                || log_length != 0 && offset < log_offset + log_length && log_offset < end
                || payload_ranges
                    .range(..=offset)
                    .next_back()
                    .is_some_and(|(_, previous_end)| *previous_end > offset)
                || payload_ranges
                    .range(offset..)
                    .next()
                    .is_some_and(|(next_start, _)| *next_start < end)
            {
                return Err(invalid("overlapping VHDX payload block"));
            }
            payload_ranges.insert(offset, end);
        }
        processed += count;
    }
    Ok(())
}

fn le16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("validated field"),
    )
}
fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("validated field"),
    )
}
fn le64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("validated field"),
    )
}
fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for (ix, byte) in bytes.iter().enumerate() {
        crc ^= if (4..8).contains(&ix) {
            0
        } else {
            u32::from(*byte)
        };
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0x82f6_3b78 } else { 0 };
        }
    }
    !crc
}
