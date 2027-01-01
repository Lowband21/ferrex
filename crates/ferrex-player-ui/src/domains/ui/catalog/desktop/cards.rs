use super::*;
use crate::domains::ui::{
    theme::Button,
    views::library_surface::{
        ItemKey, LibraryCard, WideAction, view as surface,
    },
    widgets::keyboard_action::keyboard_action_with_id,
};
use iced::widget::{button, text::Wrapping};

fn duration(ms: u64) -> String {
    let whole = ms / 1000;
    if whole >= 3600 {
        format!("{}:{:02}:{:02}", whole / 3600, whole / 60 % 60, whole % 60)
    } else {
        format!("{}:{:02}", whole / 60, whole % 60)
    }
}

fn details(
    title: &CatalogTitle,
    card: Option<&CatalogCard>,
) -> (String, Option<String>, Option<String>) {
    let Some(info) = card else {
        return (poster::metadata(title), None, None);
    };
    let music = title.kind.starts_with("music.");
    let mut fields = Vec::new();
    if !title.available {
        fields.push("Unavailable".to_owned());
    }
    if music {
        fields.extend(
            info.artist.clone().filter(|artist| artist != &title.title),
        );
        fields.extend(info.album.clone().filter(|album| album != &title.title));
    } else {
        fields.extend(
            info.series.clone().filter(|series| series != &title.title),
        );
        if let Some(n) = &info.episode {
            let episode = info.season.map_or_else(
                || format!("E{n}"),
                |season| format!("S{season} E{n}"),
            );
            if !title.title.ends_with(&episode)
                && !title.title.ends_with(&format!(" E{n}"))
            {
                fields.push(episode);
            }
        }
    }
    fields.extend(info.year.map(|y| y.to_string()));
    if fields.is_empty() {
        fields.push(poster::metadata(title));
    }
    let mut quality = vec![];
    if info.video && music {
        quality.push("Music video".into());
    }
    quality.extend(info.duration_ms.filter(|d| *d > 0).map(duration));
    quality.extend(info.quality.clone());
    if info.finished && !music {
        quality.push("Watched".into());
    }
    if info.favorite {
        quality.push("Favorite".into());
    }
    if info.rating > 0 {
        quality.push(format!("★ {}", info.rating));
    }
    let technical = (!quality.is_empty()).then(|| quality.join(" · "));
    let body = info
        .synopsis
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| (!info.genres.is_empty()).then(|| info.genres.join(" · ")));
    (fields.join(" · "), technical, body)
}

pub(super) fn render<'a>(
    state: &'a State,
    s: &'a Surface,
    index: usize,
    geo: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let Some((title, info)) = s.at(index) else {
        return waiting(state, s, geo);
    };
    let art = title
        .cover_path
        .as_ref()
        .and_then(|path| s.covers.get(path));
    let scale = state.domains.ui.state.size_provider.scale;
    if s.music() || s.mode == ViewMode::Posters {
        return if s.songs() {
            song(state, s, title, info, index, geo)
        } else {
            poster::card(
                state,
                poster::Source::Browse(s.token(), index),
                title,
                if s.music_videos() {
                    s.still(title, info).or(art)
                } else {
                    art
                },
                &s.pictures,
                s.card_layout(state),
                None,
            )
        };
    }
    let (metadata, technical, synopsis) = details(title, info);
    let has_progress = info.is_some_and(|v| {
        v.position_ms.is_some_and(|p| p > 0) && (!v.finished || !s.music())
    });
    let controls = surface::wide_actions(
        state,
        if has_progress { "Resume" } else { "Play" },
        |action| {
            let (id, a) = match action {
                WideAction::Play if poster::playable(state, title) => (
                    "play",
                    if has_progress {
                        Action::ResumeTitle(title.target.item.clone())
                    } else {
                        Action::PlayTitle(title.target.item.clone())
                    },
                ),
                WideAction::Details => {
                    ("details", Action::Detail(title.target.item.clone()))
                }
                WideAction::Save => (
                    "save",
                    Action::Shortcut(
                        title.target.item.clone(),
                        poster::Shortcut::saving(state, title)?,
                    ),
                ),
                _ => return None,
            };
            Some((format!("catalog-{id}-{index}"), s.click(a)))
        },
    );
    let entry = LibraryCard {
        key: ItemKey(format!(
            "catalog-{}-{}-{}",
            s.id, title.target.library, title.target.item
        )),
        media: None,
        title: title.title.clone(),
        metadata,
        technical,
        synopsis,
        backdrop: None,
    };
    let square = s.music();
    let cover = s.album_view(
        title,
        Size::new(if square { 114. } else { 76. } * scale, 114. * scale),
        info.and_then(|card| card.album.as_deref()),
    );
    let scene = s.still(title, info).or(art).cloned();
    let art = surface::ScopedArt {
        cover,
        scene,
        square,
    };
    surface::wide_scoped(state, entry, geo, art, controls)
}

pub(super) fn waiting<'a>(
    state: &'a State,
    s: &Surface,
    geo: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let layout = s.card_layout(state);
    let (width, height) =
        if (s.music() || s.mode == ViewMode::Posters) && !s.songs() {
            (layout.poster_width, layout.poster_height)
        } else {
            (geo.card_width, geo.card_height)
        };
    let tile = container(Space::new())
        .width(width)
        .height(height)
        .style(crate::domains::ui::theme::cover(layout.corner_radius));
    container(tile)
        .center_x(Length::Fill)
        .padding(iced::Padding::ZERO.top(layout.v_animation_padding))
        .into()
}

