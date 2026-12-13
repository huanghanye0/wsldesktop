use super::{MB, crc32c, invalid, le32, le64, read_at};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Seek, SeekFrom},
};

struct Update {
    offset: u64,
    length: u64,
    bytes: Option<Vec<u8>>,
}
struct Entry {
    size: usize,
    tail: usize,
    sequence: u64,
    flushed: u64,
    last: u64,
    updates: Vec<Update>,
}
pub(super) struct LogReplay<'a, R> {
    reader: &'a mut R,
    updates: Vec<Update>,
    log: Option<(u64, Vec<u8>)>,
    length: u64,
    physical_length: u64,
    position: u64,
}
impl<'a, R: Read + Seek> LogReplay<'a, R> {
    pub(super) fn new(reader: &'a mut R, header: &[u8], length: u64) -> io::Result<Self> {
        let mut replay = Self {
            reader,
            updates: Vec::new(),
            log: None,
            length,
            physical_length: length,
            position: 0,
        };
        if header[48..64].iter().all(|byte| *byte == 0) {
            return Ok(replay);
        }
        if super::le16(header, 64) != 0 {
            return Err(invalid("unsupported VHDX log version"));
        }
        let offset = le64(header, 72);
        let size = le32(header, 68) as usize;
        if size == 0 || size > 16 * 1024 * 1024 {
            return Err(invalid("VHDX log exceeds readonly replay budget"));
        }
        let bytes = read_at(replay.reader, offset, size, length)?;
        let mut entries = BTreeMap::new();
        let mut scanned = 0usize;
        let mut sequences = BTreeSet::new();
        for ix in (0..size).step_by(4096) {
            if &bytes[ix..ix + 4] != b"loge" {
                continue;
            }
            let entry_size = le32(&bytes[ix..], 8) as usize;
            if entry_size < 4096 || !entry_size.is_multiple_of(4096) || entry_size > size {
                continue;
            }
            scanned = scanned
                .checked_add(entry_size)
                .ok_or_else(|| invalid("VHDX log scan overflow"))?;
            if scanned > size * 4 {
                return Err(invalid("VHDX log scan exceeds readonly budget"));
            }
            if let Ok(entry) = decode_entry(&bytes, ix, &header[48..64], offset) {
                if !sequences.insert(entry.sequence) {
                    return Err(invalid("ambiguous VHDX log sequence"));
                }
                entries.insert(ix, entry);
            }
        }
        let mut candidates: Vec<_> = entries.keys().copied().collect();
        candidates.sort_by_key(|ix| std::cmp::Reverse(entries[ix].sequence));
        let mut active = None;
        for head in candidates {
            let candidate = &entries[&head];
            let mut ix = candidate.tail;
            let mut chain = Vec::new();
            let mut visited = BTreeSet::new();
            let mut previous = None;
            let mut total = 0;
            while let Some(entry) = entries.get(&ix) {
                if !visited.insert(ix)
                    || previous.is_some_and(|seq: u64| seq.checked_add(1) != Some(entry.sequence))
                {
                    break;
                }
                total += entry.size;
                if total > size {
                    break;
                }
                chain.push(ix);
                if ix == head {
                    active = Some((chain, candidate.flushed, candidate.last));
                    break;
                }
                previous = Some(entry.sequence);
                ix = (ix + entry.size) % size;
            }
            if active.is_some() {
                break;
            }
        }
        let (active, flushed, last) =
            active.ok_or_else(|| invalid("no complete VHDX log sequence"))?;
        if flushed > length {
            return Err(invalid("VHDX file truncated below flushed log size"));
        }
        for ix in active {
            replay
                .updates
                .extend(entries.remove(&ix).expect("validated active entry").updates);
        }
        replay.length = length.max(last);
        if replay
            .updates
            .iter()
            .any(|update| update.offset + update.length > replay.length)
        {
            return Err(invalid("VHDX active updates exceed logical file size"));
        }
        replay.log = Some((offset, bytes));
        Ok(replay)
    }
    pub(super) fn length(&self) -> u64 {
        self.length
    }
    pub(super) fn verify_stable(&mut self) -> io::Result<()> {
        if let Some((offset, bytes)) = &self.log
            && read_at(self.reader, *offset, bytes.len(), self.physical_length)? != *bytes
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "VHDX log changed during discovery",
            ));
        }
        Ok(())
    }
}
impl<R: Read + Seek> Read for LogReplay<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let start = self.position;
        let count = (self.length.saturating_sub(start)).min(buffer.len() as u64) as usize;
        buffer[..count].fill(0);
        let physical_count = self.physical_length.saturating_sub(start).min(count as u64) as usize;
        if physical_count != 0 {
            self.reader.read_exact(&mut buffer[..physical_count])?;
        }
        let end = start + count as u64;
        for update in &self.updates {
            let left = start.max(update.offset);
            let right = end.min(update.offset + update.length);
            if left >= right {
                continue;
            }
            let target = &mut buffer[(left - start) as usize..(right - start) as usize];
            if let Some(bytes) = &update.bytes {
                target.copy_from_slice(
                    &bytes[(left - update.offset) as usize..(right - update.offset) as usize],
                );
            } else {
                target.fill(0);
            }
        }
        self.position = end;
        Ok(count)
    }
}
impl<R: Seek> Seek for LogReplay<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .ok_or_else(|| invalid("VHDX logical seek overflow"))?;
        self.reader.seek(SeekFrom::Start(target))?;
        self.position = target;
        Ok(target)
    }
}

