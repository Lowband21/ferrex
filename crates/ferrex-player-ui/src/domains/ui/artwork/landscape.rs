//! Collection covers and programme stills. Request the source category the
//! server authorized, then apply the editor crop before any cover-fit or blur.
use super::{
    ArtworkCrop, ArtworkPresentation, Entity, Variant, card_image, variants,
    view::source_metadata,
};
use crate::{
    domains::ui::messages::UiMessage,
    infra::shader_widgets::poster::artwork::{
        ReflectedArtwork, ReflectionAxis,
    },
    state::State,
};
use ferrex_core::api::types::collections::CollectionSummary;
use ferrex_model::{ImageRequest, ImageSize};
use ferrex_player_kit::{picture, tone};
use iced::{
    Element, Length, Rectangle, Size,
    widget::{image::Handle, shader},
};
use std::hash::{Hash, Hasher};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) struct Picture {
    iid: Uuid,
    handle: Handle,
    crop: Option<ArtworkCrop>,
}

impl Picture {
    pub(crate) fn load(
        state: &State,
        iid: Uuid,
        size: ImageSize,
    ) -> Option<Self> {
        let request = ImageRequest::new(iid, size);
        if let Some(handle) = state.image_service.get(&request) {
            Some(Self {
                iid,
                handle,
                crop: None,
            })
        } else {
            state.image_service.request_image(request);
            None
        }
    }

    pub(crate) fn slot(
        state: &State,
        source: &ArtworkPresentation,
        variant: Variant,
    ) -> Option<Self> {
        let slot = variants(source)[variant.index()]?;
        let size =
            slot.image_size(variant.category(), None, source_metadata(state))?;
        let mut picture = Self::load(state, slot.iid, size)?;
        picture.crop =
            (slot.crop != ArtworkCrop::default()).then_some(slot.crop);
        Some(picture)
    }

    pub(crate) fn image<'a>(&self, size: Size) -> Element<'a, UiMessage> {
        card_image(self.handle.clone(), self.crop, size, picture::corner(size))
    }

    /// Fill the landscape slot without cutting the top and bottom off a
    /// portrait. The sharp copy and the soft surround share an image handle.
    pub(crate) fn framed<'a>(
        &self,
        key: impl Hash,
        size: Size,
    ) -> Element<'a, UiMessage> {
        let height = size.height * 0.92;
        let foreground = iced::widget::container(
            self.image(Size::new((height * 2. / 3.).min(size.width), height)),
        )
        .center_x(size.width)
        .center_y(size.height);
        iced::widget::Stack::new()
            .push(foreground)
            .push_under(self.backdrop(
                key,
                1.,
                size.height / 90.,
                picture::corner(size),
            ))
            .clip(true)
            .into()
    }

    pub(crate) fn backdrop<'a>(
        &self,
        key: impl Hash,
        text_end: f32,
        scale: f32,
        corner: f32,
    ) -> Element<'a, UiMessage> {
        self.surface(
            key,
            ReflectionAxis::Backdrop { text_end },
            0.,
            10. * scale,
            corner,
        )
    }

    pub(crate) fn reflected<'a>(
        &self,
        key: impl Hash,
        height: f32,
        corner: f32,
    ) -> Element<'a, UiMessage> {
        self.surface(
            key,
            ReflectionAxis::Below,
            height,
            height * (52.0 / 313.76),
            corner,
        )
    }

    fn surface<'a>(
        &self,
        key: impl Hash,
        axis: ReflectionAxis,
        extent: f32,
        blur_radius: f32,
        corner: f32,
    ) -> Element<'a, UiMessage> {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        ("landscape", key, self.iid).hash(&mut hash);
        shader(ReflectedArtwork {
            id: hash.finish(),
            handle: self.handle.clone(),
            axis,
            crop: self.crop.map(|c| Rectangle {
                x: f32::from(c.x) / 10000.,
                y: f32::from(c.y) / 10000.,
                width: f32::from(c.width) / 10000.,
                height: f32::from(c.height) / 10000.,
            }),
            extent,
            blur_radius,
            corner,
            fallback: tone::panel(),
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

pub(crate) struct Cover {
    pub wide: Option<Picture>,
    pub poster: Option<Picture>,
}
impl Cover {
    pub(crate) fn collection(
        state: &State,
        summary: &CollectionSummary,
        detail: bool,
    ) -> Self {
        let entity = Entity::Collection(summary.identity.id.0);
        let cached = state.domains.ui.state.artwork.presentations.get(&entity);
        let saved = &summary.artwork;
        let listed = saved.presentation.as_ref();
        // A directory row carries its own authorized projection. On a detail
        // page an editor save can arrive before the refreshed definition.
        let art = if detail {
            cached.or(listed)
        } else {
            listed.or(cached)
        };
        let picture = |variant: Variant, legacy: Option<Uuid>| match art {
            Some(art) => Picture::slot(state, art, variant),
            None => {
                Picture::load(state, legacy?, variant.category().image_size())
            }
        };
        Self {
            wide: picture(Variant::Backdrop, saved.backdrop_iid)
                .or_else(|| picture(Variant::Thumbnail, saved.thumbnail_iid)),
            poster: picture(Variant::Poster, saved.poster_iid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::artwork::{
        ArtworkImageCategory, ArtworkImageSource, ArtworkOrigin, ArtworkVariant,
    };

    #[tokio::test]
    async fn the_landscape_respects_a_missing_slot_a_cross_slot_crop_and_a_newer_edit()
     {
        let (mut state, id, _) =
            crate::domains::ui::collections::hydration::tests::fixture(1).await;
        let mut row = crate::domains::ui::collections::collections_tab(&state)
            .unwrap()
            .summaries[0]
            .clone();
        let (previous, custom) = (Uuid::new_v4(), Uuid::new_v4());
        row.artwork.backdrop_iid = Some(previous);
        row.artwork.presentation = Some(ArtworkPresentation::default());
        assert!(Cover::collection(&state, &row, false).wide.is_none());
        assert_eq!(state.image_service.queue_len(), 0);
        let crop = ArtworkCrop {
            x: 500,
            y: 1000,
            width: 9000,
            height: 8000,
        };
        let slot = ArtworkVariant {
            iid: custom,
            origin: ArtworkOrigin::Automatic,
            crop,
            image_source: Some(ArtworkImageSource::Catalog {
                category: ArtworkImageCategory::Poster,
            }),
        };
        row.artwork.presentation.as_mut().unwrap().backdrop = Some(slot);
        assert!(Cover::collection(&state, &row, false).wide.is_none());
        let request = ImageRequest::new(
            custom,
            ArtworkImageCategory::Poster.image_size(),
        );
        assert_eq!(
            state.image_service.get_next_request(),
            Some(request.clone())
        );
        state.image_service.mark_loaded(
            &request,
            Handle::from_rgba(2, 3, vec![227; 24]),
            24,
        );
        let pictured = Cover::collection(&state, &row, false).wide.unwrap();
        assert_eq!((pictured.iid, pictured.crop), (custom, Some(crop)));
        state
            .domains
            .ui
            .state
            .artwork
            .presentations
            .insert(Entity::Collection(id.0), ArtworkPresentation::default());
        assert!(Cover::collection(&state, &row, true).wide.is_none());
        assert!(Cover::collection(&state, &row, false).wide.is_some());
    }
}
