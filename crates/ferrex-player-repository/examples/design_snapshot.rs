//! Export a small, offline, whitelisted library sample for local design studies.
//! Reads cache data only; output must be in a Git-ignored directory. No networking.
use anyhow::{Context, Result, bail, ensure};
use ferrex_core::player_prelude::{
    MovieReferenceBatchResponse, SeriesBundleResponse,
};
use rkyv::{rancor::Error, util::AlignedVec};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

#[derive(Deserialize)]
struct CacheEntry {
    integrity: String,
    byte_len: usize,
}
#[derive(Deserialize)]
struct CacheIndex {
    schema_version: u32,
    movie_batches: Vec<CacheEntry>,
    series_bundles: Vec<CacheEntry>,
}
/// Deliberately never serialize the native DTO: it also contains private paths.
#[derive(Serialize)]
struct StudyTitle {
    title: String,
    year: Option<u16>,
    overview: Option<String>,
    genres: Vec<String>,
    runtime_minutes: Option<u32>,
    rating: Option<f32>,
    primary_poster_iid: Option<Uuid>,
}
#[derive(Serialize)]
struct StudyPoster {
    primary_poster_iid: Uuid,
    file_name: String,
    sha256: String,
}
#[derive(Serialize)]
struct StudySnapshot {
    schema_version: u32,
    movies: Vec<StudyTitle>,
    series: Vec<StudyTitle>,
    posters: Vec<StudyPoster>,
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() < 3 || args.len() > 4 {
        bail!(
            "Usage: design_snapshot MEDIA_REPO_INDEX.json IMAGE_CACHE_NAMESPACE OUTPUT_DIR [LIMIT=24]\nOutput must be Git-ignored, e.g. target/design-study. No server or credentials are used."
        );
    }
    let limit: usize =
        args.get(3).map(|v| v.parse()).transpose()?.unwrap_or(24);
    ensure!((2..=120).contains(&limit), "sample size must be 2..=120");
    let index_path = Path::new(&args[0]);
    let cache = index_path
        .parent()
        .context("index needs a parent directory")?;
    let images = Path::new(&args[1]);
    let output = PathBuf::from(&args[2]);
    ensure!(
        Command::new("git")
            .args(["check-ignore", "--quiet", "--"])
            .arg(output.join("library.json"))
            .status()?
            .success(),
        "output must be inside an ignored directory of the current Git checkout"
    );
    let mut index: CacheIndex = serde_json::from_slice(&fs::read(index_path)?)?;
    ensure!(
        index.schema_version == 1,
        "unsupported media repository cache schema"
    );
    index
        .movie_batches
        .sort_by(|a, b| a.integrity.cmp(&b.integrity));
    index
        .series_bundles
        .sort_by(|a, b| a.integrity.cmp(&b.integrity));
    let image_index = image_candidates(images)?;
    let mut skipped_blobs = 0;
    let mut movies = Vec::new();
    let mut series = Vec::new();
    // A bounded candidate pool gives selection room without decoding the library.
    let candidate_limit = limit * 4;
    for entry in &index.movie_batches {
        let decoded = read_archive(cache, entry).and_then(|bytes| {
            rkyv::from_bytes::<MovieReferenceBatchResponse, Error>(&bytes)
                .map_err(anyhow::Error::from)
        });
        let batch = match decoded {
            Ok(batch) => batch,
            Err(_) => {
                skipped_blobs += 1;
                continue;
            }
        };
        for movie in batch.movies {
            let d = movie.details;
            if !d.title.trim().is_empty() {
                movies.push(StudyTitle {
                    title: d.title,
                    year: year(d.release_date.as_deref()),
                    overview: d.overview,
                    genres: d.genres.into_iter().map(|g| g.name).collect(),
                    runtime_minutes: d.runtime,
                    rating: d.vote_average,
                    primary_poster_iid: d.primary_poster_iid,
                });
            }
        }
        if movies.len() >= candidate_limit {
            break;
        }
    }
    for entry in &index.series_bundles {
        let decoded = read_archive(cache, entry).and_then(|bytes| {
            rkyv::from_bytes::<SeriesBundleResponse, Error>(&bytes)
                .map_err(anyhow::Error::from)
        });
        let bundle = match decoded {
            Ok(bundle) => bundle,
            Err(_) => {
                skipped_blobs += 1;
                continue;
            }
        };
        let d = bundle.series.details;
        if !d.name.trim().is_empty() {
            series.push(StudyTitle {
                title: d.name,
                year: year(d.first_air_date.as_deref()),
                overview: d.overview,
                genres: d.genres.into_iter().map(|g| g.name).collect(),
                runtime_minutes: None,
                rating: d.vote_average,
                primary_poster_iid: d.primary_poster_iid,
            });
        }
        if series.len() >= candidate_limit {
            break;
        }
    }
    // Prefer an already-cached poster; then use stable title/year ordering.
    for entries in [&mut movies, &mut series] {
        entries.sort_by_key(|item| {
            (
                !item
                    .primary_poster_iid
                    .is_some_and(|id| image_index.contains_key(&id)),
                item.title.to_lowercase(),
                item.year,
            )
        });
        entries.dedup_by(|a, b| a.title == b.title && a.year == b.year);
    }
    let movie_count = (limit / 2).min(movies.len());
    let series_count = (limit - movie_count).min(series.len());
    movies.truncate((limit - series_count).min(movies.len()));
    series.truncate(series_count);
    ensure!(
        !movies.is_empty() || !series.is_empty(),
        "no valid cached titles found ({skipped_blobs} unreadable or incompatible archives)"
    );
    fs::create_dir_all(output.join("posters"))?;
    let mut posters = BTreeMap::new();
    for item in movies.iter().chain(&series) {
        if let Some(id) = item.primary_poster_iid {
            if posters.contains_key(&id) {
                continue;
            }
            if let Some(candidates) = image_index.get(&id) {
                for (_, integrity) in candidates {
                    let Ok(bytes) = cacache::read_hash_sync(images, integrity)
                    else {
                        continue;
                    };
                    if bytes.len() > 32 * 1024 * 1024 {
                        continue;
                    }
                    let Some(extension) = image_extension(&bytes) else {
                        continue;
                    };
                    let file_name = format!("posters/{id}.{extension}");
                    let sha256 = format!("{:x}", Sha256::digest(&bytes));
                    fs::write(output.join(&file_name), bytes)?;
                    posters.insert(
                        id,
                        StudyPoster {
                            primary_poster_iid: id,
                            file_name,
                            sha256,
                        },
                    );
                    break;
                }
            }
        }
    }
    let snapshot = StudySnapshot {
        schema_version: 1,
        movies,
        series,
        posters: posters.into_values().collect(),
    };
    let encoded = serde_json::to_vec_pretty(&snapshot)?;
    let temporary = output.join("library.json.tmp");
    fs::write(&temporary, encoded)?;
    fs::rename(temporary, output.join("library.json"))?;
    println!(
        "Exported {} movies, {} series and {} cached posters to ignored local study directory; skipped {skipped_blobs} incompatible blobs. No network requests made.",
        snapshot.movies.len(),
        snapshot.series.len(),
        snapshot.posters.len()
    );
    Ok(())
}

