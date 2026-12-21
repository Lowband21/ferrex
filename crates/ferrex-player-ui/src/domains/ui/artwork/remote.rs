//! Channel artwork uses the shared editor, authorized search and save journal.
//! Only the on-screen keyboard and page transitions belong to the TV view.
use super::*;
use crate::domains::ui::{
    channels::{
        authoring::personal::PresentationContext as Context,
        keypad::{Input, Key, Kind},
    },
    shell_ui::{UiShellMessage, tenfoot},
    views::tenfoot::channels::{controls::domain_action, input},
    widgets::keyboard_action::keyboard_action_with_id_and_focus_ring,
};
use iced::{
    Alignment, Element, Length,
    widget::{Id, button, column, container, responsive, row, scrollable},
};

#[derive(Debug, Default)]
pub(super) enum Page {
    #[default]
    Editor,
    Keyboard(Input, bool),
    Library,
    Discard(Uuid),
}

#[derive(Debug, Clone)]
pub struct Action {
    visit: Uuid,
    variant: Variant,
    intent: Intent,
}

#[derive(Debug, Clone)]
enum Intent {
    Search,
    Key(Uuid, Key),
    Back,
    Discard(Uuid),
    Edit(Box<Message>),
}

impl Editor {
    fn event(&self, intent: Intent) -> Message {
        Message::Remote(Action {
            visit: self.visit,
            variant: self.variant,
            intent,
        })
    }
    fn action(&self, intent: Intent) -> DomainMessage {
        DomainMessage::Ui(self.event(intent).into())
    }
}

fn current(root: &State) -> Option<&Editor> {
    if !root.interface_mode.is_tenfoot()
        || !matches!(root.domains.ui.state.view, ViewState::Channels)
    {
        return None;
    }
    root.domains
        .ui
        .state
        .artwork
        .editor
        .as_ref()
        .filter(|e| matches!(e.return_entity, Entity::Channel(_)))
}

pub(crate) fn active(root: &State) -> bool {
    current(root).is_some()
}

// Let the normal window, authority, generation and key-repeat guards run.
// Navigation outside the modal can only request Back, never activate a
// background channel or retry an unconfirmed save.
pub(crate) fn routes_input(shell: &UiShellMessage) -> bool {
    use tenfoot::Message as T;
    matches!(
        shell,
        UiShellMessage::MainWindowOpened(_)
            | UiShellMessage::MainWindowFocused
            | UiShellMessage::MainWindowUnfocused
            | UiShellMessage::RawWindowClosed(_)
            | UiShellMessage::ToggleFullscreen
            | UiShellMessage::TenFoot(
                T::Input(_)
                    | T::WindowInput { .. }
                    | T::WidgetInput { .. }
                    | T::GamepadInput { .. }
                    | T::NativeInputApplied { .. }
                    | T::RememberRemote { .. }
            )
    )
}

pub(crate) fn back(root: &mut State) -> DomainUpdateResult {
    let Some(e) = current(root) else {
        return DomainUpdateResult::task(Task::none());
    };
    super::update(root, e.event(Intent::Back))
}

pub(crate) fn scope(root: &State) -> Option<(String, Id, DomainMessage)> {
    let e = current(root)?;
    let (page, preferred) = match &root.domains.ui.state.artwork.page {
        Page::Keyboard(input, _) => {
            (format!("input:{}", input.id), Id::from("channel-entry:0:0"))
        }
        Page::Library => ("library".to_owned(), Id::from("artwork-search")),
        Page::Discard(token) => {
            (format!("discard:{token}"), Id::from("artwork-keep"))
        }
        Page::Editor => (
            "editor".to_owned(),
            Id::from(format!("artwork-{}", e.variant.label())),
        ),
    };
    Some((
        format!("channel-art:{}:{page}", e.visit),
        preferred,
        e.action(Intent::Back),
    ))
}

