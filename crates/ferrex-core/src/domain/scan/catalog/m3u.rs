//! M3U is an ordered set of references, never a second file discovery path.
//! The only file opened here is the playlist itself. Each referenced path
//! still has to match a catalog binding in the same root and library.
use super::{clean, path};
use crate::api::types::catalog::PLAYLIST_LIMIT;
use std::path::{Component, Path, PathBuf};

pub(crate) struct Import {
    pub name: String,
    pub paths: Vec<String>,
    pub skipped: u64,
}

pub(crate) fn matches(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        s.eq_ignore_ascii_case("m3u") || s.eq_ignore_ascii_case("m3u8")
    })
}

fn resolve(root: &Path, directory: &Path, line: &str) -> Option<String> {
    if line.len() > 4096
        || line.chars().any(char::is_control)
        || line.contains("://")
        || line.starts_with("//")
        || line.starts_with("\\\\")
    {
        return None;
    }
    let name = line.replace('\\', "/");
    if name.split('/').next()?.contains(':') {
        return None;
    }
    let path = Path::new(&name);
    let (mut resolved, path) = if path.is_absolute() {
        (PathBuf::new(), path.strip_prefix(root).ok()?)
    } else {
        (directory.to_owned(), path)
    };
    for component in path.components() {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::CurDir => {}
            Component::ParentDir if resolved.pop() => {}
            _ => return None,
        }
    }
    if !path::safe_relative(&resolved) {
        return None;
    }
    Some(resolved.to_str()?.to_owned())
}

fn parse(root: &Path, relative: &Path, bytes: &[u8]) -> Option<Import> {
    let source = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}');
    let directory = relative.parent()?;
    let mut name = None;
    let mut paths = Vec::new();
    let mut skipped = 0;
    for line in source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Some(title) = line.strip_prefix("#PLAYLIST:") {
            name = clean(title, 256);
        } else if line.starts_with("#EXT-X-") {
            // A streaming manifest is not a local playlist.
            return None;
        } else if !line.starts_with('#') {
            if let Some(file) = resolve(root, directory, line) {
                if paths.len() >= PLAYLIST_LIMIT {
                    return None;
                }
                paths.push(file);
            } else {
                skipped += 1;
            }
        }
    }
    let name = name.or_else(|| clean(relative.file_stem()?.to_str()?, 256))?;
    Some(Import {
        name,
        paths,
        skipped,
    })
}

pub(crate) async fn read(root: &Path, relative: &Path) -> Option<Import> {
    let bytes = path::read_bounded(root, relative, 4 * 1024 * 1024)
        .await
        .ok()??;
    parse(root, relative, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_windows_paths_and_repeated_entries_stay_in_the_root() {
        let root = Path::new("/media");
        let file = Path::new("Lists/Test.m3u8");
        let data = "\u{feff}#EXTM3U\r\n#PLAYLIST:Test List\r\n#EXTINF:1,Test\r\n\
                    ..\\Music\\a.flac\r\n/media/Music/a.flac\n../../outside\n\
                    https://invalid.test/x\n/other/y\nfile:///etc/passwd\n";
        let found = parse(root, file, data.as_bytes()).unwrap();
        assert_eq!(found.name, "Test List");
        assert_eq!(found.paths, ["Music/a.flac", "Music/a.flac"]);
        assert_eq!(found.skipped, 4);
        assert!(parse(root, file, b"#EXTM3U\n#EXT-X-VERSION:7\n").is_none());
        assert!(parse(root, file, b"\xff").is_none());
    }
}
