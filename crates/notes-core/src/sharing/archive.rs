//! Bound ZIP metadata before handing it to the archive indexer. Its fallback
//! search must never reinterpret file payloads as a second archive directory.
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use super::{err, ShareResult, MAX_MANIFEST, MAX_NOTES, MAX_TOTAL};

const MAX_DIRECTORY: u64 = 8 * 1024 * 1024;
const BAD: &str = "Invalid or oversized shared-package ZIP directory.";

fn number<const N: usize>(bytes: &[u8], offset: usize) -> ShareResult<[u8; N]> {
    bytes
        .get(offset..offset + N)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| BAD.into())
}
fn read_at(file: &mut File, offset: u64, length: usize) -> ShareResult<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).map_err(err)?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes).map_err(err)?;
    Ok(bytes)
}

#[derive(Debug)]
pub(super) struct PackageReader {
    file: File,
    directory: Vec<u8>,
    start: u64,
    position: u64,
    file_position: Option<u64>,
    length: u64,
    indexing: Arc<AtomicBool>,
}

impl Read for PackageReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.length || output.is_empty() {
            return Ok(0);
        }
        let remaining = usize::try_from(self.length - self.position).unwrap_or(usize::MAX);
        let limit = output.len().min(remaining);
        let output = output
            .get_mut(..limit)
            .ok_or_else(|| io::Error::other(BAD))?;
        let indexing = self.indexing.load(Ordering::Relaxed);
        // zip checks the fixed 30-byte local header for each indexed entry.
        // It only consumes its signature and its two variable-field lengths.
        let local_header = indexing && self.position < self.start && output.len() == 30;
        let read = if !indexing || local_header {
            if self.file_position != Some(self.position) {
                self.file.seek(SeekFrom::Start(self.position))?;
            }
            let count = if local_header {
                self.file.read_exact(output)?;
                if output.get(..4) != Some(b"PK\x03\x04") {
                    return Err(io::Error::other(BAD));
                }
                output
                    .get_mut(4..26)
                    .ok_or_else(|| io::Error::other(BAD))?
                    .fill(0);
                30
            } else {
                self.file.read(output)?
            };
            self.file_position = Some(self.position + count as u64);
            count
        } else {
            let gap = self.start.saturating_sub(self.position);
            if gap > 65_557 {
                return Err(io::Error::other(BAD));
            }
            let prefix = output.len().min(gap as usize);
            let (padding, metadata) = output.split_at_mut(prefix);
            padding.fill(0);
            if metadata.is_empty() {
                prefix
            } else {
                let offset = (self.position + prefix as u64 - self.start) as usize;
                prefix
                    + self
                        .directory
                        .get(offset..)
                        .ok_or_else(|| io::Error::other(BAD))?
                        .read(metadata)?
            }
        };
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for PackageReader {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        let position = match offset {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.length.checked_add_signed(delta),
        }
        .ok_or_else(|| io::Error::other(BAD))?;
        self.position = position;
        Ok(position)
    }
}