pub(super) fn update(root: &mut State, action: Action) -> DomainUpdateResult {
    let nothing = || DomainUpdateResult::task(Task::none());
    if !active(root) {
        return nothing();
    }
    let art = &mut root.domains.ui.state.artwork;
    let Some(e) = art.editor.as_ref().filter(|e| {
        e.visit == action.visit && e.variant == action.variant && !e.busy
    }) else {
        return nothing();
    };
    let editable = !e.unknown && !e.conflict && e.pending_upload.is_none();
    let message = match (&mut art.page, action.intent) {
        (Page::Editor | Page::Library, Intent::Search) if editable => {
            art.page = Page::Keyboard(
                Input::new(
                    "Find artwork by title",
                    Kind::Search,
                    &e.search.query,
                ),
                matches!(art.page, Page::Library),
            );
            return nothing();
        }
        (Page::Keyboard(input, return_to_library), Intent::Key(id, key))
            if id == input.id =>
        {
            let Some(accept) = input.press(key) else {
                return nothing();
            };
            if !accept {
                art.page = if *return_to_library {
                    Page::Library
                } else {
                    Page::Editor
                };
                return nothing();
            }
            let query = input.text.clone();
            art.page = Page::Library;
            Message::Query(query)
        }
        (Page::Library, Intent::Edit(message)) if editable => match *message {
            Message::Select(token)
                if e.search.accepts(token, e.visit, e.variant) =>
            {
                art.page = Page::Editor;
                Message::Select(token)
            }
            Message::RetrySearch => Message::RetrySearch,
            _ => return nothing(),
        },
        (Page::Editor, Intent::Edit(message)) => match *message {
            Message::Save if e.can_save() => Message::Save,
            Message::RetryUpload if e.pending_upload.is_some() => {
                Message::RetryUpload
            }
            edit @ (Message::Zoom(_)
            | Message::Horizontal(_)
            | Message::Vertical(_)
            | Message::Current
            | Message::Automatic
            | Message::Variant(_)
            | Message::PickFile
            | Message::Reset)
                if editable =>
            {
                edit
            }
            _ => return nothing(),
        },
        (Page::Editor, Intent::Back) if !e.unknown => {
            if e.has_changes() || e.pending_upload.is_some() {
                art.page = Page::Discard(Uuid::new_v4());
                return nothing();
            }
            Message::Close
        }
        (Page::Discard(expected), Intent::Discard(token))
            if *expected == token && !e.unknown =>
        {
            art.page = Page::Editor;
            Message::Close
        }
        (Page::Keyboard(_, true), Intent::Back) => {
            art.page = Page::Library;
            return nothing();
        }
        (_, Intent::Back) => {
            art.page = Page::Editor;
            return nothing();
        }
        _ => return nothing(),
    };
    super::update(root, message)
}

fn edit(message: Message) -> Intent {
    Intent::Edit(Box::new(message))
}

pub(crate) fn view(root: &State) -> Option<Element<'_, DomainMessage>> {
    let e = current(root)?;
    let c = Context::new(root);
    let content = match &root.domains.ui.state.artwork.page {
        Page::Keyboard(keypad, _) => {
            return Some(input::view(c, keypad, move |id, key| {
                e.action(Intent::Key(id, key))
            }));
        }
        Page::Discard(token) => container(
            scrollable(
                column![
                    c.label("Discard artwork changes?", 32.),
                    c.muted(&e.title, 24.),
                    c.muted("Your saved cover will stay as it is.", 22.),
                    row![
                        domain_action(
                            c,
                            Id::from("artwork-keep"),
                            "Keep editing",
                            Some(e.action(Intent::Back)),
                            true
                        ),
                        domain_action(
                            c,
                            Id::from("artwork-discard"),
                            "Discard changes",
                            Some(e.action(Intent::Discard(*token))),
                            false
                        ),
                    ]
                    .spacing(c.scale(14.))
                    .wrap()
                ]
                .spacing(c.scale(18.))
                .max_width(c.scale(720.)),
            )
            .id("channel-art-confirm"),
        )
        .center(Length::Fill)
        .into(),
        Page::Library => library(c, e),
        Page::Editor => {
            responsive(move |bounds| panel(c.measured(bounds), e)).into()
        }
    };
    Some(
        container(content)
            .padding(c.scale(24.))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| c.palette.panel(c.palette.background))
            .into(),
    )
}

