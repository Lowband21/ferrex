use globset::{Glob, GlobMatcher};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

use crate::error::Result;

#[derive(Debug, Default)]
pub(in crate::domain::scan) struct IgnoreRules {
    configured: Vec<GlobMatcher>,
    jellyfin: Vec<Gitignore>,
    empty_marker: bool,
    plex: Vec<PlexIgnore>,
}

#[derive(Debug)]
struct PlexIgnore {
    directory: PathBuf,
    patterns: Vec<(bool, GlobMatcher)>,
}

pub(in crate::domain::scan) fn is_scan_sidecar(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                ".ignore"
                    | ".plexignore"
                    | ".plexmatch"
                    | ".ferrex-episode-order"
                    | ".ferrex-embedded-episodes"
            ) || name.ends_with(".ferrex.json")
                || path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("nfo"))
        })
}

pub(in crate::domain::scan) fn is_ignore_marker(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                ".ignore"
                    | ".plexignore"
                    | ".ferrex-episode-order"
                    | ".ferrex-embedded-episodes"
            )
        })
}

/// Folders that computers make for themselves: recycle bins, old versions of
/// files, small copies of pictures and films, and what a disk needs.
const FOR_COMPUTERS: [&str; 8] = [
    "lost+found",
    "System Volume Information",
    "$RECYCLE.BIN",
    "#recycle",
    "#snapshot",
    "@eaDir",
    "@Recycle",
    "@Recently-Snapshot",
];

/// Whether a file or folder with this name is hidden from people. Nobody
/// chooses such a folder for a library, and no scan looks into it.
pub fn is_hidden(name: &str) -> bool {
    let mut names = FOR_COMPUTERS.iter();
    name.starts_with('.') || names.any(|one| one.eq_ignore_ascii_case(name))
}

/// Whether something in a library is hidden or lies in a hidden folder. The
/// library itself may well be in one.
pub(in crate::domain::scan) fn is_hidden_in(
    library: &Path,
    path: &Path,
) -> bool {
    path.strip_prefix(library).is_ok_and(|inside| {
        inside.iter().any(|name| is_hidden(&name.to_string_lossy()))
    })
}

/// Whether this is the folder of a Blu-ray. It holds its film in pieces, among
/// trailers and menus. None of the pieces is something to list.
pub(in crate::domain::scan) fn is_blu_ray(folder: &Path) -> bool {
    let name = folder.file_name();
    name.is_some_and(|name| name.eq_ignore_ascii_case("BDMV"))
}

fn compile_glob(pattern: &str) -> Option<GlobMatcher> {
    match Glob::new(pattern) {
        Ok(glob) => Some(glob.compile_matcher()),
        Err(error) => {
            tracing::warn!(pattern, %error, "skipping invalid scanner ignore pattern");
            None
        }
    }
}

impl IgnoreRules {
    pub(in crate::domain::scan) async fn load(
        root: &Path,
        directory: &Path,
        configured: &[String],
    ) -> Result<Self> {
        let mut rules = Self {
            configured: configured
                .iter()
                .filter_map(|pattern| compile_glob(pattern))
                .collect(),
            ..Self::default()
        };
        for ancestor in directory
            .ancestors()
            .take_while(|path| path.starts_with(root))
        {
            if let Some(contents) =
                read_rules(&ancestor.join(".ignore")).await?
            {
                if contents.is_empty() {
                    rules.empty_marker = true;
                    return Ok(rules);
                }
                {
                    let mut builder = GitignoreBuilder::new(ancestor);
                    for line in contents.lines() {
                        if let Err(error) = builder.add_line(None, line) {
                            tracing::warn!(path = %ancestor.display(), %error, "skipping invalid .ignore pattern");
                        }
                    }
                    match builder.build() {
                        Ok(matcher) => rules.jellyfin.push(matcher),
                        Err(error) => {
                            tracing::warn!(path = %ancestor.display(), %error, "could not compile .ignore")
                        }
                    }
                }
            }
            if let Some(contents) =
                read_rules(&ancestor.join(".plexignore")).await?
            {
                let patterns = contents
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && !line.starts_with('#'))
                    .filter_map(|line| {
                        let local_basename =
                            ancestor != root && !line.contains('/');
                        let glob = compile_glob(line.trim_start_matches('/'))?;
                        Some((local_basename, glob))
                    })
                    .collect();
                rules.plex.push(PlexIgnore {
                    directory: ancestor.to_path_buf(),
                    patterns,
                });
            }
        }
        Ok(rules)
    }

    pub(in crate::domain::scan) fn excludes(
        &self,
        root: &Path,
        path: &Path,
        is_dir: bool,
    ) -> bool {
        let folders = path.ancestors().skip(usize::from(!is_dir));
        folders.take_while(|folder| *folder != root).any(is_blu_ray)
            || self.names(root, path, is_dir)
    }

    /// Whether somebody wrote a rule that leaves this out.
    pub(in crate::domain::scan) fn names(
        &self,
        root: &Path,
        path: &Path,
        is_dir: bool,
    ) -> bool {
        if self.empty_marker {
            return true;
        }
        for candidate in
            path.ancestors().take_while(|candidate| *candidate != root)
        {
            let Ok(relative) = candidate.strip_prefix(root) else {
                break;
            };
            let directory = is_dir || candidate != path;
            if let Some(ancestor_rules) = self.jellyfin.iter().find(|matcher| {
                candidate != matcher.path()
                    && candidate.starts_with(matcher.path())
            }) && ancestor_rules.matched(candidate, directory).is_ignore()
            {
                return true;
            }
            if self.configured.iter().any(|glob| {
                matches_path(glob, relative, directory)
                    || matches_path(glob, candidate, directory)
            }) {
                return true;
            }
            if self
                .plex
                .iter()
                .any(|rules| rules.excludes(candidate, directory))
            {
                return true;
            }
        }
        false
    }
}

