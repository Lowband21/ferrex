//! Local release evidence for an existing Films or Series library.
//! Keep the provider-backed file, membership and viewing coordinates.
use super::{
    AnimeTags, EpisodeAddress, Override, accepted, apply, from_path, number,
    read_bounded,
};
use std::path::Path;

/// Read this once per folder listing, even on a long series. Names are
/// discovery hints. They grant no authority to change a matched episode.
pub(in crate::domain::scan) async fn profile_names(root: &Path) -> Vec<String> {
    let Ok(Some(bytes)) =
        read_bounded(root, Path::new("tvshow.nfo"), 512 * 1024).await
    else {
        return Vec::new();
    };
    let mut tags = AnimeTags::default();
    if super::nfo(&bytes, &mut tags, &mut None, true).is_err() {
        return Vec::new();
    }
    if let Some(title) = tags.series {
        super::add(&mut tags.aliases, title, 32);
    }
    tags.aliases
}

async fn evidence(root: &Path, path: &Path) -> Result<Option<Override>, ()> {
    let file = path
        .strip_prefix(root)
        .map_err(|_| ())?
        .with_extension("ferrex.json");
    read_bounded(root, &file, 128 * 1024)
        .await
        .map_err(|_| ())?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| ()))
        .transpose()
}

/// A localized film title can be useful even when its provider match
/// has been locked. Never pass these names to the identity writer.
pub(in crate::domain::scan) async fn film_names(path: &Path) -> Vec<String> {
    let Some((root, file)) = path.parent().zip(path.file_name()) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    if let Ok(Some(local)) = evidence(root, path).await
        && local.aliases.len() <= 32
    {
        for value in local.title.into_iter().chain(local.aliases) {
            if let Some(name) = super::clean(&value, 512) {
                super::add(&mut names, name, 32);
            }
        }
    }
    if let Ok(Some(raw)) =
        read_bounded(root, &Path::new(file).with_extension("nfo"), 512 * 1024)
            .await
        && let Ok(text) = std::str::from_utf8(&raw)
        && let Ok(doc) = roxmltree::Document::parse(text)
        && doc.root_element().has_tag_name("movie")
    {
        for node in doc
            .root_element()
            .children()
            .filter(roxmltree::Node::is_element)
        {
            if matches!(
                node.tag_name().name(),
                "title"
                    | "originaltitle"
                    | "alternatetitle"
                    | "sorttitle"
                    | "romanizedtitle"
            ) && let Some(name) =
                node.text().and_then(|s| super::clean(s, 512))
            {
                super::add(&mut names, name, 32);
            }
        }
    }
    names
}

pub(in crate::domain::scan) async fn profile_film(
    path: &Path,
) -> Result<Option<(String, Option<u16>)>, ()> {
    let Some(value) = evidence(path.parent().ok_or(())?, path).await? else {
        return Ok(None);
    };
    if value.episode.is_some()
        || value.season.is_some()
        || !value.episodes.is_empty()
    {
        return Err(());
    }
    let year = value
        .released
        .map(|date| {
            u16::try_from(chrono::Datelike::year(&date)).map_err(|_| ())
        })
        .transpose()?;
    Ok(accepted(value.title)?.map(|title| (title, year)))
}

fn coordinate(s: &str) -> Result<u16, ()> {
    number(s)
        .filter(|n| {
            *n > 0
                && i16::try_from(*n).is_ok()
                && s.trim().bytes().all(|ch| ch.is_ascii_digit())
        })
        .ok_or(())
}

/// Absolute labels can remain release evidence alongside an exact local
/// season/episode mapping. Never round a recap or infer gaps in a bundle.
fn claimed_address(
    value: &mut Override,
    season: Option<u16>,
) -> Result<Option<EpisodeAddress>, ()> {
    if value.format.as_deref().is_some_and(|kind| {
        matches!(kind.trim().to_ascii_lowercase().as_str(), "film" | "movie")
    }) {
        return Err(());
    }
    let season = value
        .season
        .or_else(|| value.episodes.first().and_then(|v| v.season))
        .or(season)
        .unwrap_or(1);
    if i16::try_from(season).is_err() {
        return Err(());
    }
    let explicit = value
        .episode
        .as_deref()
        .map(|label| {
            let (head, tail) = label.split_once('-').unwrap_or((label, label));
            Ok::<_, ()>((coordinate(head)?, coordinate(tail)?))
        })
        .transpose()?;
    let (first, last) = if let Some(head) = value.episodes.first() {
        if !(2..=usize::from(EpisodeAddress::MAX_RANGE_MEMBERS))
            .contains(&value.episodes.len())
        {
            return Err(());
        }
        let first = coordinate(&head.episode)?;
        let mut last = first;
        for (i, part) in value.episodes.iter().enumerate() {
            last = coordinate(&part.episode)?;
            if part.season.is_some_and(|s| s != season)
                || usize::from(last) != usize::from(first) + i
            {
                return Err(());
            }
        }
        if explicit.is_some_and(|range| range != (first, last)) {
            return Err(());
        }
        value.episode = Some(format!("{first}-{last}"));
        (first, last)
    } else if let Some(range) = explicit {
        range
    } else {
        return Ok(None);
    };
    if last < first || last - first >= EpisodeAddress::MAX_RANGE_MEMBERS {
        return Err(());
    }
    value.season = Some(season);
    Ok(Some(EpisodeAddress::Numbered {
        season,
        first,
        last,
    }))
}

