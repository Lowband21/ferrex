//! What the folders of another program are called here.
//!
//! Such a program often runs in a container, or on another machine, and
//! calls the same folder something else. Where a few of its files lie here
//! tells which folder is which.

use ferrex_core::{
    domain::{
        media::tv_parser::TvParser,
        scan::{
            actors::{
                folder::{is_beside_a_title, is_hidden},
                is_media_file_path,
            },
            orchestration::scan_cursor::{as_it_lies, normalize_path},
        },
    },
    types::{Library, LibraryId, library::LibraryType},
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// So many files are looked for in every place that comes into question.
const SAMPLES: usize = 12;
/// How many of the last folders of a path may be the same here as there.
const DEEPEST: usize = 3;
/// So much of the end of a path is looked for in the libraries.
const LONGEST_END: usize = 8;
/// Files that come with a video have such endings.
const BESIDE: &[&str] =
    &["ass", "idx", "nfo", "srt", "ssa", "sub", "sup", "vtt"];

/// What each folder of a program is called here. An empty name keeps the
/// folder out of Ferrex.
pub(super) type Folders = BTreeMap<String, String>;

/// A file of the program.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct OnDisk {
    pub path: String,
    /// How long it is. Two versions of a title can have the same name.
    pub size: Option<i64>,
}

/// What stands between two folders on the machine that a path is from.
fn between(path: &str) -> impl Fn(char) -> bool + Copy + use<> {
    let windows = !path.starts_with('/');
    move |letter| letter == '/' || (windows && letter == '\\')
}

/// The folders of a path, however the machine writes them that it is on.
pub(super) fn parts(path: &str) -> Vec<&str> {
    let parts = path.split(between(path));
    parts.filter(|part| !part.is_empty()).collect()
}

/// The folder that is left of a path without its last parts. It is never all
/// of a disk or of a machine.
fn above(path: &str, last: usize) -> Option<&str> {
    let between = between(path);
    let mut folder = path.trim_end_matches(between);
    for _ in 0..last {
        folder = &folder[..folder.rfind(between)?];
        folder = folder.trim_end_matches(between);
    }
    // A drive or another machine comes first.
    let elsewhere = !folder.starts_with('/') || folder.starts_with("//");
    (parts(folder).len() > usize::from(elsewhere)).then_some(folder)
}

/// Whether a path is one of a file, as far as its ending tells.
pub(super) fn is_file(path: &str) -> bool {
    let path = Path::new(path);
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    is_media_file_path(path) || BESIDE.contains(&&*ending.to_lowercase())
}

/// Whether a folder has a season of a series in it, as far as its name tells.
pub(super) fn is_season(name: &str) -> bool {
    TvParser::parse_season_folder(name).is_some()
}

/// Whether the title of a folder is that of the folder around it.
fn is_part(name: &str) -> bool {
    is_season(name) || is_beside_a_title(name)
}

/// The folder of a program that the title of a path lies in, and what the
/// title is called there, as far as the path tells: `/tv` and `Dark` for
/// `/tv/Dark/Season 1/Dark S01E01.mkv`.
pub(super) fn title_of(path: &str) -> Option<(&str, &str)> {
    let all = parts(path);
    let is_file = is_file(path);
    let mut folders = all.len() - usize::from(is_file);
    while folders > 1 && is_part(all[folders - 1]) {
        folders -= 1;
    }
    let folder = || above(path, all.len() - folders.checked_sub(1)?);
    if let Some(folder) = folder() {
        return Some((folder, all[folders - 1]));
    }
    // A film can lie there without a folder of its own.
    is_file.then(|| Some((above(path, 1)?, *all.last()?)))?
}

