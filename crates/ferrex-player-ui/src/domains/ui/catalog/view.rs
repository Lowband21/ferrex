//! Desktop controls for a single checked visit. Only in-memory cover handles
//! enter Iced and no item fields are written to the shell's saved routes.
use super::*;
use crate::domains::ui::theme::{Button, Container, MediaServerTheme};
use iced::{
    Alignment, ContentFit, Element, Length,
    widget::{
        Space, button, column, container, row, scrollable, text, text_input,
    },
};

fn family(code: &str) -> &str {
    match code {
        "movies" => "Movies",
        "tvshows" => "TV shows",
        "personal_videos" => "Personal Videos",
        "music" => "Music",
        "podcasts" => "Podcasts",
        "audiobooks" => "Audiobooks",
        "creator_videos" => "Creator videos",
        "books" => "Books",
        "comics" => "Comics",
        "photos" => "Photos",
        _ => "Library",
    }
}
fn kind(code: &str) -> &str {
    match code {
        "film.movie" => "Movie",
        "tv.series" => "Series",
        "tv.season" => "Season",
        "tv.episode" => "Episode",
        "personal.video" => "Personal video",
        "creator.upload" => "Upload",
        "music.recording" => "Recording",
        "music.release" => "Release",
        "audio.book" => "Audiobook",
        "podcast.episode" => "Podcast episode",
        "book.volume" => "Book",
        "comic.volume" => "Comic",
        "photo.image" => "Photo",
        _ => "Catalog item",
    }
}
fn caption<'a>(value: impl Into<String>) -> iced::widget::Text<'a> {
    text(value.into())
        .size(15)
        .color(MediaServerTheme::TEXT_SECONDARY)
}

fn action_button<'a>(
    control: iced::widget::Button<'a, UiMessage>,
    action: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    let Some(message) = action else {
        return control.into();
    };
    crate::domains::ui::widgets::keyboard_action::keyboard_action(
        control.on_press(message.clone()),
        message,
        1.0,
    )
}

impl Surface {
    fn control(
        &self,
        label: &'static str,
        action: Action,
        enabled: bool,
        style: Button,
    ) -> Element<'static, UiMessage> {
        let active = enabled
            && (!self.busy || matches!(action, Action::Back | Action::Close));
        action_button(
            button(text(label).size(16))
                .padding([10, 16])
                .style(style.style()),
            active.then(|| {
                UiMessage::Catalog(Message::Click(self.token(), action))
            }),
        )
    }
    fn art_view(
        &self,
        title: &CatalogTitle,
        width: f32,
    ) -> Element<'static, UiMessage> {
        let height = width * 0.66;
        if let Some(handle) =
            title.cover_path.as_ref().and_then(|k| self.covers.get(k))
        {
            image(handle.clone())
                .width(width)
                .height(height)
                .content_fit(ContentFit::Contain)
                .into()
        } else {
            container(caption(kind(&title.kind)))
                .center_x(width)
                .center_y(height)
                .style(Container::Card.style())
                .into()
        }
    }
}

