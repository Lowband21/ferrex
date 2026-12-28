//! A sheet above the same film choices. Its own scroll range never moves
//! the film list or its current keyboard and remote selection.
use super::*;
use crate::domains::ui::widgets::image_for;
use ferrex_core::player_prelude::{ImageSize, Priority};
use iced::widget::{column, mouse_area, opaque, stack};

pub(super) fn portrait<'a>(
    p: &Panel,
    person: &ConnectionProfile,
    s: f32,
) -> Element<'a, UiMessage> {
    let side = 60. * s;
    if let Some(iid) = p.inline.as_ref().and_then(|c| c.image) {
        return image_for(iid)
            .iid(Some(iid))
            .request_size(ImageSize::profile())
            .display_size(side, side * 1.5)
            .priority(Priority::Visible)
            .placeholder(Icon::User)
            .context_menu(false)
            .hover_scale_enabled(false)
            .tight_bounds()
            .no_animation()
            .item_identity(format!("profile-{}-{}", p.nonce, person.id))
            .into();
    }
    container(
        text(image_for::initials(&p.page.title))
            .font(bold())
            .size(20. * s)
            .color(live()),
    )
    .center(side)
    .style(move |_| container::Style {
        background: Some(live().scale_alpha(0.13).into()),
        border: Border {
            radius: (side / 2.).into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

fn fact<'a>(
    key: &'static str,
    value: &str,
    age: Option<u32>,
    s: f32,
) -> Element<'a, UiMessage> {
    let content = if let Some(years) = age {
        format!("{value} (age {years})")
    } else {
        value.to_owned()
    };
    row![
        body(key, 15. * s).width(88. * s).color(word::soft()),
        text(content)
            .size(15. * s)
            .color(word::text())
            .width(Length::Fill)
    ]
    .spacing(10. * s)
    .into()
}

pub(super) fn sheet<'a>(
    state: &State,
    p: &'a Panel,
    person: &'a ConnectionProfile,
    about: &'a profile::About,
    s: f32,
) -> Element<'a, UiMessage> {
    let mut identity = column![].width(Length::Fill).spacing(4. * s);
    if let Some(department) = &person.department {
        identity = identity.push(label_text(department, 15. * s).color(live()));
    }
    let header = row![
        portrait(p, person, s),
        identity.push(label_text(&p.page.title, 25. * s).color(word::text()))
    ]
    .align_y(Alignment::Center)
    .spacing(16. * s);
    let mut info = column![header].width(Length::Fill).spacing(14. * s);
    if let Some(credit) = p.inline.as_ref().filter(|c| !c.role.is_empty()) {
        info = info.push(body(&credit.role, 17. * s).color(word::text()));
    }
    if let Some(born) = &person.born {
        info = info.push(fact(
            "Born",
            born,
            person.age.filter(|_| person.died.is_none()),
            s,
        ));
    }
    if let Some(died) = &person.died {
        info = info.push(fact("Died", died, person.age, s));
    }
    if let Some(place) = &person.birthplace {
        info = info.push(fact("Birthplace", place, None, s));
    }
    let seam = || rule(Length::Fill, 1., tone::seam_strong());
    info = info.push(seam());
    info = match &about.status {
        profile::Status::Reading => {
            info.push(body("Loading profile…", 16. * s).color(word::soft()))
        }
        profile::Status::Failed => info.push(
            body(
                "Couldn’t load the profile. Open About again to retry.",
                16. * s,
            )
            .color(word::soft()),
        ),
        profile::Status::Ready(None) => info
            .push(body("No biography available.", 16. * s).color(word::soft())),
        profile::Status::Ready(Some(bio)) => info
            .push(label_text("Biography", 17. * s).color(word::text()))
            .push(body(bio, 16. * s).color(word::text())),
    };
    info = info.push(seam()).push(
        text(profile::count(person.title_count))
            .font(bold())
            .size(17. * s)
            .color(word::text()),
    );
    let titles = &about.titles;
    if !titles.is_empty() {
        let mut list = titles.join(" · ");
        if titles.len() < person.title_count {
            list.push_str(" …")
        }
        info = info.push(
            text(list)
                .shaping(text::Shaping::Advanced)
                .size(16. * s)
                .color(word::soft()),
        );
    }
    let dismiss = Message::DismissProfile(about.id);
    let done =
        controls::key(state, "Done", true, dismiss.clone(), s).width(98. * s);
    let content = column![
        scrollable(info.padding(22. * s))
            .height(Length::Fill)
            .width(Length::Fill)
            .id(profile::scroll_id(about.id))
            .style(Scrollable::style()),
        seam(),
        container(done).padding(14. * s).align_right(Length::Fill),
    ];
    let narrow = state.window_size.width < 700. * s;
    let width = if narrow {
        Length::Fill
    } else {
        Length::Fixed((478. * s).min(state.window_size.width * 0.58))
    };
    let height = if narrow {
        Length::Fixed(
            (state.window_size.height * 0.8)
                .max(388. * s)
                .min(state.window_size.height),
        )
    } else {
        Length::Fill
    };
    let cover = mouse_area(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Color::BLACK.scale_alpha(0.56).into()),
                ..Default::default()
            }),
    )
    .on_press(UiMessage::from(dismiss));
    let sheet = container(content).width(width).height(height).style(|_| {
        container::Style {
            background: Some(tone::raised().into()),
            ..Default::default()
        }
    });
    stack![
        cover,
        container(opaque(sheet))
            .align_right(Length::Fill)
            .align_bottom(Length::Fill)
    ]
    .into()
}
