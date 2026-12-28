//! A long table.

use super::{Gallery, Message};
use ferrex_player_kit::paint::{Paint, Side};
use ferrex_player_kit::table::{Order, column};
use ferrex_player_kit::{
    Elide, Ink, Type, label, panel, statement, surface, table, tone,
};
use iced::Element;

pub fn view(app: &Gallery) -> Element<'_, Message> {
    let kit = &app.kit;
    let titles = &app.titles;
    let (key, rising) = app.sort;
    let order = if rising {
        Order::Rising
    } else {
        Order::Falling
    };
    let columns = [
        column("title", "Title", 190.0).grows(3).sorts(),
        column("year", "Year", 52.0).right().sorts(),
        column("length", "Length", 62.0).right().sorts().leaves(2),
        column("folder", "File", 200.0).grows(4).leaves(3),
        column("size", "Size", 72.0).right().sorts().leaves(1),
        column("sure", "Match", 62.0).right().sorts(),
    ];
    let rows = table(kit, "titles", columns, titles.len(), move |at, kit| {
        let title = &titles[at];
        let small = |words: String| label(kit, words).size(Type::Small);
        let length =
            format!("{}:{:02}", title.minutes / 60, title.minutes % 60);
        let sure = title.sure;
        vec![
            label(kit, &title.name).strong().fill().into(),
            small(title.year.to_string()).ink(Ink::Soft).into(),
            small(length).ink(Ink::Soft).into(),
            small(title.folder.clone())
                .ink(Ink::Dim)
                .elide(Elide::Middle)
                .fill()
                .into(),
            small(format!("{:.1} GB", title.gigabytes))
                .ink(Ink::Soft)
                .into(),
            small(format!("{sure}%"))
                .ink(if sure < 60 { Ink::Attention } else { Ink::Soft })
                .into(),
        ]
    })
    .selected(app.row)
    .sorted(key, order)
    .on_sort(Message::Sort)
    .on_select(Message::Row);
    let head = statement(kit, "4,000 titles")
        .note("Only the rows in view exist", Ink::Dim);
    let page = iced::widget::column![
        head,
        surface(
            Paint::fill(tone::panel()).edge(Side::Top, tone::seam_strong()),
            panel(rows)
        )
        .fill()
    ];
    app.bench(page).into()
}
