//! Resolve only named images in the recording's directory, a recognized
//! disc's album directory, or their immediate artwork subdirectories.
//! Index the listing once. On a share even a missing-file stat is costly.
use super::{
    Artwork, ArtworkSlot, Candidate, IgnoreRules, MediaTools,
    ScannerFileFilterPolicy, Selection, StreamFacts,
    artwork::{MAX_INPUT, normalize},
    is_hidden, music,
    path::{read_bounded, safe_relative},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::OnceCell;

fn extension(path: &Path) -> Option<usize> {
    let ext = path.extension()?.to_str()?;
    ["jpg", "jpeg", "png", "webp", "jpe", "jfif"]
        .iter()
        .position(|e| e.eq_ignore_ascii_case(ext))
}

pub(super) fn image(path: &Path) -> bool {
    extension(path).is_some()
}

fn art_dir(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        matches!(
            n.to_ascii_lowercase().as_str(),
            "art" | "artwork" | "covers" | "scans" | "images"
        )
    })
}

fn shared_rank(path: &Path) -> Option<usize> {
    let name = path.file_stem()?.to_str()?;
    if !name.is_ascii() {
        return None;
    }
    let key = music::field_key(name);
    let key = key.trim_start_matches(|c: char| c.is_ascii_digit());
    [
        "cover",
        "front",
        "folder",
        "album",
        "albumart",
        "albumcover",
        "frontcover",
        "coverfront",
        "albumfront",
        "albumartlarge",
        "poster",
        "artwork",
        "albumartsmall",
    ]
    .iter()
    .position(|v| *v == key)
}

// A stable lookup alias allows a new image, including a spelling or
// extension never seen before, to reach exactly the owning folders.
pub(crate) fn image_dependencies(path: &Path) -> Vec<PathBuf> {
    let mut keys = Vec::new();
    if image(path)
        && let Some(folder) = path.parent()
    {
        if let Some(name) = path.file_stem().and_then(|v| v.to_str()) {
            let stem = name.to_lowercase();
            keys.push(folder.join(format!("{stem}.jpg")));
            for suffix in [
                "-poster", "-cover", ".cover", "-front", "-thumb", "-fanart",
                " - front", " (front)",
            ] {
                if let Some(base) = stem.strip_suffix(suffix) {
                    keys.push(folder.join(format!("{base}.jpg")));
                }
            }
        }
        if art_dir(folder)
            && let Some(parent) = folder.parent()
        {
            keys.push(parent.join("cover.jpg"));
        }
        if shared_rank(path).is_some() {
            keys.push(folder.join("cover.jpg"));
        }
    }
    keys
}

#[derive(Default)]
pub(super) struct Index {
    names: HashMap<String, Vec<PathBuf>>,
    shared: Vec<(u8, usize, usize, PathBuf)>,
    albums: Arc<HashMap<String, Vec<PathBuf>>>,
    cache: Arc<OnceCell<Selection>>,
}

impl Index {
    pub(super) fn add(&mut self, path: PathBuf) {
        if let Some(name) = path.file_stem().and_then(|v| v.to_str()) {
            self.names
                .entry(name.to_lowercase())
                .or_default()
                .push(path.clone());
        }
        self.add_shared(path, 0);
    }

    fn add_shared(&mut self, path: PathBuf, depth: u8) {
        let Some(ext) = extension(&path) else { return };
        if let Some(name) = path.file_stem().and_then(|v| v.to_str()) {
            Arc::make_mut(&mut self.albums)
                .entry(name.to_lowercase())
                .or_default()
                .push(path.clone());
        }
        let folder = path.parent().filter(|_| depth.is_multiple_of(2));
        let named = folder
            .and_then(Path::file_name)
            .zip(path.file_stem())
            .is_some_and(|(folder, stem)| folder.eq_ignore_ascii_case(stem));
        if let Some(rank) = shared_rank(&path).or_else(|| named.then_some(20)) {
            self.shared.push((depth, rank, ext, path));
        }
    }