pub(crate) fn view(state: &State) -> Element<'_, DomainMessage> {
    let Some(s) = state.catalog.surface.as_ref() else {
        return Space::new().into();
    };
    let token = s.token();
    let click = move |action| UiMessage::Catalog(Message::Click(token, action));
    let secondary =
        |label, action| s.control(label, action, true, Button::Secondary);
    let primary =
        |label, action| s.control(label, action, true, Button::Primary);
    let selected = s.selected();
    let route = s.nav.visit().route;
    let heading = match route {
        CatalogRoute::Libraries => "Catalog",
        CatalogRoute::Create => "New Personal Videos library",
        CatalogRoute::Sharing { .. } => "Manage access",
        _ => selected.map_or("Library", |l| l.name.as_str()),
    };
    let narrow = state.window_size.width < 720.;
    let mut header = row![secondary("Back", Action::Back)]
        .spacing(16)
        .align_y(Alignment::Center);
    if narrow {
        header = header.push(Space::new().width(Length::Fill));
    } else {
        header = header.push(text(heading).size(26).width(Length::Fill));
    }
    if s.busy && !narrow {
        header = header.push(caption("Working…"))
    }
    header = header
        .push(secondary("Refresh", Action::Refresh))
        .push(s.control("Close", Action::Close, true, Button::Text));
    let mut body = column![].spacing(14).width(Length::Fill);
    if narrow {
        body = body.push(text(heading).size(23));
        if s.busy {
            body = body.push(caption("Working…"));
        }
    }
    if let Some(notice) = &s.notice {
        body = body.push(
            container(text(notice.as_str()).size(16))
                .padding(16)
                .width(Length::Fill)
                .style(Container::Card.style()),
        );
    }
    if playback::uncertain(state) {
        body = body.push(
            row![
                caption("A previous save is waiting for confirmation."),
                secondary("Retry save", Action::Retry)
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        );
    }
    match route {
        CatalogRoute::Libraries => {
            if s.controls.create {
                body = body.push(
                    row![
                        primary("New Personal Videos", Action::Create),
                        caption("Private until you grant access")
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                );
            }
            if s.session.is_some() && s.folders.is_empty() {
                body = body.push(caption(
                    "No libraries are available for this account.",
                ))
            }
            for l in &s.folders {
                let access = if !l.enabled {
                    " · Disabled"
                } else if l.is_private {
                    " · Private"
                } else {
                    ""
                };
                body = body.push(action_button(
                    button(
                        row![
                            column![
                                text(&l.name).size(21),
                                caption(format!(
                                    "{}{access}",
                                    family(&l.family)
                                ))
                            ]
                            .spacing(5),
                            Space::new().width(Length::Fill),
                            text("›").size(24)
                        ]
                        .align_y(Alignment::Center),
                    )
                    .padding(16)
                    .width(Length::Fill)
                    .style(Button::Secondary.style()),
                    (l.enabled && !s.busy)
                        .then(|| click(Action::Titles(l.id.clone()))),
                ));
            }
        }
        CatalogRoute::Create => {
            body = body.push(caption(
                "Only you have access at first. Ferrex watches these folders and leaves the originals untouched.",
            ))
                .push(text_input("Library name", &s.name)
                    .on_input(move |name| click(Action::Name(name))).padding(12))
                .push(text("Selected folders").size(19));
            if s.roots.is_empty() {
                body = body
                    .push(caption("Choose one or more folders on the server."))
            }
            for root in &s.roots {
                body = body.push(
                    row![
                        text(root),
                        Space::new().width(Length::Fill),
                        secondary("Remove", Action::Choose(root.clone()))
                    ]
                    .align_y(Alignment::Center),
                );
            }
            body = body
                .push(s.control(
                    "Create private library",
                    Action::Register,
                    !s.name.trim().is_empty() && !s.roots.is_empty(),
                    Button::Primary,
                ))
                .push(text(format!("Server media / {}", s.parent)).size(20));
            if !s.parent.is_empty() {
                body = body.push(secondary(
                    "Up one folder",
                    Action::Parent(
                        s.parent.rsplit_once('/').map_or("", |p| p.0).into(),
                    ),
                ));
            }
            for source in &s.sources {
                let path = s.path(&source.name);
                let picked = s.roots.contains(&path);
                let select = s.control(
                    if picked {
                        "Selected"
                    } else if !source.selectable {
                        "In use"
                    } else {
                        "Add folder"
                    },
                    Action::Choose(path.clone()),
                    source.selectable && !picked,
                    Button::Secondary,
                );
                body = body.push(
                    row![
                        text(&source.name),
                        Space::new().width(Length::Fill),
                        secondary("Open", Action::Parent(path)),
                        select
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                );
            }
            if s.sources.is_empty() && !s.busy {
                body = body.push(caption("No more folders available here."))
            }
        }
        CatalogRoute::Sharing { .. } => {
            body = body
                .push(text(selected.map_or("", |l| l.name.as_str())).size(22))
                .push(caption(
                    "Only invited accounts with library permission can see it. Search by exact username.",
                ))
                .push(row![
                    text_input("Username", &s.query)
                        .on_input(move |value| click(Action::Username(value)))
                        .on_submit(click(Action::Find)).padding(10),
                    primary("Find", Action::Find),
                ].spacing(12));
            for person in &s.people {
                let label = if !person.eligible {
                    "Blocked by content permissions"
                } else if person.shared {
                    "Has access"
                } else {
                    "No access"
                };
                body = body.push(
                    row![
                        column![
                            text(&person.username).size(19),
                            caption(label)
                        ]
                        .spacing(4),
                        Space::new().width(Length::Fill),
                        s.control(
                            if person.shared {
                                "Revoke access"
                            } else {
                                "Grant access"
                            },
                            Action::Share(person.clone()),
                            person.shared || person.eligible,
                            if person.shared {
                                Button::Destructive
                            } else {
                                Button::Primary
                            }
                        )
                    ]
                    .align_y(Alignment::Center),
                );
            }
            if s.people.is_empty() && !s.busy {
                body = body.push(caption("No matching accounts."))
            }
        }
        CatalogRoute::Titles { .. } | CatalogRoute::Children { .. } => {
            if let CatalogRoute::Children { scheme, .. } = s.nav.visit().route {
                body = body.push(
                    text(if scheme == "season" {
                        "Seasons"
                    } else {
                        "Episodes"
                    })
                    .size(24),
                );
            }
            if let Some(folder) = selected {
                let mut actions = row![
                    caption(family(&folder.family)),
                    Space::new().width(Length::Fill)
                ]
                .spacing(12)
                .align_y(Alignment::Center);
                if s.controls.owned.contains(&folder.id) {
                    actions = actions
                        .push(secondary("Manage access", Action::People));
                    if s.controls.scan {
                        actions =
                            actions.push(primary("Scan folders", Action::Scan));
                    }
                }
                body = body.push(actions);
            }
            if let Some(page) = &s.page {
                if page.titles.is_empty() {
                    body = body.push(caption(
                        "No titles here yet. A scan finds supported files in these folders.",
                    ))
                }
                for title in &page.titles {
                    let label = if title.available {
                        kind(&title.kind)
                    } else {
                        "Unavailable or unsupported"
                    };
                    body = body.push(action_button(
                        button(
                            row![
                                s.art_view(title, 120.),
                                column![
                                    text(&title.title).size(21),
                                    caption(label)
                                ]
                                .spacing(6)
                            ]
                            .spacing(20)
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .padding(10)
                        .style(Button::Secondary.style()),
                        (!s.busy).then(|| {
                            click(Action::Detail(title.target.item.clone()))
                        }),
                    ));
                }
            }
        }
        CatalogRoute::Detail { .. } | CatalogRoute::Playing { .. } => {
            if let Some(detail) = &s.detail {
                let title = &detail.summary;
                let mut facts = column![
                    caption(kind(&title.kind)),
                    text(&title.title).size(30)
                ]
                .spacing(12);
                if let Some(date) = &detail.published_on {
                    facts = facts.push(caption(date))
                }
                if let Some(album) = &detail.album {
                    facts = facts.push(text(album))
                }
                for credit in detail.credits.iter().take(5) {
                    facts = facts.push(caption(format!(
                        "{} · {}",
                        credit.role, credit.name
                    )))
                }
                for choice in detail.choices.iter().take(4) {
                    facts = facts.push(caption(format!(
                        "{}{}",
                        choice.label.as_deref().unwrap_or(
                            match choice.content.as_str() {
                                "audio_video" => "Video with audio",
                                "video" => "Video",
                                "audio" => "Audio",
                                "text" => "Text",
                                "pages" => "Pages",
                                _ => "Media",
                            }
                        ),
                        if !choice.available {
                            " · Unavailable"
                        } else if !choice.playable {
                            " · Unsupported playback"
                        } else {
                            ""
                        }
                    )));
                }
                let output = playback::supported(state);
                let playable = output
                    && detail.choices.iter().any(|c| c.playable)
                    && playback::can_start(state);
                let action =
                    catalog_action(&title.kind, title.available, true, true);
                if !output
                    && matches!(
                        action,
                        CatalogAction::Viewing
                            | CatalogAction::Video
                            | CatalogAction::Audio
                    )
                {
                    facts = facts.push(caption(
                        "Playback requires the embedded desktop player and a compatible display.",
                    ));
                }
                let ready = viewing::ready(state);
                if !ready
                    && matches!(
                        action,
                        CatalogAction::Viewing | CatalogAction::Episodes
                    )
                {
                    if crate::domains::library::startup::error(state).is_some()
                    {
                        facts = facts
                            .push(caption(
                                "Film and TV details could not load.",
                            ))
                            .push(secondary(
                                "Retry library",
                                Action::RetryLibrary,
                            ));
                    } else {
                        facts =
                            facts.push(caption("Loading film and TV details…"));
                    }
                }
                let full_details = || {
                    s.control(
                        "Full details",
                        Action::Viewing,
                        ready && !s.busy,
                        Button::Secondary,
                    )
                };
                let actions = match action {
                    CatalogAction::Viewing => row![
                        s.control(
                            "Play",
                            Action::Play(false),
                            ready && playable,
                            Button::Primary
                        ),
                        full_details()
                    ],
                    CatalogAction::Episodes => {
                        let series = title.kind == "tv.series";
                        let scheme = if series { "season" } else { "episode" };
                        let mut actions = row![];
                        if detail.orderings.iter().any(|order| order == scheme)
                        {
                            actions = actions.push(primary(
                                if series {
                                    "Browse seasons"
                                } else {
                                    "Browse episodes"
                                },
                                Action::Children,
                            ));
                        }
                        actions.push(full_details())
                    }
                    CatalogAction::Video | CatalogAction::Audio => row![
                        s.control(
                            "Play / resume",
                            Action::Play(false),
                            playable,
                            Button::Primary
                        ),
                        s.control(
                            "From start",
                            Action::Play(true),
                            playable,
                            Button::Secondary
                        )
                    ],
                    CatalogAction::Unavailable => {
                        row![caption("This source is unavailable.")]
                    }
                    CatalogAction::Unsupported => {
                        row![caption("No supported action on this device.")]
                    }
                };
                facts = facts.push(actions.spacing(12));
                if !playback::can_start(state) {
                    facts = facts.push(caption(
                        "Finish the current session or pending save before playing.",
                    ))
                }
                body = if narrow {
                    body.push(s.art_view(title, 240.)).push(facts)
                } else {
                    body.push(
                        row![
                            s.art_view(title, 280.),
                            facts.width(Length::Fill)
                        ]
                        .spacing(24),
                    )
                };
            }
        }
    }
    if s.previous.len() > 1 || s.next.is_some() {
        body = body.push(
            row![
                s.control(
                    "Previous",
                    Action::Previous,
                    s.previous.len() > 1,
                    Button::Secondary
                ),
                s.control(
                    "Next",
                    Action::Next,
                    s.next.is_some(),
                    Button::Secondary
                )
            ]
            .spacing(12),
        );
    }
    let panel: Element<UiMessage> = container(
        column![
            header,
            scrollable(body.padding([8, 12])).height(Length::Fill)
        ]
        .spacing(20)
        .max_width(1024),
    )
    .padding(24)
    .center_x(Length::Fill)
    .height(Length::Fill)
    .style(Container::Header.style())
    .into();
    panel.map(DomainMessage::Ui)
}