fn label<'a>(
    words: impl Into<String>,
    size: f32,
    soft: bool,
) -> iced::widget::Text<'a> {
    let label = text(words.into()).size(size).wrapping(Wrapping::None);
    if soft {
        label.color(word::soft())
    } else {
        label
    }
}

fn columns(
    width: f32,
    scale: f32,
    values: [String; 4],
    header: Option<&Surface>,
) -> Element<'static, UiMessage> {
    let [name, artist, album, time] = values;
    let compact = width < 790. * scale;
    let size = 14. * scale;
    let mut row = row![].align_y(Alignment::Center).spacing(20. * scale);
    let cell = |mut words: String,
                key: &'static str,
                portion: Length|
     -> Element<'static, UiMessage> {
        let direction = header
            .filter(|s| {
                matches!(s.nav.visit().route, CatalogRoute::Titles { .. })
                    && s.sorts().iter().any(|(sort, _)| *sort == key)
            })
            .map(|s| {
                let current = s.browser.sort;
                if current.key == key {
                    words.push_str(if current.descending {
                        " ↓"
                    } else {
                        " ↑"
                    });
                }
                s.browse(Input::Sort(
                    key,
                    current.key == key && !current.descending,
                ))
            });
        let font = if key == "title" && header.is_none() {
            15. * scale
        } else {
            size
        };
        let alignment = if key == "duration" {
            Alignment::End
        } else {
            Alignment::Start
        };
        let caption = label(words, font, header.is_some() || key != "title")
            .align_x(alignment)
            .width(Length::Fill);
        match direction {
            Some(action) => keyboard_action_with_id(
                button(container(caption).center_y(42. * scale))
                    .width(portion)
                    .padding(0)
                    .style(Button::Text.style())
                    .on_press(action.clone()),
                action,
                scale,
                format!("catalog-sort-column-{key}"),
            ),
            None => caption.width(portion).into(),
        }
    };
    if compact && header.is_none() {
        let secondary = [artist, album]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        row = row.push(
            iced::widget::column![
                label(name, 15. * scale, false),
                label(secondary, size, true)
            ]
            .spacing(3. * scale)
            .width(Length::Fill),
        );
    } else {
        row = row.push(cell(name, "title", Length::FillPortion(4)));
        if !compact {
            row = row
                .push(cell(artist, "artist", Length::FillPortion(3)))
                .push(cell(album, "album", Length::FillPortion(3)));
        }
    }
    row.push(cell(time, "duration", Length::Fixed(96. * scale)))
        .width(Length::Fill)
        .into()
}

pub(super) fn headings(
    state: &State,
    s: &Surface,
    geo: SurfaceGeometry,
) -> Element<'static, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let start = if !play_order_ui::offered(state)
        && dock::destination(state, s).is_some()
    {
        156.
    } else if playback::ready(state, s) && playback::can_select(state) {
        120.
    } else {
        68.
    };
    let headings = ["Title", "Artist", "Album", "Duration"].map(str::to_string);
    container(columns(geo.card_width, scale, headings, Some(s)))
        .width(geo.card_width)
        .padding(iced::Padding::ZERO.left(start * scale).right(
            if play_order_ui::offered(state) {
                54. * scale
            } else {
                10. * scale
            },
        ))
        .center_y(42. * scale)
        .into()
}

fn song<'a>(
    state: &'a State,
    s: &'a Surface,
    title: &CatalogTitle,
    info: Option<&CatalogCard>,
    index: usize,
    geo: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let kit = &state.domains.ui.state.size_provider.kit();
    let open = s.click(Action::Detail(title.target.item.clone()));
    let mut line = row![].spacing(8. * scale).align_y(Alignment::Center);
    if let Some(add) = dock::row_actions(state, s, title, index) {
        line = line.push(container(add).center_x(
            if play_order_ui::offered(state) {
                44. * scale
            } else {
                80. * scale
            },
        ));
    } else if playback::ready(state, s) && playback::can_select(state) {
        let play = poster::playable(state, title)
            .then(|| s.click(Action::PlayTitle(title.target.item.clone())));
        let label =
            if s.browser.activity == Some("resume") || s.shelf == "resume" {
                "Resume"
            } else {
                "Play"
            };
        line = line.push(
            container(
                action(kit, label)
                    .bare()
                    .only_icon(Icon::Play)
                    .id(format!("catalog-play-{index}"))
                    .on_press_maybe(play),
            )
            .center_x(44. * scale),
        );
    }
    let fields = [
        title.title.clone(),
        info.and_then(|d| d.artist.clone())
            .or_else(|| title.byline.clone())
            .unwrap_or_default(),
        info.and_then(|d| d.album.clone()).unwrap_or_default(),
        info.and_then(|d| d.duration_ms)
            .map(duration)
            .unwrap_or_default(),
    ];
    let track = row![
        s.album_view(
            title,
            Size::new(46. * scale, 46. * scale),
            info.and_then(|card| card.album.as_deref())
        ),
        columns(geo.card_width, scale, fields, None)
    ]
    .align_y(Alignment::Center)
    .spacing(12. * scale)
    .width(Length::Fill);
    let details = keyboard_action_with_id(
        button(container(track).center_y(Length::Fill))
            .style(Button::Text.style())
            .height(geo.card_height)
            .width(Length::Fill)
            .padding([0., 10. * scale])
            .on_press(open.clone()),
        open,
        scale,
        format!("catalog-details-{index}"),
    );
    line.push(details)
        .push(
            track_menu::button(state, s, title, index)
                .map(|menu| container(menu).center_x(36. * scale)),
        )
        .width(Length::Fill)
        .into()
}