pub(in crate::domain::scan) async fn profile_episode(
    root: &Path,
    path: &Path,
    directory_season: Option<u16>,
    current: Option<EpisodeAddress>,
    title: &mut Option<String>,
) -> Result<(Option<EpisodeAddress>, Box<AnimeTags>), ()> {
    let mut tags = from_path(path);
    let mut address = current;
    if let Some(mut value) = evidence(root, path).await? {
        let season = match current {
            Some(EpisodeAddress::Numbered { season, .. }) => Some(season),
            _ => directory_season.or(tags.season),
        };
        if let Some(requested) = claimed_address(&mut value, season)? {
            if current.is_some_and(|prior| prior != requested) {
                return Err(());
            }
            address = Some(requested);
        }
        // The folder walk has no verified clock. Treat these as candidates
        // until the server knows which physical file it is about to play.
        if let Some(mut suggested) = value.markers.take()
            && suggested.len() <= 64
        {
            suggested.sort_by_key(|m| m.start_ms);
            if suggested
                .iter()
                .all(|m| m.start_ms < m.end_ms && m.end_ms <= 86_400_000)
                && suggested.windows(2).all(|p| p[0].end_ms <= p[1].start_ms)
            {
                tags.candidate_markers = suggested;
            }
        }
        let mut name = None;
        apply(value, &mut tags, &mut name, &mut Vec::new(), None)?;
        if title.is_none() {
            *title = name;
        }
    }
    if tags.format.as_deref() == Some("Film") {
        tags.format = Some("Series".into());
    }
    Ok((address, Box::new(tags)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn catalog_profile_film_keeps_names_separate_from_provider_identity()
    {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Harbor.mkv");
        std::fs::write(
            file.with_extension("ferrex.json"),
            r#"{"title":"Harbor","aliases":["Minato"]}"#,
        )
        .unwrap();
        std::fs::write(file.with_extension("nfo"),"<movie><title>Harbor</title><originaltitle>港</originaltitle></movie>").unwrap();
        assert_eq!(film_names(&file).await, ["Harbor", "Minato", "港"]);
        std::fs::write(
            file.with_extension("nfo"),
            "<tvshow><title>Neighbor</title></tvshow>",
        )
        .unwrap();
        assert_eq!(film_names(&file).await, ["Harbor", "Minato"]);
    }

    #[tokio::test]
    async fn catalog_profile_names_keep_each_local_title_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tvshow.nfo");
        assert!(profile_names(dir.path()).await.is_empty());
        std::fs::write(&path,
            "<tvshow><title>Harbor</title><originaltitle>港</originaltitle><romanizedtitle>Minato</romanizedtitle><alternatetitle>港</alternatetitle></tvshow>").unwrap();
        assert_eq!(profile_names(dir.path()).await, ["港", "Minato", "Harbor"]);
        for invalid in ["<tvshow>", "<movie><title>Another</title></movie>"] {
            std::fs::write(&path, invalid).unwrap();
            assert!(profile_names(dir.path()).await.is_empty());
        }
    }

    #[tokio::test]
    async fn catalog_profile_episode_preserves_release_and_checks_coordinates()
    {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("[Studio] Harbor - 013v2 [1080p].mkv");
        let sidecar = file.with_extension("ferrex.json");
        std::fs::write(
            &sidecar,
            r#"{"title":"One","season":2,"episode":"1","chronological":3,"markers":[{"kind":"opening","start_ms":2000,"end_ms":92000}]}"#,
        )
        .unwrap();
        let mut title = None;
        let (address, tags) =
            profile_episode(dir.path(), &file, None, None, &mut title)
                .await
                .unwrap();
        assert_eq!(title.as_deref(), Some("One"));
        assert_eq!(
            address,
            Some(EpisodeAddress::Numbered {
                season: 2,
                first: 1,
                last: 1
            })
        );
        assert_eq!(tags.absolute.as_deref(), Some("13"));
        assert_eq!(tags.chronological, Some(3));
        assert_eq!(tags.version, Some(2));
        assert_eq!(tags.candidate_markers.len(), 1);
        assert_eq!(tags.candidate_markers[0].end_ms, 92000);
        std::fs::write(&sidecar,r#"{"markers":[{"kind":"opening","start_ms":2000,"end_ms":92000},{"kind":"recap","start_ms":0,"end_ms":4000}]}"#).unwrap();
        let (_, conflicting) =
            profile_episode(dir.path(), &file, None, address, &mut title)
                .await
                .unwrap();
        assert!(conflicting.candidate_markers.is_empty());
        for bad in [
            r#"{"season":2,"episode":"2"}"#,
            r#"{"episode":"1.5"}"#,
            r#"{"episode":"1-64"}"#,
            r#"{"episode":"65535"}"#,
            r#"{"format":"Film"}"#,
        ] {
            std::fs::write(&sidecar, bad).unwrap();
            assert!(
                profile_episode(dir.path(), &file, None, address, &mut title)
                    .await
                    .is_err()
            );
        }
        let mut value = serde_json::from_str(r#"{"episodes":[{"key":"i","episode":"8","start_ms":0,"end_ms":20},{"key":"ii","episode":"9","start_ms":20,"end_ms":40}]}"#).unwrap();
        assert_eq!(
            claimed_address(&mut value, Some(3)),
            Ok(Some(EpisodeAddress::Numbered {
                season: 3,
                first: 8,
                last: 9
            }))
        );
        value.episodes[1].episode = "10".into();
        assert_eq!(claimed_address(&mut value, Some(3)), Err(()));
    }
}
