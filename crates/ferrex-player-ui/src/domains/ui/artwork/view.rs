use super::*;
use crate::domains::ui::theme;
use ferrex_model::{ImageRequest, ImageSize};
use iced::{
    ContentFit, Element, Length, Rectangle,
    widget::{
        button, column, container, image, responsive, row, scrollable, slider,
        text, text_input,
    },
};

pub fn entry<'a>(
    state: &'a State,
    entity: Entity,
    title: &str,
    allowed: bool,
) -> Element<'a, UiMessage> {
    let art = &state.domains.ui.state.artwork;
    if !allowed || art.session.is_none() {
        return iced::widget::Space::new().into();
    }
    let failed = art.failed.contains(&entity) || art.recovery_error.is_some();
    let message = if failed {
        Message::Reload
    } else {
        Message::Open(entity, title.to_owned())
    };
    let entry = control(
        if art.recovery.is_some() {
            "Recover artwork save"
        } else if failed {
            "Retry artwork"
        } else {
            "Edit artwork"
        },
        message,
        failed
            || art.journal.is_some()
                && (art.recovery.is_some()
                    || art.presentations.contains_key(&entity)),
        false,
        if state.interface_mode.is_tenfoot() {
            state.domains.ui.state.size_provider.scale_font(23.)
        } else {
            state.domains.ui.state.size_provider.font.caption
        },
        state.domains.ui.state.size_provider.scale,
        format!("artwork-entry:{entity:?}"),
    );
    if let Some(error) = &art.recovery_error {
        column![
            entry,
            text(error)
                .size(state.domains.ui.state.size_provider.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY)
        ]
        .into()
    } else if art.cleanup_notice == Some(entity) {
        column![entry, text("Unused uploads couldn’t be removed now. They will expire automatically.")
            .size(state.domains.ui.state.size_provider.font.caption)
            .color(theme::MediaServerTheme::TEXT_SECONDARY)]
            .spacing(4.0)
            .into()
    } else {
        entry
    }
}
fn control<'a>(
    label: &'static str,
    message: Message,
    enabled: bool,
    primary: bool,
    font: f32,
    scale: f32,
    id: String,
) -> Element<'a, UiMessage> {
    let event: UiMessage = message.into();
    let button = button(text(label).size(font))
        .on_press_maybe(enabled.then(|| event.clone()))
        .padding([8.0 * scale, 12.0 * scale])
        .style(if !enabled {
            theme::Button::Disabled.style()
        } else if primary {
            theme::Button::Primary.style()
        } else {
            theme::Button::Secondary.style()
        });
    if enabled {
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            button,
            event,
            scale,
            iced::widget::Id::from(id),
        )
    } else {
        button.into()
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
    width: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let pixels =
        crop.and_then(|crop| dimensions(&handle).map(|size| (crop, size)));
    let mut widget = image(handle)
        .width(width)
        .height(height)
        .content_fit(ContentFit::Cover);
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
    if let Some(handle) = handle {
        return card_image(handle, Some(crop), width, height);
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
        .style(theme::Container::HeaderAccent.style())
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

pub fn editor_view(state: &State) -> Option<Element<'_, UiMessage>> {
    let e = state.domains.ui.state.artwork.editor.as_ref()?;
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    Some(
        responsive(move |bounds| {
            let editable = !e.busy
                && !e.unknown
                && !e.conflict
                && e.pending_upload.is_none();
            let index=e.variant.index();
            let base=variants(&e.base)[index];
            let Preview{iid,size,crop,preview}=preview(state,e);
            let available_width = (bounds.width - 48.0 * scale).max(120.0);
            let preview_height = (bounds.height * 0.36)
                .clamp(120.0 * scale, 340.0 * scale)
                .min(available_width * 1.5);
            let (pw, ph) = if e.variant == Variant::Poster {
                (preview_height / 1.5, preview_height)
            } else {
                (
                    (preview_height * 16.0 / 9.0).min(available_width),
                    preview_height.min(available_width * 9.0 / 16.0),
                )
            };
            let action = |label: &'static str,message: Message,enabled: bool| {
                let primary = matches!(&message,Message::Save);
                control(label,message,enabled,primary,sizes.font.body,scale,format!("artwork-{label}"))
            };
            let tabs = row([Variant::Poster,Variant::Backdrop,Variant::Thumbnail].into_iter().map(|variant|
                control(variant.label(),Message::Variant(variant),editable,variant==e.variant,sizes.font.body,scale,format!("artwork-{}",variant.label()))
            )).spacing(8).wrap();
            let title = column![
                text("Artwork").size(sizes.font.title),
                text(e.title.clone()).size(sizes.font.subtitle)
            ]
            .spacing(6);
            let mut controls = column![
                tabs,
                row![
                    action("Upload image", Message::PickFile, editable),
                    action("Use automatic", Message::Automatic, editable)
                ]
                .spacing(8)
                .wrap(),
                text("JPEG, PNG or WebP · up to 8 MiB")
                    .size(sizes.font.caption)
                    .color(theme::MediaServerTheme::TEXT_SECONDARY),
            ]
            .spacing(12);
            if editable && iid.is_some() {
                controls = controls
                    .push(text("Crop and position").size(sizes.font.subtitle))
                    .push(text("Zoom").size(sizes.font.caption))
                    .push(
                        slider(
                            1.0..=4.0,
                            10000.0 / f32::from(crop.width),
                            |v| Message::Zoom(v).into(),
                        ).style(theme::Slider::style())
                        .step(0.05),
                    )
                    .push(text("Horizontal position").size(sizes.font.caption))
                    .push(
                        slider(
                            0.0..=1.0,
                            if crop.width == 10000 {
                                0.5
                            } else {
                                f32::from(crop.x)
                                    / f32::from(10000 - crop.width)
                            },
                            |v| Message::Horizontal(v).into(),
                        ).style(theme::Slider::style())
                        .step(0.01),
                    )
                    .push(text("Vertical position").size(sizes.font.caption))
                    .push(
                        slider(
                            0.0..=1.0,
                            if crop.height == 10000 {
                                0.5
                            } else {
                                f32::from(crop.y)
                                    / f32::from(10000 - crop.height)
                            },
                            |v| Message::Vertical(v).into(),
                        ).style(theme::Slider::style())
                        .step(0.01),
                    );
            }
            let preview = container(artwork_image(iid, size, crop, preview, pw, ph))
                .center_x(Length::Fill);
            let panel: Element<'_, UiMessage> = if available_width
                > 720.0 * scale
                && bounds.height > 500.0 * scale
            {
                row![
                    preview.width(Length::FillPortion(2)),
                    controls.width(Length::FillPortion(3))
                ]
                .spacing(24.0 * scale)
                .into()
            } else {
                column![preview, controls].spacing(16.0 * scale).into()
            };
            let mut content = column![title, panel].spacing(18.0 * scale);
            if let Some(error) = &e.error {
                content = content.push(
                    text(error.clone())
                        .size(sizes.font.body)
                        .color(theme::MediaServerTheme::WARNING),
                );
            }
            if e.pending_upload.is_some() && !e.busy {
                content = content.push(action(
                    "Retry upload",
                    Message::RetryUpload,
                    true,
                ));
            }
            if editable {
                content = content.push(text("Choose existing artwork").size(sizes.font.subtitle))
                    .push(text_input("Search titles in your libraries", &e.search.query).style(theme::TextInput::style())
                        .on_input(|q| Message::Query(q).into()).size(sizes.font.body).padding(10));
                if base.is_some() {
                    content = content.push(action("Use current image", Message::Current, true));
                }
                let mut choices = row![].spacing(12);
                for choice in &e.search.choices {
                    let card = column![
                        artwork_image(Some(choice.iid), Some(choice.category.image_size()), ArtworkCrop::default(), None, 96.0 * scale, 144.0 * scale),
                        text(choice.title.clone()).size(sizes.font.caption).width(96.0 * scale)
                    ].spacing(6);
                    if let Some(request) = &e.search.request {
                        let event: UiMessage = Message::Select(CandidateSelection { request: request.id, visit: e.visit, variant: e.variant, iid: choice.iid }).into();
                        choices = choices.push(crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                            button(card).on_press(event.clone()).padding(6).style(theme::Button::MediaCard.style()),
                            event, scale, iced::widget::Id::from(format!("artwork-candidate:{}:{}", request.id, choice.iid))));
                    }
                }
                if !e.search.choices.is_empty() { content = content.push(choices.wrap()); }
                if e.search.loading {
                    content = content.push(text("Searching artwork…").size(sizes.font.body));
                } else if let Some(error) = &e.search.error {
                    content = content.push(text(error.clone()).size(sizes.font.body))
                        .push(action("Retry search", Message::RetrySearch, true));
                } else if e.search.choices.is_empty() {
                    content = content.push(text(if e.search.query.trim().is_empty() {
                        "Search titles in your libraries."
                    } else { "No matching artwork found. Try another title." }).size(sizes.font.body));
                }
                if e.search.more { content = content.push(text("More titles match. Refine your search.").size(sizes.font.caption)); }
            }
            if e.busy {
                content = content.push(text("Working…").size(sizes.font.body));
            }
            let actions = row![
                action(
                    if e.unknown {
                        "Retry original save"
                    } else {
                        "Save artwork"
                    },
                    Message::Save,
                    e.can_save()
                ),
                action("Reset all to automatic", Message::Reset, editable),
                action(
                    if e.unknown {
                        "Check save and close"
                    } else {
                        "Close"
                    },
                    Message::Close,
                    !e.busy
                ),
            ]
            .spacing(10)
            .wrap();
            column![
                scrollable(content.padding(24.0 * scale)).height(Length::Fill),
                container(actions).padding(16.0 * scale)
            ]
            .height(Length::Fill)
            .into()
        })
        .into(),
    )
}