fn decode_entry(log: &[u8], offset: usize, guid: &[u8], log_offset: u64) -> io::Result<Entry> {
    let size = le32(&log[offset..], 8) as usize;
    if size < 4096 || !size.is_multiple_of(4096) || size > log.len() {
        return Err(invalid("invalid VHDX log entry length"));
    }
    let mut bytes = Vec::with_capacity(size);
    let first = size.min(log.len() - offset);
    bytes.extend_from_slice(&log[offset..offset + first]);
    bytes.extend_from_slice(&log[..size - first]);
    if crc32c(&bytes) != le32(&bytes, 4) || &bytes[32..48] != guid {
        return Err(invalid("invalid VHDX log entry checksum or GUID"));
    }
    let tail = le32(&bytes, 12) as usize;
    let sequence = le64(&bytes, 16);
    let count = le32(&bytes, 24) as usize;
    let flushed = le64(&bytes, 48);
    let last = le64(&bytes, 56);
    if sequence == 0
        || tail >= log.len()
        || !tail.is_multiple_of(4096)
        || le32(&bytes, 28) != 0
        || !flushed.is_multiple_of(MB)
        || !last.is_multiple_of(MB)
        || count > (size - 64) / 32
    {
        return Err(invalid("invalid VHDX log entry header"));
    }
    let mut data_offset = (64 + count * 32).div_ceil(4096) * 4096;
    let mut updates = Vec::new();
    for ix in 0..count {
        let descriptor = &bytes[64 + ix * 32..96 + ix * 32];
        let target = le64(descriptor, 16);
        if le64(descriptor, 24) != sequence || !target.is_multiple_of(4096) {
            return Err(invalid("invalid VHDX log descriptor"));
        }
        let (update_length, update_bytes) = match &descriptor[..4] {
            b"zero" => {
                let size = le64(descriptor, 8);
                if !size.is_multiple_of(4096) || le32(descriptor, 4) != 0 {
                    return Err(invalid("invalid VHDX zero descriptor"));
                }
                (size, None)
            }
            b"desc" => {
                if data_offset + 4096 > bytes.len() {
                    return Err(invalid("missing VHDX log data sector"));
                }
                let sector = &bytes[data_offset..data_offset + 4096];
                data_offset += 4096;
                if &sector[..4] != b"data"
                    || le32(sector, 4) != ((sequence >> 32) as u32)
                    || le32(sector, 4092) != (sequence as u32)
                {
                    return Err(invalid("invalid VHDX log data sequence"));
                }
                let mut page = Vec::with_capacity(4096);
                page.extend_from_slice(&descriptor[8..16]);
                page.extend_from_slice(&sector[8..4092]);
                page.extend_from_slice(&descriptor[4..8]);
                (4096, Some(page))
            }
            _ => return Err(invalid("unknown VHDX log descriptor")),
        };
        let end = target
            .checked_add(update_length)
            .ok_or_else(|| invalid("VHDX log update overflow"))?;
        if end > last
            || (target < MB && (target < 196_608 || end > 327_680))
            || (target < log_offset + log.len() as u64 && log_offset < end)
        {
            return Err(invalid("VHDX log update outside file structures"));
        }
        updates.push(Update {
            offset: target,
            length: update_length,
            bytes: update_bytes,
        });
    }
    if data_offset != bytes.len() {
        return Err(invalid(
            "VHDX log data sector count does not match descriptors",
        ));
    }
    Ok(Entry {
        size,
        tail,
        sequence,
        flushed,
        last,
        updates,
    })
}