/// What comes after `folder` in a path, if it lies in there.
pub(super) fn below<'a>(path: &'a str, folder: &str) -> Option<Vec<&'a str>> {
    // A machine with drives does not tell large letters from small ones.
    let same = |one: &str, other: &str| {
        one == other
            || (!folder.starts_with('/') && one.eq_ignore_ascii_case(other))
    };
    let (path, folder) = (parts(path), parts(folder));
    let inside = path.len() >= folder.len()
        && path
            .iter()
            .zip(&folder)
            .all(|(one, other)| same(one, other));
    // Nobody gets out of a folder this way.
    let honest = !path.iter().any(|part| matches!(*part, "." | ".."));
    (inside && honest).then(|| path[folder.len()..].to_vec())
}

fn join(folder: &Path, rest: &[&str]) -> PathBuf {
    let mut path = folder.to_path_buf();
    path.extend(rest);
    path
}

/// Where a path leads, also if the end of it is not there any more.
pub(super) fn without_links(path: &Path) -> PathBuf {
    let real = path.ancestors().find(|one| one.exists()).and_then(|there| {
        let real = normalize_path(there).ok()?;
        let rest = path.strip_prefix(there).ok()?;
        Some(Path::new(&real).iter().chain(rest).collect())
    });
    real.unwrap_or_else(|| path.to_path_buf())
}

/// Where a path of the program is here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Place {
    Here(PathBuf),
    /// Somebody chose to keep it out of Ferrex.
    LeftOut,
    /// Nobody knows what that is called here.
    Unknown,
}

/// The nearest known folder around a path of the program, with its name
/// here.
pub(super) fn nearest<'a>(
    folders: &'a Folders,
    path: &str,
) -> Option<(&'a String, &'a String)> {
    let around = folders.iter();
    let around = around.filter(|(there, _)| below(path, there).is_some());
    around.max_by_key(|(there, _)| parts(there).len())
}

/// Finds a path of the program here. The nearest known folder around it
/// counts.
pub(super) fn place(folders: &Folders, path: &str) -> Place {
    let Some((there, here)) = nearest(folders, path) else {
        return Place::Unknown;
    };
    if here.is_empty() {
        return Place::LeftOut;
    }
    let rest = below(path, there).unwrap_or_default();
    Place::Here(join(Path::new(here), &rest))
}

/// Finds out what a folder there is called here. `files` are some that lie in
/// it, and `libraries` the folders of the libraries here. `alone` says that
/// the program has no other folder, and `taken` are the places that other
/// programs fill.
///
/// If the files fit two places as well, the names decide. If they do not
/// either, it gives none, and somebody is asked. It looks for every file on
/// the disk, so it can take a while.
pub(super) fn guess(
    there: &str,
    alone: bool,
    files: &[OnDisk],
    libraries: &[PathBuf],
    taken: &[PathBuf],
) -> Option<PathBuf> {
    let files = files.iter();
    let files = files.filter_map(|one| Some((below(&one.path, there)?, one)));
    let files: Vec<_> = files.filter(|(rest, _)| !rest.is_empty()).collect();
    if files.is_empty() {
        return by_name(there, alone, libraries, taken);
    }
    // Some from everywhere in the list, since the newest may not be here.
    let step = files.len().div_ceil(SAMPLES);
    let samples: Vec<_> = files.iter().step_by(step).collect();
    // How many are the very same, and how many have at least the same name.
    let hits = |place: &Path| {
        let here = samples.iter().filter_map(|(rest, file)| {
            let here = join(place, rest).metadata().ok()?;
            Some(i64::try_from(here.len()).ok() == file.size)
        });
        let here: Vec<bool> = here.collect();
        (here.iter().filter(|same| **same).count(), here.len())
    };
    let places = places(there, libraries).into_iter();
    let found = places.map(|place| (hits(&place), place));
    let found: Vec<_> = found.filter(|((_, any), _)| *any > 0).collect();
    let most = found.iter().map(|(hits, _)| *hits).max()?;
    let best = found.into_iter().filter(|(hits, _)| *hits == most);
    let best: Vec<_> = best.map(|(_, place)| place).collect();
    match &best[..] {
        [only] => Some(only.clone()),
        several => by_name(there, false, several, taken),
    }
}

