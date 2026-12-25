use std::path::Path;

use roxmltree::Document;

use crate::error::{MediaError, Result};

use super::evidence::{Said, Source, Told};

/// Read only identity fields. XML entity declarations and remote references
/// do not participate in scanning.
pub(super) fn add_nfo(
    said: &mut Said,
    contents: &str,
    expected_root: &str,
) -> Result<()> {
    let document = Document::parse(contents).map_err(|_| {
        MediaError::InvalidMedia("invalid local NFO XML".into())
    })?;
    let root = document.root_element();
    let from = Source::Nfo;
    if !root.tag_name().name().eq_ignore_ascii_case(expected_root) {
        return Err(MediaError::InvalidMedia(
            "local NFO has the wrong item type".into(),
        ));
    }
    let mut typed_id = false;
    let mut legacy_id = None;
    for node in root.children().filter(roxmltree::Node::is_element) {
        let Some(value) =
            node.text().map(str::trim).filter(|value| !value.is_empty())
        else {
            continue;
        };
        let field = node.tag_name().name().to_ascii_lowercase();
        match field.as_str() {
            "tmdbid" | "imdbid" | "tvdbid" => {
                said.add_id(field.trim_end_matches("id"), value, from)?;
                typed_id = true;
            }
            "uniqueid" => {
                if let Some(provider) = node.attribute("type") {
                    let provider = provider.to_ascii_lowercase();
                    let provider = if provider == "themoviedb" {
                        "tmdb"
                    } else {
                        provider.as_str()
                    };
                    if matches!(provider, "tmdb" | "imdb" | "tvdb") {
                        said.add_id(provider, value, from)?;
                        typed_id = true;
                    }
                }
            }
            "id" if expected_root == "movie" && value.starts_with("tt") => {
                legacy_id = Some(("imdb", value));
            }
            "id" if expected_root == "tvshow"
                && value.bytes().all(|b| b.is_ascii_digit()) =>
            {
                legacy_id = Some(("tvdb", value));
            }
            "title" => {
                let value = value.to_owned();
                said.title = Some(Told { value, from });
                said.forget_other_names();
            }
            "year" => {
                let year = value.parse().ok();
                if let Some(value) =
                    year.filter(|year| (1800..=2200).contains(year))
                {
                    said.year = Some(Told { value, from });
                    said.forget_other_names();
                }
            }
            _ => {}
        }
    }
    if !typed_id && let Some((provider, value)) = legacy_id {
        said.add_id(provider, value, from)?;
    }
    Ok(())
}

pub(super) async fn single_movie_in_directory(path: &Path) -> Result<bool> {
    use crate::domain::scan::actors::folder::is_media_file_path;

    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    let mut entries = tokio::fs::read_dir(parent).await?;
    while let Some(entry) = entries.next_entry().await? {
        let candidate = entry.path();
        if candidate != path
            && is_media_file_path(&candidate)
            && !entry.file_type().await?.is_dir()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scan::actors::provider::evidence::ProviderId;

    #[test]
    fn scoped_nfo_uses_only_item_identity_fields() {
        let mut said = Said::default();
        let xml = r#"<movie><title>Alien</title><year>1979</year>
        <id>tt0372784</id><uniqueid type="tmdb">348</uniqueid>
        <imdbid>tt0078748</imdbid>
        <actor><name>Actor</name><uniqueid type="tmdb">99</uniqueid></actor>
        </movie>"#;
        add_nfo(&mut said, xml, "movie").unwrap();
        assert_eq!((said.title(), said.year()), (Some("Alien"), Some(1979)));
        let ids: Vec<_> = said.ids.iter().map(|id| &id.value).collect();
        let imdb = ProviderId::Imdb("tt0078748".into());
        assert_eq!(ids, [&ProviderId::Tmdb(348), &imdb]);
        let mut legacy = Said::default();
        add_nfo(&mut legacy, "<tvshow><id>110381</id></tvshow>", "tvshow")
            .unwrap();
        assert_eq!(legacy.ids[0].value, ProviderId::Tvdb(110381));
        assert!(add_nfo(&mut said, xml, "tvshow").is_err());
        assert!(add_nfo(
            &mut said,
            "<!DOCTYPE movie [<!ENTITY external 'example'>]><movie><title>&external;</title></movie>",
            "movie",
        ).is_err());
    }
}
