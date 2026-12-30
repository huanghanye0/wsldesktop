//! Raw deflate helpers for compact in-memory retention of logs and command output.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

/// Compresses `bytes` with raw deflate at the fastest level.
pub(crate) fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
    if encoder.write_all(bytes).is_err() {
        return Vec::new();
    }
    let mut out = encoder.finish().unwrap_or_default();
    out.shrink_to_fit();
    out
}

/// Inflates raw deflate data produced by [`deflate`]; returns `None` on corrupt input.
pub(crate) fn inflate(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    DeflateDecoder::new(bytes).read_to_end(&mut out).ok()?;
    Some(out)
}