/// The places that a folder there can be, each of them once, however many
/// links lead to it.
fn places(there: &str, libraries: &[PathBuf]) -> Vec<PathBuf> {
    let mut places = libraries.to_vec();
    let ends = parts(there);
    for library in libraries {
        // It may have one folder for films and series together.
        let above = library.ancestors().skip(1);
        let above = above.filter(|one| one.parent().is_some());
        places.extend(above.map(Path::to_path_buf));
        // Or it only fills a part of a library.
        for depth in 1..=ends.len().min(DEEPEST) {
            places.push(join(library, &ends[ends.len() - depth..]));
        }
    }
    // Both may be on the same machine.
    if there.starts_with('/') {
        places.push(PathBuf::from(there));
    }
    let mut known = Vec::new();
    places.retain(|place| {
        let Ok(real) = place.canonicalize() else {
            return false;
        };
        let new = !known.contains(&real);
        if new {
            known.push(real);
        }
        new
    });
    places
}

/// Without files that tell, only names are left. Two programs may call their
/// folders the same, each in a container of its own, so a place that another
/// one fills is no answer.
fn by_name(
    there: &str,
    alone: bool,
    places: &[PathBuf],
    taken: &[PathBuf],
) -> Option<PathBuf> {
    let last = parts(there).last()?.to_lowercase();
    let mut same = places.iter().filter(|place| {
        let name = place.file_name().unwrap_or_default();
        name.to_string_lossy().to_lowercase() == last
    });
    let exact = places.iter().find(|place| *place == Path::new(there));
    let found = match (exact, same.next(), same.next(), places) {
        (Some(only), ..) | (_, Some(only), None, _) => only,
        (_, None, _, [only]) if alone => only,
        _ => return None,
    };
    (!taken.contains(found)).then(|| found.clone())
}

/// Where a path ends here in the same way as there.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SameEnd {
    pub spots: Vec<Spot>,
    /// How many of its last folders and files are the same.
    pub parts: usize,
    /// Whether it can only be this place.
    pub is_only: bool,
    /// What the folder around it is called there and here then. A disk as a
    /// whole has no name.
    pub names: Option<(String, String)>,
}

/// A place in one of the libraries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spot {
    pub library: LibraryId,
    /// What the library has in it.
    pub holds: LibraryType,
    /// Which folder of the library it lies in.
    pub root: u16,
    /// Below that folder as somebody entered it.
    pub path: PathBuf,
    /// Without links on the way, as the scanner writes it down.
    pub stored: PathBuf,
    /// The folder of the title, or the file if it has none. The scanner
    /// looks at all of it at once.
    pub title: PathBuf,
}

impl Spot {
    /// What the title is called that the path is of. That can be a folder
    /// deeper in the library than the one that the scanner looks at, as in
    /// `4k/Heat`.
    pub fn name(&self, is_file: bool) -> String {
        let library = self.title.parent().unwrap_or(&self.title);
        let rest = self.path.strip_prefix(library).unwrap_or(&self.path);
        let names = rest.iter().map(|name| name.to_string_lossy());
        let mut names: Vec<_> = names.collect();
        if is_file && names.len() > 1 {
            names.pop();
        }
        while names.len() > 1 && names.last().is_some_and(|n| is_part(n)) {
            names.pop();
        }
        names.pop().unwrap_or_default().into_owned()
    }
}

/// The folders of all libraries.
#[derive(Debug)]
pub(super) struct Shelves(Vec<Shelf>);

#[derive(Debug)]
struct Shelf {
    library: LibraryId,
    holds: LibraryType,
    root: u16,
    /// As somebody entered it.
    folder: PathBuf,
    /// Without links on the way.
    real: PathBuf,
}

