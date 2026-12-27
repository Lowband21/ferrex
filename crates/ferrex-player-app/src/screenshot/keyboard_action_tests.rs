//! Real native UserInterface cache continuity over the reproduced responsive
//! sibling transitions. No controller state or focus flag is fabricated.
use super::*;
use ferrex_player_ui::domains::ui::widgets::keyboard_action::{
    keyboard_action_with_id, keyed_action_row,
};
use iced::{
    Element,
    widget::{button, row, text_input},
};
use iced_test::{
    core::{
        clipboard, mouse,
        renderer::Headless,
        widget::{Id, operation::focusable},
    },
    runtime::{UserInterface, user_interface},
};
use serde_json::json;

fn view(ids: &[&'static str], keyed: bool) -> Element<'static, &'static str> {
    let children = ids.iter().map(|id| {
        (
            *id,
            keyboard_action_with_id(button(*id).on_press(*id), *id, 1.0, *id),
        )
    });
    if keyed {
        keyed_action_row(children).spacing(12).into()
    } else {
        row(children.map(|(_, element)| element)).spacing(12).into()
    }
}
fn focus(
    ui: &mut UserInterface<'_, &'static str, Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    id: &'static str,
) {
    ui.operate(renderer, &mut focusable::focus::<()>(Id::from(id)));
}
fn press(
    ui: &mut UserInterface<'_, &'static str, Theme, iced::Renderer>,
    renderer: &mut iced::Renderer,
) -> Vec<&'static str> {
    use iced::keyboard::{
        Key, Location, Modifiers,
        key::{Named, NativeCode, Physical},
    };
    let event = iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
        key: Key::Named(Named::Enter),
        modified_key: Key::Named(Named::Enter),
        physical_key: Physical::Unidentified(NativeCode::Unidentified),
        location: Location::Standard,
        modifiers: Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut messages = vec![];
    ui.update(
        &[event],
        mouse::Cursor::Unavailable,
        renderer,
        &mut clipboard::Null,
        &mut messages,
    );
    messages
}
fn capture(
    ui: &mut UserInterface<'_, &'static str, Theme, iced::Renderer>,
    renderer: &mut iced::Renderer,
    path: &Path,
    size: Size,
) {
    ui.draw(
        renderer,
        &Theme::Dark,
        &iced::advanced::renderer::Style {
            text_color: iced::Color::WHITE,
        },
        mouse::Cursor::Unavailable,
    );
    let physical =
        iced_test::core::Size::new(size.width as u32, size.height as u32);
    let rgba = <iced::Renderer as Headless>::screenshot(
        renderer,
        physical,
        1.0,
        iced::Color::BLACK,
    );
    write_png(
        path,
        &window::Screenshot {
            rgba: rgba.into(),
            size: physical,
            scale_factor: 1.0,
        },
    )
    .unwrap();
}

fn query_view(mode: u8) -> Element<'static, &'static str> {
    let input = || {
        text_input("Filter titles", "Arrival")
            .id("inline-query")
            .on_input(|_| "query-input")
            .on_submit("query-submit")
            .width(180)
            .into()
    };
    let action =
        |id| keyboard_action_with_id(button(id).on_press(id), id, 1.0, id);
    let children = match mode {
        0 => vec![
            ("query", input()),
            ("filters", action("Filters")),
            ("edit", action("Edit")),
        ],
        1 => vec![
            ("filters", action("Filters")),
            ("query", input()),
            ("edit", action("Edit")),
        ],
        _ => vec![
            ("query-trigger", action("Query trigger")),
            ("more", action("More")),
            ("edit", action("Edit")),
        ],
    };
    keyed_action_row(children)
        .spacing(12)
        .focus_fallback(|old| {
            if *old == Id::from("inline-query") {
                Some(Id::from("Query trigger"))
            } else {
                None
            }
        })
        .into()
}