fn library<'a>(c: Context<'a>, e: &'a Editor) -> Element<'a, DomainMessage> {
    let mut content = column![
        c.label(
            format!(
                "Choose a {} for {}",
                e.variant.label().to_lowercase(),
                e.title
            ),
            30.
        ),
        row![
            domain_action(
                c,
                Id::from("artwork-search"),
                if e.search.query.trim().is_empty() {
                    "Search titles".to_owned()
                } else {
                    format!("Search   ·   {}", e.search.query)
                },
                Some(e.action(Intent::Search)),
                false
            ),
            domain_action(
                c,
                Id::from("artwork-return"),
                "Back to artwork",
                Some(e.action(Intent::Back)),
                false
            ),
        ]
        .spacing(c.scale(14.))
        .wrap()
    ]
    .spacing(c.scale(18.));
    if e.search.loading {
        content = content.push(c.muted("Searching your libraries…", 22.));
    } else if let Some(error) = &e.search.error {
        content = content.push(c.muted(error, 22.)).push(domain_action(
            c,
            Id::from("artwork-retry"),
            "Retry search",
            Some(e.action(edit(Message::RetrySearch))),
            true,
        ));
    } else if e.search.choices.is_empty() {
        content = content.push(c.muted(
            if e.search.query.trim().is_empty() {
                "Search by movie, series or episode title."
            } else {
                "No matching artwork. Try a different title."
            },
            22.,
        ));
    } else if let Some(request) = &e.search.request {
        let mut choices = row![].spacing(c.scale(16.));
        for choice in &e.search.choices {
            let (w, h) = if e.variant == Variant::Poster {
                (c.scale(146.), c.scale(219.))
            } else {
                (c.scale(256.), c.scale(144.))
            };
            let card = column![
                view::artwork_image(
                    Some(choice.iid),
                    Some(choice.category.image_size()),
                    ArtworkCrop::default(),
                    None,
                    w,
                    h
                )
                .map(DomainMessage::Ui),
                c.label(&choice.title, 19.).width(w)
            ]
            .spacing(c.scale(8.));
            let action = e.action(edit(Message::Select(CandidateSelection {
                request: request.id,
                visit: e.visit,
                variant: e.variant,
                iid: choice.iid,
            })));
            let button = button(card)
                .padding(c.scale(8.))
                .on_press(action.clone())
                .style(crate::domains::ui::theme::Button::MediaCard.style());
            choices = choices.push(keyboard_action_with_id_and_focus_ring(
                button,
                action,
                c.scale(1.5),
                Id::from(format!(
                    "channel-cover:{}:{}",
                    request.id, choice.iid
                )),
                c.palette.ink,
            ));
        }
        content = content.push(choices.wrap());
        if e.search.more {
            content = content
                .push(c.muted("More titles match. Refine your search.", 21.));
        }
    }
    scrollable(content.padding(iced::Padding::ZERO.right(c.scale(12.))))
        .id("channel-art-library")
        .height(Length::Fill)
        .into()
}