pub(super) fn open(mut file: File) -> ShareResult<zip::ZipArchive<PackageReader>> {
    let length = file.metadata().map_err(err)?.len();
    if !(22..=MAX_TOTAL + MAX_MANIFEST + MAX_DIRECTORY + 65_557).contains(&length) {
        return Err(BAD.into());
    }
    let tail_len = length.min(65_557) as usize;
    let tail = read_at(&mut file, length - tail_len as u64, tail_len)?;
    let end = (0..=tail_len - 22)
        .rev()
        .find(|&at| {
            tail.get(at..at + 4) == Some(b"PK\x05\x06")
                && number(&tail, at + 20)
                    .is_ok_and(|comment| at + 22 + u16::from_le_bytes(comment) as usize == tail_len)
        })
        .ok_or(BAD)?;
    let end_at = length - (tail_len - end) as u64;
    let locator = if end_at >= 20 {
        read_at(&mut file, end_at - 20, 20)?
    } else {
        vec![]
    };
    let mut trailer = Vec::new();
    let (start, bytes, count, directory_end) = if locator.starts_with(b"PK\x06\x07") {
        let at = u64::from_le_bytes(number(&locator, 8)?);
        if locator.get(4..8) != Some(&[0; 4])
            || u32::from_le_bytes(number(&locator, 16)?) != 1
            || at.checked_add(76) != Some(end_at)
        {
            return Err(BAD.into());
        }
        let record = read_at(&mut file, at, 56)?;
        if !record.starts_with(b"PK\x06\x06")
            || u64::from_le_bytes(number(&record, 4)?) != 44
            || record.get(16..24) != Some(&[0; 8])
            || record.get(24..32) != record.get(32..40)
        {
            return Err(BAD.into());
        }
        trailer.extend_from_slice(&record);
        trailer.extend_from_slice(&locator);
        (
            u64::from_le_bytes(number(&record, 48)?),
            u64::from_le_bytes(number(&record, 40)?),
            u64::from_le_bytes(number(&record, 32)?),
            at,
        )
    } else {
        if tail.get(end + 4..end + 8) != Some(&[0; 4])
            || tail.get(end + 8..end + 10) != tail.get(end + 10..end + 12)
        {
            return Err(BAD.into());
        }
        (
            u32::from_le_bytes(number(&tail, end + 16)?) as u64,
            u32::from_le_bytes(number(&tail, end + 12)?) as u64,
            u16::from_le_bytes(number(&tail, end + 10)?) as u64,
            end_at,
        )
    };
    if count == 0
        || count > (2 * MAX_NOTES + 1) as u64
        || bytes > MAX_DIRECTORY
        || count * 46 > bytes
        || start.checked_add(bytes) != Some(directory_end)
    {
        return Err(BAD.into());
    }
    let mut directory = read_at(&mut file, start, usize::try_from(bytes).map_err(err)?)?;
    // Pin the exact directory and footer bytes used for indexing. No earlier
    // footer may be selected if the directory fails structural validation.
    if directory.windows(4).any(|sig| {
        [b"PK\x05\x06", b"PK\x06\x06", b"PK\x06\x07"]
            .iter()
            .any(|candidate| sig == *candidate)
    }) {
        return Err(BAD.into());
    }
    let mut cursor = 0_usize;
    for _ in 0..count {
        if directory.get(cursor..cursor + 4) != Some(b"PK\x01\x02") {
            return Err(BAD.into());
        }
        let mut variable = 0;
        for at in [28, 30, 32] {
            variable += usize::from(u16::from_le_bytes(number(&directory, cursor + at)?));
        }
        cursor = cursor
            .checked_add(46 + variable)
            .filter(|pos| *pos <= directory.len())
            .ok_or(BAD)?;
    }
    if cursor != directory.len() {
        return Err(BAD.into());
    }
    let zip64 = !trailer.is_empty();
    directory.extend_from_slice(&trailer);
    // Generate the classic footer from the checked values. For ZIP64 the
    // sentinels make the indexer consume the same bounded ZIP64 directory.
    directory.extend_from_slice(b"PK\x05\x06");
    directory.extend_from_slice(&[0; 4]);
    let count32 = if zip64 { u16::MAX } else { count as u16 };
    directory.extend_from_slice(&count32.to_le_bytes());
    directory.extend_from_slice(&count32.to_le_bytes());
    directory.extend_from_slice(&(if zip64 { u32::MAX } else { bytes as u32 }).to_le_bytes());
    directory.extend_from_slice(&(if zip64 { u32::MAX } else { start as u32 }).to_le_bytes());
    directory.extend_from_slice(&[0; 2]);
    let virtual_length = start + directory.len() as u64;
    let indexing = Arc::new(AtomicBool::new(true));
    let reader = PackageReader {
        file,
        directory,
        start,
        length: virtual_length,
        position: 0,
        file_position: None,
        indexing: Arc::clone(&indexing),
    };
    let archive = zip::ZipArchive::new(reader).map_err(err)?;
    if archive.len() as u64 != count {
        return Err(BAD.into());
    }
    indexing.store(false, Ordering::Relaxed);
    Ok(archive)
}
