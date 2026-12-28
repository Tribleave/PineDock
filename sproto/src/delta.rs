// SPDX-License-Identifier: MIT
//! Bounded librsync (rdiff) delta stream. This is one candidate encoding,
//! never a claim that a server advertising "delta" uses this format.
//! https://librsync.github.io/page_formats.html
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
};

pub(crate) const MIN_SIZE: u64 = 1 << 20;
pub(crate) const MAGIC: [u8; 4] = [0x72, 0x73, 0x02, 0x36];
const MAX_BLOCKS: usize = 131_072;
const BUFFER: usize = 64 * 1024;

fn bad_patch() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid delta stream")
}

fn integer(input: &mut impl Read, width: u8) -> io::Result<u64> {
    let mut bytes = [0; 8];
    input.read_exact(&mut bytes[8 - (1 << width)..])?;
    Ok(u64::from_be_bytes(bytes))
}

fn copy_bytes(
    input: &mut impl Read,
    output: &mut impl Write,
    buf: &mut [u8],
    mut len: u64,
) -> io::Result<()> {
    while len != 0 {
        let n = len.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..n])?;
        output.write_all(&buf[..n])?;
        len -= n as u64;
    }
    Ok(())
}

/// Only the caller's private staging file can be a destination. Input bytes
/// never determine an allocation size. Bound both output and random seeks.
pub(crate) fn apply(
    basis: &mut (impl Read + Seek),
    patch: impl Read,
    mut output: impl Write,
    expected: u64,
) -> io::Result<()> {
    let base_size = basis.seek(SeekFrom::End(0))?;
    let mut input = BufReader::with_capacity(BUFFER, patch);
    let mut magic = [0; 4];
    input.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(bad_patch());
    }
    let mut buf = vec![0; BUFFER];
    let mut left = expected;
    // A much denser stream than a normal block delta can be a seek bomb.
    let mut operations = (4096 + expected / 64).min(16_777_216);
    loop {
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        let op = byte[0];
        if op == 0 {
            return if left == 0 && input.fill_buf()?.is_empty() {
                Ok(())
            } else {
                Err(bad_patch())
            };
        }
        operations = operations.checked_sub(1).ok_or_else(bad_patch)?;
        let (offset, len) = match op {
            1..=64 => (None, u64::from(op)),
            0x41..=0x44 => (None, integer(&mut input, op - 0x41)?),
            0x45..=0x54 => {
                let i = op - 0x45;
                (
                    Some(integer(&mut input, i / 4)?),
                    integer(&mut input, i % 4)?,
                )
            }
            _ => return Err(bad_patch()),
        };
        if len == 0 || len > left {
            return Err(bad_patch());
        }
        if let Some(start) = offset {
            if start > base_size || len > base_size - start {
                return Err(bad_patch());
            }
            basis.seek(SeekFrom::Start(start))?;
            copy_bytes(basis, &mut output, &mut buf, len)?;
        } else {
            copy_bytes(&mut input, &mut output, &mut buf, len)?;
        }
        left -= len;
    }
}

// Content-defined boundaries resynchronise after shifted edits. Gear only
// selects boundaries. We compare full SHA-256 chunk digests and reconstruct
// the entire output before a patch can be sent.
const GEAR: [u64; 256] = {
    let mut a = [0; 256];
    let mut state = 0x4197_35f2_6bc8_0defu64;
    let mut i = 0;
    while i < a.len() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        a[i] = state;
        i += 1;
    }
    a
};

struct Chunks<R> {
    reader: BufReader<R>,
    bytes: Vec<u8>,
    max: usize,
    mask: u64,
}

impl<R: Read> Chunks<R> {
    fn new(reader: R, size: u64) -> Self {
        let scale = (size / (1 << 30)).clamp(1, 16).next_power_of_two() as usize;
        Self {
            reader: BufReader::with_capacity(BUFFER, reader),
            bytes: Vec::with_capacity(BUFFER * scale),
            max: BUFFER * scale,
            mask: (16384 * scale - 1) as u64,
        }
    }

