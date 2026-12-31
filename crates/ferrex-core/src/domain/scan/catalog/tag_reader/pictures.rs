//! A separate, bounded image pass can repair previously verified files
//! without probing, decoding, or hashing their audio streams.
use super::{parse, take};
use crate::domain::scan::catalog::artwork::MAX_INPUT;
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::fs::File;

#[derive(Default)]
pub(in crate::domain::scan::catalog) struct Covers {
    images: Vec<(bool, Vec<u8>)>,
}

pub(in crate::domain::scan::catalog) async fn extract(
    file: &mut File,
    size: u64,
) -> Vec<Vec<u8>> {
    // Ogg may encode a picture in base64 across many continuation pages.
    let mut images = parse(file, size, MAX_INPUT * 3 / 2).await.covers.images;
    images.sort_by_key(|(other, _)| *other);
    images.into_iter().map(|(_, bytes)| bytes).collect()
}

fn sized<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = u32::from_be_bytes(take(bytes, 4)?.try_into().ok()?);
    take(bytes, len as usize)
}

impl Covers {
    pub(super) fn add(&mut self, kind: u32, bytes: &[u8]) {
        if !matches!(kind, 0 | 3) || bytes.is_empty() || bytes.len() > MAX_INPUT
        {
            return;
        }
        if self.images.len() == 4 {
            if kind != 3 || self.images.iter().all(|(other, _)| !other) {
                return;
            }
            self.images.sort_by_key(|(other, _)| *other);
            self.images.pop();
        }
        self.images.push((kind != 3, bytes.to_vec()));
    }

    pub(super) fn flac(&mut self, mut bytes: &[u8]) -> Option<()> {
        let kind = u32::from_be_bytes(take(&mut bytes, 4)?.try_into().ok()?);
        if sized(&mut bytes)? == b"-->" {
            return None;
        }
        sized(&mut bytes)?;
        take(&mut bytes, 16)?;
        self.add(kind, sized(&mut bytes)?);
        Some(())
    }

    pub(super) fn comment(&mut self, comment: &[u8]) -> Option<()> {
        let index = comment.iter().take(64).position(|&b| b == b'=')?;
        let name = &comment[..index];
        let block = name.eq_ignore_ascii_case(b"METADATA_BLOCK_PICTURE");
        if block || name.eq_ignore_ascii_case(b"COVERART") {
            let bytes = STANDARD.decode(&comment[index + 1..]).ok()?;
            if block {
                self.flac(&bytes)?;
            } else {
                self.add(0, &bytes);
            }
        }
        Some(())
    }
}