impl Shelf {
    /// A place below the folder. All of the folder is no place in it, nor is
    /// anything that scans leave out, such as `.recycle`.
    fn spot(&self, rest: &Path) -> Option<Spot> {
        let rest = as_it_lies(&self.folder, rest);
        if rest.iter().any(|name| is_hidden(&name.to_string_lossy())) {
            return None;
        }
        let title = rest.iter().next()?;
        Some(Spot {
            library: self.library,
            holds: self.holds,
            root: self.root,
            title: self.folder.join(title),
            path: self.folder.join(&rest),
            stored: self.real.join(&rest),
        })
    }
}

impl Shelves {
    /// Looks the folders up on the disk.
    pub fn of(libraries: &[Library]) -> Self {
        let libraries = libraries.iter().filter(|library| library.enabled);
        let shelves = libraries.flat_map(|library| {
            let folders = (0..).zip(&library.paths);
            folders.filter_map(move |(root, folder)| {
                Some(Shelf {
                    library: library.id,
                    holds: library.library_type,
                    root,
                    folder: folder.clone(),
                    real: normalize_path(folder).ok()?.into(),
                })
            })
        });
        Self(shelves.collect())
    }

    /// Finds a path in the libraries, however the two are written. All of a
    /// library is no place in it.
    pub fn find(&self, path: &Path) -> Vec<Spot> {
        let lies = |shelf: &Shelf, path: &Path| {
            let rest = path.strip_prefix(&shelf.folder);
            let rest = rest.or_else(|_| path.strip_prefix(&shelf.real));
            rest.ok().map(Path::to_path_buf)
        };
        let mut spots = self.spots(|shelf| lies(shelf, path));
        if spots.is_empty() {
            let real = without_links(path);
            spots = self.spots(|shelf| lies(shelf, &real));
        }
        spots
    }

    /// Whether a path is all of a library, or more than that.
    pub fn is_whole(&self, path: &Path) -> bool {
        self.0.iter().any(|shelf| {
            shelf.folder.starts_with(path) || shelf.real.starts_with(path)
        })
    }

    fn spots(&self, rest: impl Fn(&Shelf) -> Option<PathBuf>) -> Vec<Spot> {
        let mut spots: Vec<Spot> = Vec::new();
        for shelf in &self.0 {
            if spots.iter().any(|spot| spot.library == shelf.library) {
                continue;
            }
            let rest = rest(shelf);
            spots.extend(rest.and_then(|rest| shelf.spot(&rest)));
        }
        spots
    }