fn year(date: Option<&str>) -> Option<u16> {
    date?.split('-').next()?.parse().ok()
}
fn read_archive(cache: &Path, entry: &CacheEntry) -> Result<AlignedVec> {
    ensure!(
        entry.byte_len <= 32 * 1024 * 1024,
        "cache blob exceeds sample read budget"
    );
    // cacache resolves the SRI base64 digest to content-v2 and verifies the bytes.
    let integrity = entry.integrity.parse::<cacache::Integrity>()?;
    let bytes = cacache::read_hash_sync(cache, &integrity)?;
    ensure!(bytes.len() == entry.byte_len, "cache byte length mismatch");
    let mut aligned = AlignedVec::with_capacity(bytes.len());
    aligned.extend_from_slice(&bytes);
    Ok(aligned)
}
fn image_candidates(
    cache: &Path,
) -> Result<BTreeMap<Uuid, Vec<(String, cacache::Integrity)>>> {
    let mut result: BTreeMap<Uuid, Vec<(String, cacache::Integrity)>> =
        BTreeMap::new();
    ensure!(
        cache.join("index-v5").is_dir(),
        "image cache namespace has no index-v5 directory"
    );
    for entry in cacache::list_sync(cache) {
        let Ok(entry) = entry else { continue };
        let Some(rest) = entry.key.strip_prefix("images/v2/iid/") else {
            continue;
        };
        let Some((id, variant)) = rest.split_once('/') else {
            continue;
        };
        if !variant.starts_with("poster/") {
            continue;
        }
        let Ok(id) = Uuid::parse_str(id) else {
            continue;
        };
        result
            .entry(id)
            .or_default()
            .push((variant.to_owned(), entry.integrity));
    }
    for entries in result.values_mut() {
        // Largest cached width first; ties stable by key/integrity.
        entries.sort_by_key(|(variant, sri)| {
            (
                std::cmp::Reverse(
                    variant
                        .rsplit('/')
                        .next()
                        .and_then(|v| v.strip_prefix('w'))
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(0),
                ),
                variant.clone(),
                sri.to_string(),
            )
        });
    }
    Ok(result)
}
fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else {
        None
    }
}
