//! Catalog identity is independent of provider, file, encoding and renderer.
//! IDs from a transport are references. Authorization always belongs to the
//! enclosing library, including for both ends of an association.

use crate::{LibraryId, LibraryType, MediaID};
use uuid::Uuid;

mod manifest;
pub use manifest::*;

macro_rules! catalog_id {
    ($($name:ident),+) => {$(
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(transparent))]
        #[cfg_attr(feature = "rkyv", derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize))]
        #[cfg_attr(feature = "rkyv", rkyv(derive(Debug, Eq, PartialEq)))]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }
        }
    )+};
}

catalog_id!(ItemId, EditionId, RenditionId, PartId, AssetId, PlacementId);

/// Keep storage and wire codes independent of enum order. Unknown optional
/// codes are retained by catalog summaries, but never authorize an operation.
macro_rules! codes {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $code:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        #[cfg_attr(feature = "rkyv", derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize))]
        #[cfg_attr(feature = "rkyv", rkyv(derive(Debug, Eq, PartialEq)))]
        pub enum $name {
            $(#[cfg_attr(feature = "serde", serde(rename = $code))] $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            pub fn from_code(code: &str) -> Option<Self> {
                match code { $($code => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

codes! {
    /// One family applies to all roots. A root cannot change it.
    LibraryFamily {
        Movies => "movies",
        Series => "tvshows",
        PersonalVideos => "personal_videos",
        CreatorVideos => "creator_videos",
        Music => "music",
        Audiobooks => "audiobooks",
        Podcasts => "podcasts",
        Books => "books",
        Comics => "comics",
        Photos => "photos",
    }
}

/// Family-neutral directory entry shown after resolving account authority.
/// Filesystem paths, private owner IDs and account grants never travel with it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "rkyv",
    derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)
)]
pub struct CatalogLibrary {
    pub id: LibraryId,
    pub name: String,
    pub family: LibraryFamily,
    pub private: bool,
    pub enabled: bool,
}

impl From<LibraryType> for LibraryFamily {
    fn from(value: LibraryType) -> Self {
        match value {
            LibraryType::Movies => Self::Movies,
            LibraryType::Series => Self::Series,
        }
    }
}

impl LibraryFamily {
    /// Only these families participate in film and episode matching.
    pub const fn video_library(self) -> Option<LibraryType> {
        match self {
            Self::Movies => Some(LibraryType::Movies),
            Self::Series => Some(LibraryType::Series),
            _ => None,
        }
    }

    pub const fn private_by_default(self) -> bool {
        matches!(self, Self::PersonalVideos)
    }
}

codes! {
    ItemKind {
        Movie => "film.movie",
        Series => "tv.series",
        Season => "tv.season",
        Episode => "tv.episode",
        PersonalVideo => "personal.video",
        CreatorChannel => "creator.channel",
        Upload => "creator.upload",
        Release => "music.release",
        Recording => "music.recording",
        Audiobook => "audio.book",
        Podcast => "podcast.show",
        PodcastEpisode => "podcast.episode",
        Book => "book.volume",
        Comic => "comic.volume",
        Photo => "photo.image",
    }
}

codes! {
    /// Decoded content. Cover attachments and native visual effects are
    /// never video streams. A silent film is valid video.
    Content {
        Audio => "audio",
        Video => "video",
        AudioVideo => "audio_video",
        Pages => "pages",
        Text => "text",
        Image => "image",
    }
}

impl ItemKind {
    pub const fn family(self) -> LibraryFamily {
        match self {
            Self::Movie => LibraryFamily::Movies,
            Self::Series | Self::Season | Self::Episode => {
                LibraryFamily::Series
            }
            Self::PersonalVideo => LibraryFamily::PersonalVideos,
            Self::CreatorChannel | Self::Upload => LibraryFamily::CreatorVideos,
            Self::Release | Self::Recording => LibraryFamily::Music,
            Self::Audiobook => LibraryFamily::Audiobooks,
            Self::Podcast | Self::PodcastEpisode => LibraryFamily::Podcasts,
            Self::Book => LibraryFamily::Books,
            Self::Comic => LibraryFamily::Comics,
            Self::Photo => LibraryFamily::Photos,
        }
    }

    pub const fn accepts(self, content: Content) -> bool {
        match self {
            Self::Movie
            | Self::Episode
            | Self::PersonalVideo
            | Self::Upload => content.video(),
            Self::Recording | Self::PodcastEpisode => content.audio(),
            Self::Audiobook => matches!(content, Content::Audio),
            Self::Book => matches!(content, Content::Text | Content::Pages),
            Self::Comic => matches!(content, Content::Pages),
            Self::Photo => matches!(content, Content::Image),
            Self::Release
            | Self::CreatorChannel
            | Self::Series
            | Self::Season
            | Self::Podcast => false,
        }
    }

    /// Structural ordering is acyclic by construction. Playlists and queue
    /// occurrences do not confer parentage or access.
    pub const fn can_contain(self, child: Self) -> bool {
        matches!(
            (self, child),
            (Self::Series, Self::Season | Self::Episode)
                | (Self::Season, Self::Episode)
                | (Self::Release, Self::Recording)
                | (Self::CreatorChannel, Self::Upload)
                | (Self::Podcast, Self::PodcastEpisode)
        )
    }
}

impl Content {
    pub const fn audio(self) -> bool {
        matches!(self, Self::Audio | Self::AudioVideo)
    }

    pub const fn video(self) -> bool {
        matches!(self, Self::Video | Self::AudioVideo)
    }

    pub const fn timed(self) -> bool {
        self.audio() || self.video()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(
    feature = "rkyv",
    derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)
)]
pub struct ItemRef {
    pub library: LibraryId,
    pub item: ItemId,
}

impl ItemRef {
    pub fn from_video(library: LibraryId, media: MediaID) -> Self {
        Self {
            library,
            item: ItemId(*media.as_uuid()),
        }
    }
}

/// One appearance of a child in an ordered parent. A recording may appear
/// more than once, including in the same release. Position is zero-based.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Placement {
    pub id: PlacementId,
    pub parent: ItemRef,
    pub child: ItemRef,
    pub scheme: String,
    pub position: u32,
    pub edition: Option<EditionId>,
}

impl Placement {
    pub fn valid_for(&self, parent: ItemKind, child: ItemKind) -> bool {
        self.parent.library == self.child.library
            && self.parent != self.child
            && parent.can_contain(child)
            && !self.scheme.trim().is_empty()
            && self.scheme.len() <= 128
            && !self.scheme.chars().any(char::is_control)
    }
}

#[cfg(test)]
mod tests;