    /// Finds a path whose beginning nobody knows here. What counts is the
    /// longest end of it that is there.
    pub fn by_end(&self, path: &str) -> SameEnd {
        let all = parts(path);
        for parts in (1..=all.len().min(LONGEST_END)).rev() {
            let end: PathBuf = all[all.len() - parts..].iter().collect();
            let there = self.0.iter().filter_map(|shelf| {
                let spot = shelf.spot(&end)?;
                let about = spot.path.metadata().ok()?;
                Some((shelf, spot, about.is_dir()))
            });
            let there: Vec<_> = there.collect();
            let Some((shelf, first, is_folder)) = there.first() else {
                continue;
            };
            // Two libraries can share a folder, and then it is one place.
            let same = |(_, spot, _): &(&Shelf, Spot, bool)| {
                spot.stored == first.stored
            };
            // Many files have the same name, each in a folder of its own.
            let is_only = there.iter().all(same) && (parts > 1 || *is_folder);
            let here = shelf.folder.to_str().filter(|_| is_only);
            let names = above(path, parts).zip(here);
            return SameEnd {
                parts,
                is_only,
                names: names.map(|(a, b)| (a.to_owned(), b.to_owned())),
                spots: there.into_iter().map(|(_, spot, _)| spot).collect(),
            };
        }
        SameEnd::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::types::library::{LibraryLikeMut, LibraryType};
    use std::{fs, slice};

    fn folders(all: &[(&str, &str)]) -> Folders {
        let all = all.iter().map(|(a, b)| ((*a).into(), (*b).into()));
        all.collect()
    }

    fn lies(there: &str, file: &str, size: Option<i64>) -> OnDisk {
        let path = format!("{there}/{file}");
        OnDisk { path, size }
    }

    #[test]
    fn a_path_there_is_found_here() {
        let known = folders(&[
            ("/data/films", "/srv/films"),
            ("/data/films/4k", "/mnt/uhd"),
            ("/data/test", ""),
            ("D:\\Series", "/srv/series"),
        ]);
        let here = |path: &str| Place::Here(path.into());
        for (there, expected) in [
            ("/data/films/Heat (1995)", here("/srv/films/Heat (1995)")),
            (
                "/data/films/4k/Heat/Heat.mkv",
                here("/mnt/uhd/Heat/Heat.mkv"),
            ),
            ("/data/films/", here("/srv/films")),
            ("/data/films2/Heat", Place::Unknown),
            ("/data/test/Heat", Place::LeftOut),
            (
                "d:\\series\\Dark\\S01/e.mkv",
                here("/srv/series/Dark/S01/e.mkv"),
            ),
            ("/data/films/AC\\DC", here("/srv/films/AC\\DC")),
            ("/data/films/../../etc/passwd", Place::Unknown),
        ] {
            assert_eq!(place(&known, there), expected, "{there}");
        }
    }

    #[test]
    fn a_path_tells_which_folder_its_title_is_in() {
        for (path, folder, title) in [
            ("/movies/Heat (1995)/heat.mkv", "/movies", "Heat (1995)"),
            ("/data/tv/Dark/Season 1/a.mkv", "/data/tv", "Dark"),
            ("/tv/Dark/Specials/", "/tv", "Dark"),
            ("/movies/heat.mkv", "/movies", "heat.mkv"),
            ("/movies/Heat/heat.en.srt", "/movies", "Heat"),
            ("/movies/Heat/Subs/en.srt", "/movies", "Heat"),
            ("/movies/Heat/Extras/making.mkv", "/movies", "Heat"),
            ("/movies/4k/Heat/heat.mkv", "/movies/4k", "Heat"),
            (r"D:\Films\Heat\heat.mkv", r"D:\Films", "Heat"),
            (r"\\nas\films\Heat", r"\\nas\films", "Heat"),
        ] {
            assert_eq!(title_of(path), Some((folder, title)), "{path}");
        }
        for path in ["/heat.mkv", "/movies", r"D:\Heat", r"\\nas\films", "/"] {
            assert_eq!(title_of(path), None, "{path}");
        }
    }

    #[test]
    fn the_end_of_a_path_tells_where_it_is() {
        let disk = tempfile::tempdir().unwrap();
        let disk = disk.path().canonicalize().unwrap();
        let (films, uhd) = (disk.join("films"), disk.join("uhd"));
        let put = |path: PathBuf| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        };
        put(films.join("Heat (1995)/heat.mkv"));
        put(films.join("alone.mkv"));
        // A Mac writes this name in the other way.
        put(films.join("Ame\u{301}lie/a.mkv"));
        put(uhd.join("Heat (1995)/uhd.mkv"));
        let kind = LibraryType::Movies;
        let library = |folders: &[&PathBuf]| {
            let folders = folders.iter().map(|one| (*one).clone()).collect();
            Library::new("Films".into(), kind, folders)
        };
        let shelves = Shelves::of(&[library(&[&films]), library(&[&uhd])]);
        let find = |path: &str| {
            let found = shelves.by_end(path);
            let spots = found.spots.iter().map(|spot| spot.path.clone());
            let names = found.names.map(|(there, here)| (there, here.into()));
            (spots.collect::<Vec<_>>(), names)
        };
        let known = |there: &str, here: &PathBuf| {
            Some((there.to_owned(), here.clone()))
        };

        let heat = films.join("Heat (1995)/heat.mkv");
        let found = find("/data/movies/Heat (1995)/heat.mkv");
        assert_eq!(found, (vec![heat], known("/data/movies", &films)));
        let found = find(r"D:\4k\Heat (1995)\uhd.mkv");
        let heat = uhd.join("Heat (1995)/uhd.mkv");
        assert_eq!(found, (vec![heat], known(r"D:\4k", &uhd)));
        let amelie = films.join("Ame\u{301}lie/a.mkv");
        let found = find("/movies/Am\u{e9}lie/a.mkv");
        assert_eq!(found, (vec![amelie], known("/movies", &films)));

        // Both have this folder. A file can lie in another one there.
        let both = [&films, &uhd].map(|one| one.join("Heat (1995)"));
        let found = find("/movies/Heat (1995)");
        assert_eq!(found, (both.to_vec(), None));
        let alone = vec![films.join("alone.mkv")];
        assert_eq!(find("/movies/Alone/alone.mkv"), (alone, None));
        // Nobody can say what all of the disk is called here.
        assert_eq!(find("/Heat (1995)/heat.mkv").1, None);
        assert!(shelves.by_end(r"M:\Heat (1995)\heat.mkv").is_only);
        assert!(!shelves.by_end("/movies/Heat (1995)").is_only);
        assert_eq!(find("/movies/Ronin/ronin.mkv"), (vec![], None));

        // Two libraries can share a folder.
        let shelves = Shelves::of(&[library(&[&films]), library(&[&films])]);
        let found = shelves.by_end("/movies/Heat (1995)/heat.mkv");
        assert_eq!((found.spots.len(), found.names.is_some()), (2, true));
    }

