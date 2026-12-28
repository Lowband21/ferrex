//! A file that could be one of two films, and both compared with it.

use super::{Gallery, Message, note};
use ferrex_player_kit::color::mix;
use ferrex_player_kit::field;
use ferrex_player_kit::paint::{Edges, Mark, Paint, Side};
use ferrex_player_kit::seam::Seam;
use ferrex_player_kit::workbench::{inspector_seam, list_seam};
use ferrex_player_kit::{
    Elide, Icon, Ink, Kit, Type, above, action, artwork, backdrop, bar,
    decision, entry, footer, icon, label, picture, press, prose, ruled, scroll,
    space, split, statement, surface, tone,
};
use iced::widget::{Column, Row, column, row};
use iced::{Alignment, Element, Length, Size};

const LIST: Seam = list_seam("review.list");
const INSPECTOR: Seam = inspector_seam("review.inspector");
const KINDS: Seam = Seam::units("review.kinds", 190.0).min(80.0).rest(120.0);

pub fn view(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let year = if app.candidate == 0 { 2006 } else { 2019 };
    let choose = decision(
        kit,
        "Scans keep your choice.",
        [
            action(kit, "Keep as it is named").on_press(Message::Nothing),
            action(kit, "Ignore file").on_press(Message::Nothing),
            action(kit, format!("Use The Fall ({year})"))
                .lead()
                .id("use")
                .on_press(Message::Nothing),
        ],
    );
    let head = statement(kit, "Two films have this title")
        .note("The length points to 2006", Ink::Soft);
    let search = row![
        label(kit, "Another title")
            .size(Type::Small)
            .ink(Ink::Dim)
            .width(kit.px(94.0)),
        field::text(kit, &app.find)
            .placeholder("Title, year or a TMDB link")
            .on_input(Message::Find),
        action(kit, "Search").on_press(Message::Nothing),
    ]
    .spacing(kit.px(10.0))
    .align_y(Alignment::Center);
    let search = surface(Paint::none(), search)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE))
        .edge(Side::Top, tone::seam());
    let body = scroll(kit, column![compared(app), search]);
    let body = surface(Paint::fill(tone::panel()), body)
        .fill()
        .edge(Side::Top, tone::seam_strong());
    let page = surface(Paint::fill(tone::canvas()), column![head, body]).fill();
    app.bench(above(page, Some(choose.into())))
        .list(LIST, doubts(app))
        .inspector(INSPECTOR, chosen(app), Message::Nothing)
        .into()
}

fn doubts(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let kinds = [
        ("Not matched", 6, true),
        ("Could be wrong", 8, false),
        ("Cannot be read", 2, false),
        ("Details missing", 3, false),
    ];
    let kinds = kinds.into_iter().enumerate().map(|(index, kind)| {
        let (name, count, on) = kind;
        let name = label(kit, name)
            .ink(if on { Ink::Text } else { Ink::Soft })
            .fill();
        let name = if on { name.strong() } else { name };
        let count = label(kit, count).size(Type::Small).ink(if on {
            Ink::Attention
        } else {
            Ink::Dim
        });
        let row = ruled(kit, row![name, count].align_y(Alignment::Center))
            .height(36.0)
            .selected(on)
            .id(format!("kind:{index}"))
            .on_press(Message::Nothing);
        if index == 0 { row.first() } else { row }.into()
    });
    let files = [
        ("The Fall", "Two films have this title"),
        ("S02E14E15 part 2", "Episode number is unclear"),
        ("holiday_export_final", "Nothing found"),
        ("Der Himmel ueber", "Name was cut short"),
        ("Extras disc 3", "Not a film or episode"),
        ("The Office 1x04", "Two series have this title"),
    ];
    let files = files.into_iter().enumerate().map(|(index, file)| {
        let (name, why) = file;
        let on = app.doubt == index;
        let poster = (index == 0).then(|| app.art.fall[0].clone());
        let size = Size::new(kit.px(32.0), kit.px(48.0));
        let row = entry(kit, name)
            .lead(artwork(kit, poster, "", size))
            .detail(why, if on { Ink::Attention } else { Ink::Dim })
            .selected(on)
            .id(format!("doubt:{index}"))
            .on_press(Message::Doubt(index));
        if index == 0 { row.first() } else { row }.into()
    });
    let head = bar(kit, "Review").note("19 files in 4 libraries");
    let kinds = surface(
        Paint::fill(tone::panel()),
        column![head, scroll(kit, Column::with_children(kinds))],
    )
    .fill();
    let files = surface(
        Paint::fill(tone::panel()),
        scroll(kit, Column::with_children(files)),
    )
    .fill();
    split(kit, KINDS, &app.panes, kinds, files)
        .down()
        .on_change(Message::Pane)
        .into()
}

