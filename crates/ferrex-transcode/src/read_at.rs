//! Positioned, bounded reads, so an index can be read without the media.

use std::{fs::File, io};

pub(crate) trait ReadAt {
    /// Reads up to `buffer.len()` bytes; zero at the end of the file.
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize>;
}

impl ReadAt for File {
    #[cfg(unix)]
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, buffer, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(self, buffer, offset)
    }
}

impl ReadAt for [u8] {
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(self.len());
        let count = buffer.len().min(self.len() - start);
        buffer[..count].copy_from_slice(&self[start..start + count]);
        Ok(count)
    }
}

/// Exactly `length` bytes at `offset`, or an error. The caller bounds `length`:
/// it usually comes from the file.
pub(crate) fn exact<R: ReadAt + ?Sized>(
    source: &R,
    offset: u64,
    length: usize,
) -> io::Result<Vec<u8>> {
    let bytes = up_to(source, offset, length)?;
    if bytes.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

/// At most `length` bytes at `offset`; fewer only at the end of the file.
pub(crate) fn up_to<R: ReadAt + ?Sized>(
    source: &R,
    offset: u64,
    length: usize,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    // Grow with what is really there: a damaged length must not allocate.
    while bytes.len() < length {
        let start = bytes.len();
        bytes.resize(length.min(start + (1 << 20)), 0);
        let count = loop {
            match source.read_at(offset + start as u64, &mut bytes[start..]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        bytes.truncate(start + count);
        if count == 0 {
            break;
        }
    }
    Ok(bytes)
}