    #[test]
    fn titles_tell_which_folder_is_which() {
        let disk = tempfile::tempdir().unwrap();
        let films = disk.path().join("media/films");
        let uhd = disk.path().join("media/uhd");
        let make = |path: PathBuf| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        };
        for name in ["Heat", "Ronin", "Alien"] {
            make(films.join(name).join("hd.mkv"));
        }
        // Whoever has a film in 4K often has it in both.
        make(uhd.join("Heat/uhd.mkv"));
        make(films.join("Heat/extra.mkv"));
        make(films.join("kids/Up/up.mkv"));
        let libraries = [films.clone(), uhd.clone()];
        let find = |there: &str, files: &[&str]| {
            let files: Vec<_> =
                files.iter().map(|file| lies(there, file, None)).collect();
            guess(there, false, &files, &libraries, &[])
        };

        let hd = ["Heat/hd.mkv", "Gone/hd.mkv", "Alien/hd.mkv"];
        assert_eq!(find("/movies", &hd), Some(films.clone()));
        assert_eq!(find("/movies", &["Heat/uhd.mkv"]), Some(uhd));
        let both = ["films/Heat/hd.mkv", "uhd/Heat/uhd.mkv"];
        let media = disk.path().join("media");
        assert_eq!(find("/data", &both), Some(media));
        let part = find("/data/kids", &["Up/up.mkv"]);
        assert_eq!(part, Some(films.join("kids")));
        assert_eq!(find("/movies", &["Other/other.mkv"]), None);
        // Both on the same machine.
        let same = films.to_str().unwrap();
        assert_eq!(find(same, &["Ronin/hd.mkv"]), Some(films.clone()));