    fn next(&mut self) -> io::Result<Option<[u8; 32]>> {
        self.bytes.clear();
        let mut gear = 0u64;
        while self.bytes.len() < self.max {
            let available = self.reader.fill_buf()?;
            if available.is_empty() {
                break;
            }
            let start = self.bytes.len();
            let max_read = (self.max - start).min(available.len());
            let mut count = max_read;
            let mut cut = false;
            for (i, &byte) in available[..max_read].iter().enumerate() {
                gear = gear.wrapping_shl(1).wrapping_add(GEAR[byte as usize]);
                if start + i + 1 >= self.max / 16 && gear & self.mask == 0 {
                    count = i + 1;
                    cut = true;
                    break;
                }
            }
            self.bytes.extend_from_slice(&available[..count]);
            self.reader.consume(count);
            if cut {
                break;
            }
        }
        Ok((!self.bytes.is_empty()).then(|| Sha256::digest(&self.bytes).into()))
    }
}

fn write_copy(out: &mut impl Write, start: u64, len: u64) -> io::Result<()> {
    out.write_all(&[0x54])?;
    out.write_all(&start.to_be_bytes())?;
    out.write_all(&len.to_be_bytes())
}

/// Return None as soon as the patch loses its size advantage or its index
/// reaches the memory budget. A partial output is never used in that case.
fn encode(
    basis: impl Read,
    size: u64,
    source: impl Read,
    mut output: impl Write,
    budget: u64,
) -> io::Result<Option<u64>> {
    let mut chunks = Chunks::new(basis, size);
    let mut index = HashMap::new();
    let mut offset = 0u64;
    while let Some(key) = chunks.next()? {
        if index.len() >= MAX_BLOCKS {
            return Ok(None);
        }
        index.entry(key).or_insert(offset);
        offset += chunks.bytes.len() as u64;
    }
    if offset != size {
        return Err(bad_patch());
    }
    let mut chunks = Chunks::new(source, size);
    output.write_all(&MAGIC)?;
    let mut total = 5u64; // magic and the terminating command
    let mut run: Option<(u64, u64)> = None;
    while let Some(key) = chunks.next()? {
        let len = chunks.bytes.len() as u64;
        if let Some((start, count)) = run.take() {
            if index.get(&key) == Some(&(start + count)) {
                run = Some((start, count + len));
                continue;
            }
            write_copy(&mut output, start, count)?;
        }
        if let Some(offset) = index.get(&key) {
            total += 17;
            run = Some((*offset, len));
        } else {
            total += 5 + len;
            output.write_all(&[0x43])?;
            output.write_all(&(len as u32).to_be_bytes())?;
            output.write_all(&chunks.bytes)?;
        }
        if total > budget {
            return Ok(None);
        }
    }
    if let Some((start, count)) = run {
        write_copy(&mut output, start, count)?;
    }
    output.write_all(&[0])?;
    output.flush()?;
    Ok(Some(total))
}

struct HashWriter(Sha256);
impl Write for HashWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.update(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Both descriptors are private snapshots with a shared file position.
/// Rewind after generation before any subsequent use.
pub(crate) fn prepare(
    mut basis: File,
    mut staged: File,
    size: u64,
    sha256: [u8; 32],
) -> io::Result<Option<File>> {
    basis.rewind()?;
    staged.rewind()?;
    let mut wire = tempfile::tempfile()?;
    let base_size = basis.metadata()?.len();
    let used = encode(
        &mut basis,
        base_size,
        &mut staged,
        BufWriter::new(&mut wire),
        size - size / 4,
    )?;
    staged.rewind()?;
    if used.is_none() {
        return Ok(None);
    }
    wire.rewind()?;
    let mut digest = HashWriter(Sha256::new());
    apply(&mut basis, &mut wire, &mut digest, size)?;
    if <[u8; 32]>::from(digest.0.finalize()) != sha256 {
        return Err(bad_patch());
    }
    wire.rewind()?;
    Ok(Some(wire))
}

#[cfg(test)]
mod tests;