#[test]
#[ignore = "explicit native renderer and isolated XDG required"]
fn native_action_focus_follows_identity_across_responsive_reconciliation() {
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("evidence directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let wide = &["Filters", "Sort", "Edit"][..];
    let narrow = &["More", "Edit"][..];
    let middle = &["Filters", "Edit"][..];
    let cases = [
        ("sort-1280-to400", wide, narrow, "Sort", None, 1280.0, 400.0),
        (
            "edit-400-to1280",
            narrow,
            wide,
            "Edit",
            Some("Edit"),
            400.0,
            1280.0,
        ),
        ("more-400-to800", narrow, middle, "More", None, 400.0, 800.0),
        (
            "edit-1280-to400",
            wide,
            narrow,
            "Edit",
            Some("Edit"),
            1280.0,
            400.0,
        ),
    ];
    let mut trace = vec![];
    for (name, before, after, target, expected, before_width, after_width) in
        cases
    {
        let mut ui = UserInterface::build(
            view(before, true),
            Size::new(before_width, 90.0),
            user_interface::Cache::default(),
            &mut renderer,
        );
        focus(&mut ui, &renderer, target);
        assert_eq!(press(&mut ui, &mut renderer), vec![target]);
        let cache = ui.into_cache();
        let size = Size::new(after_width, 90.0);
        let mut ui =
            UserInterface::build(view(after, true), size, cache, &mut renderer);
        let actual = press(&mut ui, &mut renderer);
        assert_eq!(
            actual,
            expected.into_iter().collect::<Vec<_>>(),
            "{name}: sibling positions must not choose the activated action"
        );
        capture(
            &mut ui,
            &mut renderer,
            &output.join(format!("{name}.png")),
            size,
        );
        if expected.is_none() {
            // Explicit safe fallback is the owner's decision.
            let fallback = after[0];
            focus(&mut ui, &renderer, fallback);
            assert_eq!(press(&mut ui, &mut renderer), vec![fallback]);
        }
        trace.push(json!({"case":name,"focused_before":target,"activated_after":actual,"surviving_identity_retained":expected.is_some(),"removed_action_requires_owner_fallback":expected.is_none()}));
    }
    // Standalone optional-ID actions also must not inherit a different identity
    // when an ordinary positional Row reuses their cache slot.
    let mut ui = UserInterface::build(
        view(&["Sort"], false),
        Size::new(400.0, 90.0),
        user_interface::Cache::default(),
        &mut renderer,
    );
    focus(&mut ui, &renderer, "Sort");
    assert_eq!(press(&mut ui, &mut renderer), vec!["Sort"]);
    let cache = ui.into_cache();
    let mut ui = UserInterface::build(
        view(&["Edit"], false),
        Size::new(400.0, 90.0),
        cache,
        &mut renderer,
    );
    assert!(press(&mut ui, &mut renderer).is_empty());
    focus(&mut ui, &renderer, "Edit");
    assert_eq!(press(&mut ui, &mut renderer), vec!["Edit"]);
    // Native text input keeps focus on reorder and uses an owner-selected
    // visible target when its inline representation collapses.
    let mut ui = UserInterface::build(
        query_view(0),
        Size::new(1280.0, 90.0),
        user_interface::Cache::default(),
        &mut renderer,
    );
    focus(&mut ui, &renderer, "inline-query");
    assert_eq!(press(&mut ui, &mut renderer), vec!["query-submit"]);
    let cache = ui.into_cache();
    let mut ui = UserInterface::build(
        query_view(1),
        Size::new(800.0, 90.0),
        cache,
        &mut renderer,
    );
    assert_eq!(press(&mut ui, &mut renderer), vec!["query-submit"]);
    let cache = ui.into_cache();
    let size = Size::new(400.0, 90.0);
    let mut ui =
        UserInterface::build(query_view(2), size, cache, &mut renderer);
    assert_eq!(press(&mut ui, &mut renderer), vec!["Query trigger"]);
    capture(
        &mut ui,
        &mut renderer,
        &output.join("native-query-collapse-owner-fallback.png"),
        size,
    );
    fs::write(output.join("journey.json"),serde_json::to_vec_pretty(&json!({"passed":true,"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").ok(),"cache":"same real native UserInterface cache retained at each resize; native focus operation and Enter events","cases":trace,"standalone_changed_id_clears_inherited_focus":true,"native_query_focus_retained_and_owner_fallback_checked":true,"limits":["Isolated shared primitive and representative responsive action rows; curation owns actual toolbar integration/fallback","No physical display/input acceptance"]})).unwrap()).unwrap();
}