        // Nothing is there yet, so that only the names are left.
        assert_eq!(find("/data/Films", &[]), Some(films.clone()));
        assert_eq!(find("/data/other", &[]), None);
        let only = guess("/data/other", true, &[], &libraries[..1], &[]);
        assert_eq!(only, Some(films));
    }

    #[test]
    fn two_places_with_the_same_titles_are_not_mixed_up() {
        let disk = tempfile::tempdir().unwrap();
        let make = |name: &str, episode: &str| {
            let folder = disk.path().join(name);
            fs::create_dir_all(folder.join("Dark")).unwrap();
            fs::write(folder.join("Dark/e1.mkv"), episode).unwrap();
            folder
        };
        let (hd, uhd) = (make("tv", "1080p"), make("tv 4k", "2160p HDR"));
        fs::write(hd.join("Dark/e2.mkv"), "1080p").unwrap();
        let both = [hd.clone(), uhd.clone()];
        let find = |there: &str, size, taken: &[PathBuf]| {
            let files = [lies(there, "Dark/e1.mkv", size)];
            guess(there, false, &files, &both, taken)
        };
        // The files count more than what the folders are called.
        assert_eq!(find("/tv", Some(9), &[]), Some(uhd.clone()));
        assert_eq!(find("/tv 4k", Some(5), &[]), Some(hd.clone()));
        let two = [("Dark/e1.mkv", 9), ("Dark/e2.mkv", 9)];
        let two = two.map(|(file, size)| lies("/tv", file, Some(size)));
        assert_eq!(guess("/tv", false, &two, &both, &[]), Some(uhd.clone()));

        // Nobody knows how long it is, so that only the names are left.
        assert_eq!(find("/data/TV 4K", None, &[]), Some(uhd));
        assert_eq!(find("/tv", None, &[]), Some(hd.clone()));
        assert_eq!(find("/shows", None, &[]), None);
        // Another one has a container of its own, and calls its folder /tv.
        let taken = [hd.clone()];
        assert_eq!(find("/tv", None, &taken), None);
        assert_eq!(guess("/tv", true, &[], &taken, &taken), None);
        let same = [hd, make("old/tv", "1080p")];
        let files = [lies("/tv", "Dark/e1.mkv", Some(5))];
        assert_eq!(guess("/tv", false, &files, &same, &[]), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_place_in_a_library_is_found_through_links() {
        let disk = tempfile::tempdir().unwrap();
        let real = disk.path().canonicalize().unwrap().join("disk1");
        fs::create_dir_all(real.join("Heat")).unwrap();
        let link = disk.path().join("films");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let folders = vec![link.clone()];
        let there = real.to_str().unwrap();
        let files = [lies(there, "Heat", None)];
        let found = guess(there, false, &files, &folders, &[]);
        assert_eq!(found.as_ref(), Some(&link), "it is one place");
        let mut library =
            Library::new("Films".into(), LibraryType::Movies, folders);
        let find = |library: &Library, path: &Path| {
            Shelves::of(slice::from_ref(library)).find(path)
        };
        for path in [link.join("Heat/heat.mkv"), real.join("Heat/heat.mkv")] {
            let found = find(&library, &path);
            assert_eq!(found.len(), 1, "{path:?}");
            assert_eq!(found[0].path, link.join("Heat/heat.mkv"));
            assert_eq!(found[0].stored, real.join("Heat/heat.mkv"));
            assert_eq!(found[0].title, link.join("Heat"));
        }
        assert_eq!(find(&library, &link), []);
        assert_eq!(find(&library, disk.path()), []);
        let shelves = Shelves::of(slice::from_ref(&library));
        assert!(shelves.is_whole(&link) && shelves.is_whole(disk.path()));
        assert!(!shelves.is_whole(&link.join("Heat")));

        // Another link leads there, and the film is gone.
        let other = disk.path().join("other");
        std::os::unix::fs::symlink(&real, &other).unwrap();
        for gone in ["Ronin/ronin.mkv", "Heat/heat.mkv"] {
            let found = find(&library, &other.join(gone));
            assert_eq!(found.len(), 1, "{gone}");
            assert_eq!(found[0].stored, real.join(gone));
        }
        assert_eq!(without_links(&other), real);
        let nowhere = Path::new("/nowhere/a.mkv");
        assert_eq!(without_links(nowhere), nowhere);

        library.enabled = false;
        assert_eq!(find(&library, &link.join("Heat/heat.mkv")), []);
    }
}
