use super::*;
use crate::domains::ui::{
    theme, views::components::primitives::couch_helper,
    widgets::keyboard_action::keyboard_action_with_id,
};
use ferrex_model::{ImageRequest, ImageSize};
use ferrex_player_kit::{Icon, picture};
use iced::{
    ContentFit, Element, Rectangle, Size,
    border::Radius,
    widget::{column, container, image, text},
};

/// Whether the picture of something can be changed at all right now.
pub fn offered(state: &State, allowed: bool) -> bool {
    allowed && state.domains.ui.state.artwork.session.is_some()
}

pub fn entry<'a>(
    state: &'a State,
    entity: Entity,
    title: &str,
    allowed: bool,
) -> Element<'a, UiMessage> {
    if !offered(state, allowed) {
        return iced::widget::Space::new().into();
    }
    let art = &state.domains.ui.state.artwork;
    let failed = art.failed.contains(&entity) || art.recovery_error.is_some();
    let message = if failed {
        Message::Reload
    } else {
        Message::Open(entity, title.to_owned())
    };
    let words = if art.recovery.is_some() {
        "Recover artwork save"
    } else if failed {
        "Retry artwork"
    } else {
        "Edit artwork"
    };
    let enabled = failed
        || art.journal.is_some()
            && (art.recovery.is_some()
                || art.presentations.contains_key(&entity));
    let id = format!("artwork-entry:{entity:?}");
    let note = art.recovery_error.as_deref().or_else(|| {
        (art.cleanup_notice == Some(entity)).then_some(
            "Unused uploads couldn’t be removed now. They will expire automatically.",
        )
    });
    let sign = if art.recovery.is_some() || failed {
        Icon::RefreshCw
    } else {
        Icon::Image
    };
    let event: Option<UiMessage> = enabled.then(|| message.into());
    let sizes = &state.domains.ui.state.size_provider;
    if !state.interface_mode.is_tenfoot() {
        use ferrex_player_kit::{Ink, Type, action, prose, space};
        let kit = &sizes.kit();
        let entry = action(kit, words);
        // A channel shows this among the tools beside its name.
        let entry = if matches!(entity, Entity::Channel(_))
            && !failed
            && art.recovery.is_none()
        {
            entry.only_icon(sign).quiet()
        } else {
            entry.icon(sign).bare()
        };
        let entry = entry.id(id).on_press_maybe(event);
        let note = note.map(|note| prose(kit, note, Type::Small, Ink::Dim));
        return iced::widget::Column::new()
            .push(entry)
            .push(note)
            .spacing(kit.px(space::TINY))
            .into();
    }
    let look =
        couch_helper(sizes, sign, words, 24.0).on_press_maybe(event.clone());
    let entry = match event {
        Some(event) => keyboard_action_with_id(
            look,
            event,
            sizes.scale,
            iced::widget::Id::from(id),
        ),
        None => look.into(),
    };
    match note {
        Some(note) => column![
            entry,
            text(note)
                .size(sizes.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY)
        ]
        .spacing(4.0)
        .into(),
        None => entry,
    }
}
/// The current page carries authorized selections, crops and source
/// categories. A cached detail read can predate a directory refresh.
pub(crate) fn collection_cover<'a>(
    state: &'a State,
    summary: &ferrex_core::api::types::collections::CollectionSummary,
    fallback: Option<Uuid>,
    width: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let presentation = summary.artwork.presentation.as_ref().or_else(|| {
        state
            .domains
            .ui
            .state
            .artwork
            .presentations
            .get(&Entity::Collection(summary.identity.id.0))
    });
    presentation_image(
        state,
        presentation,
        Variant::Poster,
        fallback,
        width,
        height,
    )
}

pub fn entity_image<'a>(
    state: &'a State,
    entity: Entity,
    variant: Variant,
    fallback: Option<Uuid>,
    width: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let presentation =
        state.domains.ui.state.artwork.presentations.get(&entity);
    presentation_image(state, presentation, variant, fallback, width, height)
}