/// How a property of a candidate compares with the file.
enum Fit {
    Same(&'static str),
    Other(&'static str),
    Unknown(&'static str),
    Plain(&'static str),
}

/// The file and its candidates, one column each.
fn compared(app: &Gallery) -> Element<'_, Message> {
    use Fit::{Other, Plain, Same, Unknown};
    let kit = &app.kit;
    let names = ["Title", "Year", "Length", "Spoken", "Folder hint"];
    let height = kit.px(42.0);
    let head = kit.px(280.0);
    let names = names.into_iter().map(|name| {
        surface(
            Paint::none(),
            label(kit, name).size(Type::Small).ink(Ink::Dim).fill(),
        )
        .width(Length::Fill)
        .height(height)
        .padding(kit.pad(0.0, space::EDGE))
        .align_y(Alignment::Center)
        .edge(Side::Top, tone::seam())
        .into()
    });
    let names = Column::new()
        .push(iced::widget::Space::new().height(head))
        .extend(names)
        .width(kit.px(122.0));
    let fall = Some(app.art.fall[0].clone());
    let columns = [
        (
            None,
            "",
            ["Your file", "The.Fall.1080p.BluRay.mkv", "Films / The Fall"],
            [
                Plain("The Fall"),
                Plain("Not in the name"),
                Plain("1:57"),
                Plain("English"),
                Plain("None found"),
            ],
        ),
        (
            fall,
            "",
            ["The Fall", "2006", "Tarsem Singh"],
            [
                Same("Same"),
                Unknown("Cannot compare"),
                Same("1:57"),
                Same("English"),
                Unknown("Would settle it"),
            ],
        ),
        (
            None,
            "No artwork",
            ["The Fall", "2019, short film", "Jonathan Glazer"],
            [
                Same("Same"),
                Unknown("Cannot compare"),
                Other("0:07"),
                Unknown("None listed"),
                Unknown("Would settle it"),
            ],
        ),
    ];
    let columns = columns.into_iter().enumerate().map(|(index, column)| {
        let (poster, words, [name, first, second], fits) = column;
        let chosen = index == app.candidate + 1;
        let tint = mix(tone::panel(), kit.mark(), 0.09);
        let kit = &kit.lit(chosen);
        let paint = |edges: Edges| Paint {
            fill: chosen.then_some(tint),
            edges: edges.with(Side::Left, tone::seam()),
            ..Paint::default()
        };
        let size = Size::new(kit.px(118.0), kit.px(176.0));
        let poster: Element<'_, Message> = if index == 0 {
            let sign = icon(kit, Icon::SquarePlay).ink(Ink::Dim);
            surface(Paint::well().round(picture::corner(size)), sign)
                .width(size.width)
                .height(size.height)
                .center()
                .into()
        } else {
            artwork(kit, poster, words, size)
        };
        let about = column![
            label(kit, name)
                .size(Type::Heading)
                .strong()
                .ink(Ink::Text)
                .fill(),
            label(kit, first)
                .size(Type::Small)
                .ink(Ink::Soft)
                .elide(Elide::Middle)
                .fill(),
            label(kit, second).size(Type::Small).ink(Ink::Dim).fill(),
        ];
        let top = Mark::new(Side::Top, kit.px(3.0), kit.mark());
        let top = surface(
            paint(Edges::NONE).mark(chosen.then_some(top)),
            column![poster, about].spacing(kit.px(12.0)),
        )
        .width(Length::Fill)
        .height(head)
        .padding(kit.px(16.0));
        let fits = fits.into_iter().map(|fit| {
            let (sign, words, ink) = match fit {
                Same(words) => (Some(Icon::Check), words, Ink::Text),
                Other(words) => (Some(Icon::X), words, Ink::Attention),
                Unknown(words) => (None, words, Ink::Dim),
                Plain(words) => (None, words, Ink::Text),
            };
            let sign = sign.map(|sign| {
                let same = matches!(sign, Icon::Check);
                icon(kit, sign).ink(if same {
                    Ink::Live
                } else {
                    Ink::Attention
                })
            });
            let words = label(kit, words).size(Type::Small).ink(ink).fill();
            let cell = Row::new()
                .push(sign)
                .push(words)
                .spacing(kit.px(8.0))
                .align_y(Alignment::Center);
            surface(paint(Edges::on(Side::Top, tone::seam())), cell)
                .width(Length::Fill)
                .height(height)
                .padding(kit.pad(0.0, 16.0))
                .align_y(Alignment::Center)
                .into()
        });
        let column = Column::new().push(top).extend(fits).width(Length::Fill);
        // The first column is the file itself.
        let Some(candidate) = index.checked_sub(1) else {
            return column.into();
        };
        press(kit, column, |status| Paint {
            fill: status.hovered.then_some(tone::hover()),
            ..Paint::default()
        })
        .width(Length::Fill)
        .id(format!("candidate:{candidate}"))
        .on_press(Message::Candidate(candidate))
        .into()
    });
    row![names].extend(columns).into()
}

fn chosen(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let title = column![
        label(kit, "The Fall")
            .size(Type::Title)
            .strong()
            .ink(Ink::Text)
            .fill(),
        label(kit, "2006 · 1:57 · TMDB 14784")
            .size(Type::Small)
            .ink(Ink::Soft)
            .fill(),
    ];
    let title = surface(Paint::none(), title)
        .width(Length::Fill)
        .padding(kit.pad(14.0, space::EDGE));
    let head = backdrop(kit, Some(app.art.fall[1].clone()), title)
        .onto(tone::raised())
        .height(kit.px(150.0));
    let part = |kit: &Kit, name, words| {
        surface(Paint::none(), note(kit, name, words))
            .width(Length::Fill)
            .padding(kit.pad(12.0, space::EDGE))
            .edge(Side::Top, tone::seam())
    };
    let folder = surface(
        Paint::well().edges(Edges::all(tone::seam())),
        prose(kit, "The Fall (2006)", Type::Fine, Ink::Soft)
            .font(iced::Font::MONOSPACE),
    )
    .width(Length::Fill)
    .padding(kit.pad(10.0, 12.0));
    let folder = surface(
        Paint::none(),
        column![
            note(
                kit,
                "So it matches by itself next time",
                "Name the folder like this in Film finder:",
            ),
            folder
        ]
        .spacing(kit.px(8.0)),
    )
    .width(Length::Fill)
    .padding(kit.pad(12.0, space::EDGE))
    .edge(Side::Top, tone::seam());
    let body = scroll(
        kit,
        column![
            head,
            part(
                kit,
                "Why Ferrex stopped",
                "Both films fit the name equally well, so it asked instead \
                 of guessing.",
            ),
            part(
                kit,
                "What this choice changes",
                "1 file gets its title, artwork and details. Nobody has \
                 watched it yet, so no history moves.",
            ),
            folder,
        ],
    );
    let actions = footer(
        kit,
        [
            action(kit, "Look again").on_press(Message::Nothing),
            action(kit, "Open folder").on_press(Message::Nothing),
        ],
    );
    column![body, actions].into()
}