impl PlexIgnore {
    fn excludes(&self, path: &Path, directory: bool) -> bool {
        let Ok(relative) = path.strip_prefix(&self.directory) else {
            return false;
        };
        if relative.as_os_str().is_empty() {
            return false;
        }
        self.patterns.iter().any(|(local_basename, glob)| {
            (!local_basename || relative.components().count() == 1)
                && matches_path(glob, relative, directory)
        })
    }
}

fn matches_path(glob: &GlobMatcher, path: &Path, directory: bool) -> bool {
    glob.is_match(path)
        || (directory && glob.is_match(format!("{}/", path.display())))
}

async fn read_rules(path: &Path) -> Result<Option<String>> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if !metadata.is_file() => return Ok(None),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    }
    const MAX_RULE_BYTES: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(MAX_RULE_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_RULE_BYTES {
        return Err(crate::error::MediaError::InvalidMedia(
            "scan ignore file exceeds one MiB".into(),
        ));
    }
    Ok(Some(
        String::from_utf8_lossy(&bytes)
            .trim_start_matches('\u{feff}')
            .to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycle_bins_are_hidden_and_films_with_odd_names_are_not() {
        for name in [
            ".recycle",
            "#recycle",
            "@Recycle",
            "$Recycle.Bin",
            "@eaDir",
            "lost+found",
        ] {
            assert!(is_hidden(name), "{name}");
        }
        for name in ["#Alive (2020)", "$9.99 (2008)", "Lost and Found (1979)"] {
            assert!(!is_hidden(name), "{name}");
        }
        let library = Path::new("/home/anna/.media/films");
        assert!(!is_hidden_in(library, &library.join("Heat/heat.mkv")));
        assert!(is_hidden_in(library, &library.join("#recycle/heat.mkv")));
    }

    #[tokio::test]
    async fn inherited_rules_keep_each_files_scope() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let show = root.join("Series");
        let season = show.join("Season 1");
        tokio::fs::create_dir_all(&season).await?;
        tokio::fs::write(root.join(".plexignore"), b"*-preview.mkv\n").await?;
        tokio::fs::write(
            show.join(".plexignore"),
            b"private-*.mkv\nSeason 1/removed.mkv\n",
        )
        .await?;
        tokio::fs::write(root.join(".ignore"), b"skip-this/\n").await?;

        let rules = IgnoreRules::load(root, &season, &[]).await?;
        assert!(rules.excludes(
            root,
            &season.join("episode-preview.mkv"),
            false
        ));
        assert!(rules.excludes(root, &season.join("removed.mkv"), false));
        assert!(!rules.excludes(
            root,
            &season.join("private-episode.mkv"),
            false
        ));
        assert!(rules.excludes(
            root,
            &season.join("skip-this/episode.mkv"),
            false
        ));

        assert!(rules.excludes(
            root,
            &show.join("BDMV/STREAM/00001.m2ts"),
            false
        ));

        tokio::fs::write(season.join(".ignore"), b"").await?;
        let rules = IgnoreRules::load(root, &season, &[]).await?;
        assert!(rules.excludes(root, &season.join("episode.mkv"), false));
        tokio::fs::remove_file(season.join(".ignore")).await?;
        let rules = IgnoreRules::load(root, &season, &[]).await?;
        assert!(!rules.excludes(root, &season.join("episode.mkv"), false));
        Ok(())
    }
}