    pub(super) async fn collect_shared(
        &mut self,
        root: &Path,
        folder: &Path,
        directories: &[PathBuf],
        filters: &ScannerFileFilterPolicy,
    ) {
        for child in directories.iter().filter(|p| art_dir(p)) {
            self.list(root, child, filters, 1).await;
        }
        if let Some(parent) = music::disc_album(folder) {
            let children = self.list(root, parent, filters, 2).await;
            for child in children {
                self.list(root, &child, filters, 3).await;
            }
        }
        self.shared.sort();
        for paths in Arc::make_mut(&mut self.albums)
            .values_mut()
            .chain(self.names.values_mut())
        {
            paths.sort_by(|a, b| {
                extension(a).cmp(&extension(b)).then_with(|| a.cmp(b))
            });
        }
    }

    async fn list(
        &mut self,
        root: &Path,
        folder: &Path,
        filters: &ScannerFileFilterPolicy,
        depth: u8,
    ) -> Vec<PathBuf> {
        let dir = root.join(folder);
        let mut children = Vec::new();
        if !tokio::fs::canonicalize(&dir).await.is_ok_and(|p| p == dir) {
            return children;
        }
        let Ok(rules) =
            IgnoreRules::load(root, &dir, filters.ignored_path_patterns())
                .await
        else {
            return children;
        };
        let Ok(mut listing) = tokio::fs::read_dir(&dir).await else {
            return children;
        };
        while let Ok(Some(entry)) = listing.next_entry().await {
            let path = folder.join(entry.file_name());
            if (!image(&path) && !art_dir(&path))
                || !safe_relative(&path)
                || is_hidden(&entry.file_name().to_string_lossy())
            {
                continue;
            }
            let Ok(kind) = entry.file_type().await else {
                continue;
            };
            if rules.excludes(root, &entry.path(), kind.is_dir()) {
                continue;
            }
            if kind.is_file() {
                self.add_shared(path, depth);
            } else if depth == 2 && kind.is_dir() && art_dir(&path) {
                children.push(path);
            }
        }
        children
    }