fn panel<'a>(c: Context<'a>, e: &'a Editor) -> Element<'a, DomainMessage> {
    let active =
        !e.busy && !e.conflict && !e.unknown && e.pending_upload.is_none();
    let index = e.variant.index();
    let base = variants(&e.base)[index];
    let selected = e.overrides[index].is_some();
    let view::Preview {
        iid,
        size,
        preview,
        crop,
    } = view::preview(c.root, e);
    let action = |label: &'static str,
                  message: Message,
                  enabled: bool,
                  selected: bool| {
        domain_action(
            c,
            Id::from(format!("artwork-{label}")),
            label,
            enabled.then(|| e.action(edit(message))),
            selected,
        )
    };

    let gap = c.scale(14.);
    let side = c.bounds.width >= c.scale(780.);
    let max_width = if side {
        c.bounds.width * 0.38
    } else {
        c.bounds.width - c.scale(28.)
    };
    let h = (c.bounds.height * 0.5).min(c.scale(360.)).max(c.scale(64.));
    let ratio = if e.variant == Variant::Poster {
        2. / 3.
    } else {
        16. / 9.
    };
    let width = (h * ratio).min(max_width.max(1.));
    let preview = column![
        container(
            view::artwork_image(iid, size, crop, preview, width, width / ratio)
                .map(DomainMessage::Ui)
        )
        .center_x(Length::Fill),
        c.label(
            if selected {
                "Custom image"
            } else {
                "Automatic"
            },
            21.
        )
        .color(c.palette.accent),
        c.muted(
            match e.variant {
                Variant::Backdrop => "Wide cover for the guide",
                Variant::Poster => "Portrait cover for smaller cards",
                Variant::Thumbnail => "Compact cover for programme lists",
            },
            19.
        )
    ]
    .align_x(Alignment::Center)
    .spacing(c.scale(8.))
    .width(Length::Fill);

    let mut settings = column![c.label(&e.title, 28.)].spacing(gap);
    if let Some(error) = &e.error {
        settings = settings.push(c.label(error, 22.));
    }
    if e.pending_upload.is_some() && !e.busy {
        settings = settings.push(action(
            "Retry upload",
            Message::RetryUpload,
            true,
            true,
        ));
    }
    if active {
        let mut tabs = row![].spacing(c.scale(10.));
        for variant in [Variant::Backdrop, Variant::Poster, Variant::Thumbnail]
        {
            tabs = tabs.push(action(
                variant.label(),
                Message::Variant(variant),
                true,
                variant == e.variant,
            ));
        }
        settings = settings
            .push(tabs.wrap())
            .push(
                row![
                    domain_action(
                        c,
                        Id::from("artwork-search"),
                        "Choose from library",
                        Some(e.action(Intent::Search)),
                        true
                    ),
                    action("Upload image", Message::PickFile, true, false)
                ]
                .spacing(c.scale(10.))
                .wrap(),
            )
            .push(c.muted("JPEG, PNG or WebP   ·   Up to 8 MiB", 19.));
        if iid.is_some() {
            let zoom = 10000. / f32::from(crop.width.max(1));
            let axis = |offset: u16, extent: u16| {
                if extent < 10000 {
                    f32::from(offset) / f32::from(10000 - extent)
                } else {
                    0.5
                }
            };
            let x = axis(crop.x, crop.width);
            let y = axis(crop.y, crop.height);
            settings = settings.push(
                row![
                    action(
                        "Zoom out",
                        Message::Zoom(zoom - 0.1),
                        zoom > 1.,
                        false
                    ),
                    c.label(format!("{:.0}%", 100. * zoom), 22.),
                    action(
                        "Zoom in",
                        Message::Zoom(zoom + 0.1),
                        zoom < 4.,
                        false
                    ),
                ]
                .align_y(Alignment::Center)
                .spacing(gap)
                .wrap(),
            );
            if crop.width < 10000 || crop.height < 10000 {
                settings = settings.push(c.muted("Move the crop", 20.)).push(
                    row![
                        action(
                            "Left",
                            Message::Horizontal(x - 0.05),
                            x > 0. && crop.width < 10000,
                            false
                        ),
                        action(
                            "Right",
                            Message::Horizontal(x + 0.05),
                            x < 1. && crop.width < 10000,
                            false
                        ),
                        action(
                            "Up",
                            Message::Vertical(y - 0.05),
                            y > 0. && crop.height < 10000,
                            false
                        ),
                        action(
                            "Down",
                            Message::Vertical(y + 0.05),
                            y < 1. && crop.height < 10000,
                            false
                        ),
                    ]
                    .spacing(c.scale(10.))
                    .wrap(),
                );
            }
        }
        settings = settings
            .push(
                row![
                    action(
                        "Use automatic",
                        Message::Automatic,
                        selected,
                        false
                    ),
                    action(
                        "Use saved image",
                        Message::Current,
                        base.is_some(),
                        false
                    ),
                ]
                .spacing(c.scale(10.))
                .wrap(),
            )
            .push(action(
                "Reset all to automatic",
                Message::Reset,
                e.overrides.iter().any(Option::is_some),
                false,
            ));
    }
    let tools = container(settings)
        .padding(iced::Padding::ZERO.right(gap))
        .width(Length::Fill);
    let body: Element<'a, DomainMessage> = if side {
        row![
            container(preview).width(max_width),
            scrollable(tools)
                .id("channel-art-tools")
                .height(Length::Fill)
        ]
        .spacing(c.scale(24.))
        .height(Length::Fill)
        .into()
    } else {
        scrollable(column![preview, tools].spacing(gap))
            .id("channel-art-tools")
            .height(Length::Fill)
            .into()
    };
    let mut footer = row![].spacing(gap).align_y(Alignment::Center);
    if e.busy {
        footer = footer.push(c.muted("Working…", 21.));
    } else {
        footer = footer.push(action(
            if e.unknown {
                "Retry original save"
            } else {
                "Save artwork"
            },
            Message::Save,
            e.can_save(),
            true,
        ));
        if !e.unknown {
            footer = footer.push(domain_action(
                c,
                Id::from("artwork-close"),
                "Close",
                Some(e.action(Intent::Back)),
                false,
            ));
        }
        if e.has_changes() && !e.unknown {
            footer = footer.push(c.muted("Unsaved changes", 20.));
        }
    }
    column![body, footer.wrap()]
        .spacing(gap)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::channels::authoring::personal::model::Route;

    #[tokio::test]
    async fn channel_artwork_never_discards_another_editor_or_its_retained_board()
     {
        let mut root = Box::new(
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await,
        );
        root.interface_mode = crate::state::InterfaceMode::TenFoot;
        root.domains.ui.state.view = ViewState::Channels;
        let personal = Uuid::new_v4();
        let lineup = Uuid::new_v4();
        root.domains.ui.state.channels.personal.presentation.route =
            Route::Board(personal);
        root.domains.ui.state.channels.selected = Some(lineup);
        assert_eq!(channel_route(&root), Some(Entity::Channel(personal)));
        root.domains.ui.state.channels.personal_finite = true;
        assert_eq!(channel_route(&root), Some(Entity::Channel(lineup)));
        seed_channel_artwork(&mut root, lineup);
        let event =
            |root: &State, intent: Intent| current(root).unwrap().event(intent);
        let stale = event(&root, edit(Message::Automatic));
        drop(back(&mut root));
        let Page::Discard(token) = root.domains.ui.state.artwork.page else {
            panic!("expected a confirmation")
        };
        let discard = event(&root, Intent::Discard(token));
        drop(back(&mut root));
        drop(back(&mut root));
        drop(super::super::update(&mut root, discard));
        assert!(
            matches!(root.domains.ui.state.artwork.page,Page::Discard(next) if next!=token)
        );
        seed_channel_artwork(&mut root, lineup);
        drop(super::super::update(&mut root, stale));
        assert!(current(&root).unwrap().overrides[1].is_some());
        let change = event(&root, edit(Message::Automatic));
        drop(super::super::update(&mut root, change));
        assert!(current(&root).unwrap().overrides[1].is_none());
    }
}
