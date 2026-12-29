//! Only sealed bytes reach disk. Bind each record to its account directory,
//! exact representation and block index, including on a resumed transfer.
use super::{Error, Result};
use aes_gcm::{
    AeadCore, Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, OsRng, Payload},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const OVERHEAD: u64 = 12 + 16;
const BLOCK: u64 = super::BLOCK;
const RECORD_LIMIT: u64 = 16 * 1024 * 1024;

pub(super) struct Disk {
    root: PathBuf,
    key: Zeroizing<[u8; 32]>,
    scope: String,
    _guard: File,
}

pub fn random_key() -> Vec<u8> {
    Aes256Gcm::generate_key(OsRng).to_vec()
}

fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(Error::Damaged),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error::Storage),
    }
}

impl Disk {
    #[cfg(test)]
    pub(super) fn root_path_for_test(&self) -> &Path {
        &self.root
    }

    pub(super) fn open(
        base: &Path,
        scope: String,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self> {
        if !base.is_absolute() || key.iter().all(|b| *b == 0) {
            return Err(Error::Invalid);
        }
        fs::create_dir_all(base)?;
        let root = base.join(&scope);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(err) = builder.create(&root)
            && err.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Error::Storage);
        }
        if !fs::symlink_metadata(&root)?.is_dir() {
            return Err(Error::Storage);
        }
        let path = root.join("owner.lock");
        regular(&path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.try_lock().map_err(|_| Error::Busy)?;
        Ok(Self {
            root,
            key,
            scope,
            _guard: file,
        })
    }

    fn seal(&self, label: &str, bytes: &[u8]) -> Result<Vec<u8>> {
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref())
            .map_err(|_| Error::Invalid)?;
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let aad = format!("ferrex/offline/1/{}/{label}", self.scope);
        let payload = Payload {
            msg: bytes,
            aad: aad.as_bytes(),
        };
        let mut out = nonce.to_vec();
        out.extend(
            cipher
                .encrypt(&nonce, payload)
                .map_err(|_| Error::Storage)?,
        );
        Ok(out)
    }

    fn unseal(&self, label: &str, bytes: &[u8]) -> Result<Vec<u8>> {
        if bytes.len() < OVERHEAD as usize {
            return Err(Error::Damaged);
        }
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref())
            .map_err(|_| Error::Invalid)?;
        let aad = format!("ferrex/offline/1/{}/{label}", self.scope);
        cipher
            .decrypt(
                Nonce::from_slice(&bytes[..12]),
                Payload {
                    msg: &bytes[12..],
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| Error::Damaged)
    }

    pub(super) fn store(&self, name: &str, bytes: &[u8]) -> Result<()> {
        if bytes.len() as u64 > RECORD_LIMIT {
            return Err(Error::Quota);
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&self.seal(name, bytes)?)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join(name))
            .map_err(|_| Error::Storage)?;
        Ok(())
    }

    pub(super) fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = self.root.join(name);
        if !regular(&path)? {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        File::open(&path)?
            .take(RECORD_LIMIT + OVERHEAD + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > RECORD_LIMIT + OVERHEAD {
            return Err(Error::Damaged);
        }
        self.unseal(name, &bytes).map(Some)
    }

    pub(super) fn received(&self, id: &str, len: u64) -> Result<u64> {
        let path = self.root.join(format!("{id}.data"));
        if !regular(&path)? {
            return Ok(0);
        }
        let count = fs::metadata(path)?.len();
        let total = len + len.div_ceil(BLOCK) * OVERHEAD;
        if count > total {
            return Err(Error::Damaged);
        }
        if count == total {
            return Ok(len);
        }
        // A torn final block is discarded on the next append.
        Ok((count / (BLOCK + OVERHEAD)) * BLOCK)
    }

    pub(super) fn append(
        &self,
        id: &str,
        len: u64,
        offset: u64,
        bytes: &[u8],
    ) -> Result<u64> {
        if offset >= len
            || !offset.is_multiple_of(BLOCK)
            || bytes.len() as u64 != BLOCK.min(len - offset)
            || self.received(id, len)? != offset
        {
            return Err(Error::Invalid);
        }
        let part = offset / BLOCK;
        let sealed = self.seal(&format!("{id}/block/{part}"), bytes)?;
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.root.join(format!("{id}.data")))?;
        f.set_len(part * (BLOCK + OVERHEAD))?;
        f.seek(SeekFrom::End(0))?;
        f.write_all(&sealed)?;
        let end = offset + bytes.len() as u64;
        if end == len || part % 16 == 15 {
            f.sync_data()?;
        }
        Ok(end)
    }

    pub(super) fn read(
        &self,
        id: &str,
        len: u64,
        offset: u64,
        count: u32,
    ) -> Result<Vec<u8>> {
        let end = offset.checked_add(count.into()).ok_or(Error::Invalid)?;
        if count == 0 || u64::from(count) > BLOCK || end > len {
            return Err(Error::Invalid);
        }
        if self.received(id, len)? != len {
            return Err(Error::Incomplete);
        }
        let mut f = File::open(self.root.join(format!("{id}.data")))?;
        let mut out = Vec::with_capacity(count as usize);
        for part in offset / BLOCK..=(end - 1) / BLOCK {
            let first = part * BLOCK;
            let size = BLOCK.min(len - first);
            let mut bytes = vec![0; (size + OVERHEAD) as usize];
            f.seek(SeekFrom::Start(part * (BLOCK + OVERHEAD)))?;
            f.read_exact(&mut bytes)?;
            let clear = self.unseal(&format!("{id}/block/{part}"), &bytes)?;
            out.extend_from_slice(
                &clear[offset.saturating_sub(first) as usize
                    ..(end - first).min(size) as usize],
            );
        }
        Ok(out)
    }

    pub(super) fn remove(&self, name: &str) -> Result<()> {
        let path = self.root.join(name);
        if regular(&path)? {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub(super) fn remove_item(&self, id: &str) -> Result<()> {
        for suffix in ["data", "info", "cover", "words"] {
            self.remove(&format!("{id}.{suffix}"))?;
        }
        Ok(())
    }
}