fn presentation_image<'a>(
    state: &State,
    presentation: Option<&ArtworkPresentation>,
    variant: Variant,
    fallback: Option<Uuid>,
    width: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let selected = presentation.and_then(|p| variants(p)[variant.index()]);
    // A current authorized null wins over stale legacy metadata.
    let iid = if presentation.is_some() {
        selected.map(|v| v.iid)
    } else {
        fallback
    };
    artwork_image(
        iid,
        selected
            .and_then(|v| {
                v.image_size(variant.category(), None, source_metadata(state))
            })
            .or_else(|| {
                if presentation.is_none() {
                    Some(ImageSize::poster())
                } else {
                    None
                }
            }),
        selected.map(|v| v.crop).unwrap_or_default(),
        None,
        width,
        height,
    )
}
fn source_metadata(state: &State) -> bool {
    state
        .domains
        .ui
        .state
        .artwork
        .session
        .as_ref()
        .and_then(ArtworkSession::source_metadata_version)
        .is_some()
}
fn handle_for(iid: Uuid, size: ImageSize) -> Option<Handle> {
    let service = crate::infra::service_registry::get_image_service()?;
    let request = ImageRequest::new(iid, size);
    let handle = service.get(&request);
    if handle.is_none() {
        service.request_image(request);
    }
    handle
}
fn dimensions(handle: &Handle) -> Option<(u32, u32)> {
    match handle {
        Handle::Rgba { width, height, .. } => Some((*width, *height)),
        Handle::Bytes(_, bytes) => {
            ::image::ImageReader::new(std::io::Cursor::new(bytes.as_ref()))
                .with_guessed_format()
                .ok()?
                .into_dimensions()
                .ok()
        }
        Handle::Path(..) => None,
    }
}
/// Use the same normalized editor crop in lists and detail views. Ordinary
/// programme images have no crop and need no header or dimension read.
pub(crate) fn card_image<'a>(
    handle: Handle,
    crop: Option<ArtworkCrop>,
    size: Size,
    corners: impl Into<Radius>,
) -> Element<'a, UiMessage> {
    let pixels =
        crop.and_then(|crop| dimensions(&handle).map(|size| (crop, size)));
    let mut widget = image(handle)
        .width(size.width)
        .height(size.height)
        .content_fit(ContentFit::Cover)
        .border_radius(picture::corners(corners.into()));
    if let Some((crop, (w, h))) = pixels {
        widget = widget.crop(Rectangle {
            x: u32::from(crop.x) * w / 10000,
            y: u32::from(crop.y) * h / 10000,
            width: (u32::from(crop.width) * w / 10000).max(1),
            height: (u32::from(crop.height) * h / 10000).max(1),
        });
    }
    widget.into()
}
pub(super) fn artwork_image<'a>(
    iid: Option<Uuid>,
    size: Option<ImageSize>,
    crop: ArtworkCrop,
    preview: Option<Handle>,
    width: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let handle = preview.or_else(|| {
        iid.zip(size).and_then(|(iid, size)| handle_for(iid, size))
    });
    let place = Size::new(width, height);
    let corner = picture::corner(place);
    if let Some(handle) = handle {
        return card_image(handle, Some(crop), place, corner);
    }
    let placeholder: Element<'a, UiMessage> = if width < 80.0 || iid.is_none() {
        text(lucide_icons::Icon::Image.unicode())
            .font(iced::Font::with_name("lucide"))
            .size((width * 0.3).clamp(16.0, 32.0))
            .color(theme::MediaServerTheme::TEXT_SECONDARY)
            .into()
    } else {
        text(if size.is_none() {
            "Artwork unavailable"
        } else {
            "Loading artwork…"
        })
        .size(13)
        .color(theme::MediaServerTheme::TEXT_SECONDARY)
        .into()
    };
    container(placeholder)
        .center_x(width)
        .center_y(height)
        .style(theme::cover(corner))
        .into()
}
pub(super) struct Preview {
    pub iid: Option<Uuid>,
    pub size: Option<ImageSize>,
    pub crop: ArtworkCrop,
    pub preview: Option<Handle>,
}
pub(super) fn preview(state: &State, e: &Editor) -> Preview {
    let index = e.variant.index();
    let base = variants(&e.base)[index];
    let selection = e.overrides[index].as_ref();
    let (iid, preview) = match selection.map(|s| &s.source) {
        Some(ArtworkSelection::Existing { iid }) => (Some(*iid), None),
        Some(ArtworkSelection::Upload { upload_id }) => e
            .uploads
            .iter()
            .find(|s| s.upload.upload_id == *upload_id)
            .map(|s| (Some(s.upload.iid), s.preview.clone()))
            .unwrap_or((None, None)),
        None => (
            base.filter(|v| v.origin == ArtworkOrigin::Automatic)
                .map(|v| v.iid),
            None,
        ),
    };
    let size = iid.and_then(|iid| {
        let shown =
            base.filter(|v| v.iid == iid)
                .cloned()
                .unwrap_or(ArtworkVariant {
                    iid,
                    origin: ArtworkOrigin::Selected,
                    crop: ArtworkCrop::default(),
                    image_source: None,
                });
        shown.image_size(
            e.variant.category(),
            e.known_sources[index],
            source_metadata(state),
        )
    });
    let crop = selection.map(|s| s.crop).unwrap_or_default();
    Preview {
        iid,
        size,
        crop,
        preview,
    }
}
