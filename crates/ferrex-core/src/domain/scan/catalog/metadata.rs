//! Import a deliberately small local vocabulary. No remote context loader,
//! arbitrary provider payload or URL is saved in the catalog.
use super::{
    Candidate, clean,
    path::{read_bounded, safe_relative},
};
use crate::api::types::catalog::LibraryFamily;
use chrono::NaiveDate;
use serde::Deserialize;
use std::path::{Path, PathBuf};

const MAX_METADATA: usize = 512 * 1024;

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub struct LocalFields {
    /// Bounded NFO evidence for Review. Never a grouping or progress key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<super::EpisodeSlice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<super::Theme>,
    pub title: Option<String>,
    pub creator: Option<String>,
    pub album: Option<String>,
    pub published_on: Option<NaiveDate>,
    pub source: Option<Upload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<crate::api::types::catalog::MediaNotes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_key: Option<String>,
    /// Each approved folder prefix contributes a digest and one display name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_link: Option<super::VideoLink>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Upload {
    pub site: String,
    pub external_id: String,
    pub channel_id: Option<String>,
    pub playlist_id: Option<String>,
    pub playlist_position: Option<i32>,
}

#[derive(Default)]
pub(super) struct Metadata {
    pub fields: LocalFields,
    pub sidecars: Vec<PathBuf>,
    pub cover: Option<PathBuf>,
    pub thumbnail: Option<PathBuf>,
    pub invalid: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    #[serde(rename = "@vocab")]
    vocab: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    #[serde(rename = "@id")]
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct VideoObject {
    #[serde(rename = "@context")]
    context: Context,
    #[serde(rename = "@type")]
    kind: String,
    name: Option<String>,
    content_url: Reference,
    image: Option<Reference>,
    thumbnail_url: Option<Reference>,
}

// A downloader may also emit cookies, transport headers and URLs. Discard
// anything outside these fields as the JSON is parsed.
#[derive(Deserialize)]
struct Info {
    title: Option<String>,
    extractor_key: Option<String>,
    extractor: Option<String>,
    id: Option<String>,
    channel_id: Option<String>,
    channel: Option<String>,
    uploader: Option<String>,
    upload_date: Option<String>,
    playlist_id: Option<String>,
    playlist_index: Option<i32>,
}

fn identifier(raw: Option<String>) -> Option<String> {
    raw.filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'-' | b'_' | b'.' | b'@')
            })
    })
}

impl Info {
    fn fields(self) -> LocalFields {
        let site = identifier(self.extractor_key.or(self.extractor));
        let source =
            site.zip(identifier(self.id)).map(|(site, external_id)| {
                let playlist_id = identifier(self.playlist_id);
                let playlist_position = self
                    .playlist_index
                    .filter(|n| *n > 0 && playlist_id.is_some())
                    .map(|n| n - 1);
                Upload {
                    site: site.to_ascii_lowercase(),
                    external_id,
                    channel_id: identifier(self.channel_id),
                    playlist_id,
                    playlist_position,
                }
            });
        LocalFields {
            title: self.title.as_deref().and_then(|s| clean(s, 1024)),
            published_on: self
                .upload_date
                .and_then(|s| NaiveDate::parse_from_str(&s, "%Y%m%d").ok()),
            creator: self
                .channel
                .or(self.uploader)
                .as_deref()
                .and_then(|s| clean(s, 1024)),
            source,
            ..LocalFields::default()
        }
    }
}

fn image_reference(
    directory: &Path,
    reference: Reference,
) -> Result<PathBuf, ()> {
    let s = reference.id;
    if s.len() > 1024
        || s.contains([':', '?', '#', '%'])
        || s.chars().any(char::is_control)
        || !safe_relative(Path::new(&s))
    {
        return Err(());
    }
    Ok(directory.join(s))
}

impl Metadata {
    fn apply_explicit(
        &mut self,
        video: VideoObject,
        candidate: &Candidate,
    ) -> Result<(), ()> {
        if video.context.vocab != "https://schema.org/"
            || video.kind != "VideoObject"
        {
            return Err(());
        }
        let path = &candidate.relative;
        if Some(video.content_url.id.as_str())
            != path.file_name().and_then(|s| s.to_str())
        {
            // A second file with the same stem is an independent owner.
            return if candidate.unique_stem {
                Err(())
            } else {
                Ok(())
            };
        }
        let directory = path.parent().ok_or(())?;
        let cover = video
            .image
            .map(|id| image_reference(directory, id))
            .transpose()?;
        let thumbnail = video
            .thumbnail_url
            .map(|id| image_reference(directory, id))
            .transpose()?;
        if let Some(title) = video.name {
            self.fields.title = Some(clean(&title, 1024).ok_or(())?);
        }
        self.cover = cover;
        self.thumbnail = thumbnail;
        Ok(())
    }

    pub(super) async fn load(candidate: &Candidate) -> Self {
        let mut result = Self::default();
        if candidate.family == LibraryFamily::CreatorVideos
            && candidate.unique_stem
        {
            let path = candidate.relative.with_extension("info.json");
            match read_bounded(&candidate.root, &path, MAX_METADATA).await {
                Ok(Some(bytes)) => match serde_json::from_slice::<Info>(&bytes)
                {
                    Ok(info) => result.fields = info.fields(),
                    Err(_) => result.invalid = true,
                },
                Ok(None) => {}
                Err(_) => result.invalid = true,
            }
            result.sidecars.push(path);
        }
        if matches!(
            candidate.family,
            LibraryFamily::PersonalVideos | LibraryFamily::CreatorVideos
        ) {
            let path = candidate.relative.with_extension("jsonld");
            match read_bounded(&candidate.root, &path, MAX_METADATA).await {
                Ok(Some(bytes)) => {
                    if serde_json::from_slice(&bytes)
                        .map_err(|_| ())
                        .and_then(|video| {
                            result.apply_explicit(video, candidate)
                        })
                        .is_err()
                    {
                        result.invalid = true;
                    }
                }
                Ok(None) => {}
                Err(_) => result.invalid = true,
            }
            result.sidecars.push(path);
        }
        result
    }
}
