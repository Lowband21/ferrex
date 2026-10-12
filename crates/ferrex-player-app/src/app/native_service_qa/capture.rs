//! UI-renderer capture only. The compositor's video plane is not in this PNG.
use iced::window;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const PNG_BYTES: usize = 16 * 1024 * 1024;
const RGBA_BYTES: usize = 3840 * 2400 * 4;

struct BoundedBytes(Vec<u8>);
impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > PNG_BYTES {
            return Err(io::Error::other("QA PNG byte bound"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|_| "preserve previous QA evidence")?;
    file.write_all(bytes).map_err(|_| "write QA evidence")?;
    file.sync_all().map_err(|_| "flush QA evidence".into())
}

pub(super) fn save(
    output: &Path,
    name: &'static str,
    shot: window::Screenshot,
) -> Result<Value, String> {
    let expected = (shot.size.width as usize)
        .checked_mul(shot.size.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("QA capture extent overflow")?;
    if shot.size.width == 0
        || shot.size.height == 0
        || shot.size.width > 3840
        || shot.size.height > 2400
        || expected > RGBA_BYTES
        || shot.rgba.len() != expected
    {
        return Err("QA capture extent/byte bound".into());
    }
    let mut bytes = BoundedBytes(Vec::new());
    {
        let mut encoder =
            png::Encoder::new(&mut bytes, shot.size.width, shot.size.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| "QA PNG header")?;
        writer
            .write_image_data(&shot.rgba)
            .map_err(|_| "QA PNG encoding/bound")?;
        writer.finish().map_err(|_| "QA PNG finish")?;
    }
    private_file(&output.join(name), &bytes.0)?;
    Ok(
        json!({"file":name,"bytes":bytes.0.len(),"sha256":format!("{:x}",Sha256::digest(&bytes.0)),
        "width":shot.size.width,"height":shot.size.height,"scale":shot.scale_factor,
        "boundary":"normal window UI renderer; excludes composited video pixels"}),
    )
}