    pub(super) fn files(
        &self,
        file: &Path,
        unique: bool,
        single: bool,
    ) -> Files {
        let mut result = Files {
            shared: self
                .shared
                .iter()
                .take(12)
                .map(|row| row.3.clone())
                .collect(),
            cache: self.cache.clone(),
            albums: self.albums.clone(),
            ..Files::default()
        };
        let collect = |name: &str, output: &mut Vec<PathBuf>| {
            if let Some(paths) = self.names.get(name) {
                output.extend(paths.iter().take(4).cloned());
            }
        };
        for name in [file.file_name(), file.file_stem().filter(|_| unique)]
            .into_iter()
            .flatten()
            .filter_map(|s| s.to_str())
        {
            let name = name.to_lowercase();
            for suffix in ["-poster", "-cover", ".cover", "-front", ""] {
                collect(&format!("{name}{suffix}"), &mut result.track);
            }
            collect(&format!("{name}-thumb"), &mut result.thumb);
            collect(&format!("{name}-fanart"), &mut result.backdrop);
        }
        if single {
            collect("thumb", &mut result.thumb);
            collect("fanart", &mut result.backdrop);
        }
        result
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Files {
    #[serde(skip)]
    albums: Arc<HashMap<String, Vec<PathBuf>>>,
    #[serde(default)]
    named: Vec<PathBuf>,
    track: Vec<PathBuf>,
    shared: Vec<PathBuf>,
    thumb: Vec<PathBuf>,
    backdrop: Vec<PathBuf>,
    // Only the current directory listing may reuse a decoded sidecar.
    #[serde(skip)]
    cache: Arc<OnceCell<Selection>>,
}

async fn select(root: &Path, paths: &[PathBuf]) -> Selection {
    for path in paths {
        if let Ok(Some(bytes)) = read_bounded(root, path, MAX_INPUT).await {
            let selected =
                normalize(bytes, path.to_string_lossy().into_owned(), true)
                    .await;
            if matches!(selected, Selection::Selected(_)) {
                return selected;
            }
        }
    }
    if paths.is_empty() {
        Selection::Absent
    } else {
        Selection::Invalid
    }
}

impl Files {
    pub(super) fn empty(&self) -> bool {
        self.track.is_empty()
            && self.shared.is_empty()
            && self.named.is_empty()
            && self.thumb.is_empty()
            && self.backdrop.is_empty()
    }

    // Match against actual inventory names. A tag is never a pathname.
    // Keep only the chosen candidates if an arrival needs a second pass.
    pub(super) fn match_album(
        &mut self,
        tags: &crate::api::types::catalog::MusicTags,
    ) {
        let Some(album) = &tags.album else { return };
        if self.albums.is_empty() {
            return;
        }
        let credit =
            tags.album_artists.first().or_else(|| tags.artists.first());
        let qualified = credit.map(|v| format!("{v} - {album}"));
        for name in qualified.iter().chain([album]) {
            let key = name.to_lowercase();
            for suffix in ["", " - front", " (front)", "-cover"] {
                if let Some(images) = self.albums.get(&format!("{key}{suffix}"))
                {
                    for image in images.iter().take(4) {
                        if !self.shared.contains(image) && self.named.len() < 8
                        {
                            self.named.push(image.clone());
                        }
                    }
                }
            }
        }
    }

    pub(super) async fn resolve(
        &self,
        slot: ArtworkSlot,
        candidate: &Candidate,
        facts: &mut StreamFacts,
        tools: &MediaTools,
    ) -> Artwork {
        let paths = match slot {
            ArtworkSlot::Cover => &self.track,
            ArtworkSlot::Thumbnail => &self.thumb,
            ArtworkSlot::Backdrop => &self.backdrop,
        };
        let root = &candidate.root;
        let file = &candidate.relative;
        let mut art = Artwork {
            slot,
            selection: select(root, paths).await,
            dependencies: paths.clone(),
        };
        if slot != ArtworkSlot::Cover {
            return art;
        }
        art.dependencies.extend(self.shared.iter().cloned());
        art.dependencies.extend(self.named.iter().cloned());
        for dir in file.parent().into_iter().chain(music::disc_parent(file)) {
            art.dependencies.push(dir.join("cover.jpg"));
            let music = &facts.notes.music;
            if let Some(album) = &music.album
                && !album.contains(['/', '\\'])
            {
                art.dependencies
                    .push(dir.join(format!("{}.jpg", album.to_lowercase())));
                if let Some(artist) = music
                    .album_artists
                    .first()
                    .or_else(|| music.artists.first())
                    && !artist.contains(['/', '\\'])
                {
                    art.dependencies.push(dir.join(
                        format!("{artist} - {album}.jpg").to_lowercase(),
                    ));
                }
            }
            if let Some(name) = dir.file_name().and_then(|s| s.to_str()) {
                art.dependencies
                    .push(dir.join(format!("{}.jpg", name.to_lowercase())));
            }
        }
        for name in [
            file.file_name(),
            file.file_stem().filter(|_| candidate.unique_stem),
        ]
        .into_iter()
        .flatten()
        .filter_map(|s| s.to_str())
        {
            art.dependencies.push(
                file.with_file_name(format!("{}.jpg", name.to_lowercase())),
            );
        }
        if matches!(art.selection, Selection::Selected(_)) {
            facts.notes.embedded_cover = None;
            return art;
        }
        // A file's own picture takes precedence over a generic image in
        // a shared folder. Never fall back to the first arbitrary JPEG.
        let own = tools.music_picture(candidate, facts).await;
        if matches!(own, Selection::Selected(_) | Selection::Retained) {
            art.selection = own;
            return art;
        }
        let named = select(root, &self.named).await;
        if matches!(named, Selection::Selected(_)) {
            art.selection = named;
            return art;
        }
        let shared =
            self.cache.get_or_init(|| select(root, &self.shared)).await;
        if matches!(shared, Selection::Selected(_)) {
            art.selection = shared.clone();
        } else if matches!(shared, Selection::Invalid)
            || matches!(own, Selection::Invalid)
            || matches!(named, Selection::Invalid)
        {
            art.selection = Selection::Invalid;
        }
        art
    }
}
