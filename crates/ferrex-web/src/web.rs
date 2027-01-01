//! What only a browser can do: ask the server, know the time and remember
//! something on this device.

use ferrex_console::{
    ask::{Answer, Request, Trouble},
    browser::{GO_ON, OURS},
    clock::Clock,
};
use js_sys::{Date, Promise};
use std::{
    cell::{Cell, RefCell},
    iter::successors,
};
use wasm_bindgen::{JsCast, JsValue, prelude::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AddEventListenerOptions, Element, Event, File, HtmlAnchorElement,
    HtmlElement, HtmlInputElement, HtmlTextAreaElement, KeyboardEvent,
    RequestCredentials, RequestInit, Response, ScrollIntoViewOptions,
    ScrollLogicalPosition, Storage, VisibilityState,
};

/// The time, and how far this place is ahead of UTC.
pub fn now() -> Clock {
    let date = Date::new_0();
    Clock::new(date.get_time() as i64, -(date.get_timezone_offset() as i32))
}

/// Waits for some milliseconds.
pub async fn sleep(milliseconds: i32) {
    let later = Promise::new(&mut |done, _| {
        if let Some(window) = web_sys::window() {
            let _ = window
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    &done,
                    milliseconds,
                );
        }
    });
    let _ = JsFuture::from(later).await;
}

/// Waits until the address changes, as when somebody goes back.
pub async fn moved() {
    let next = Promise::new(&mut |done, _| {
        let once = AddEventListenerOptions::new();
        once.set_once(true);
        if let Some(window) = web_sys::window() {
            let _ = window
                .add_event_listener_with_callback_and_add_event_listener_options(
                    "hashchange",
                    &done,
                    &once,
                );
        }
    });
    let _ = JsFuture::from(next).await;
}

/// Whether somebody can see the page. If not, nothing has to be asked.
pub fn is_visible() -> bool {
    let document = web_sys::window().and_then(|window| window.document());
    document.is_none_or(|document| {
        document.visibility_state() == VisibilityState::Visible
    })
}

/// The address of the server, as people know it.
pub fn host() -> String {
    let host = web_sys::window().map(|window| window.location().hostname());
    host.and_then(Result::ok).unwrap_or_default()
}

/// Whether this page came over HTTPS.
pub fn is_https() -> bool {
    let protocol = web_sys::window().map(|window| window.location().protocol());
    protocol.and_then(Result::ok).as_deref() == Some("https:")
}

/// Whether this browser keeps cookies of this address at all.
pub fn allows_cookies() -> bool {
    let allows = || -> Option<bool> {
        let navigator = web_sys::window()?.navigator();
        let allows = js_sys::Reflect::get(&navigator, &"cookieEnabled".into());
        allows.ok()?.as_bool()
    };
    allows().unwrap_or(false)
}

/// The canonical browser origin includes the port when one is needed.
pub fn origin() -> String {
    web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_default()
}

/// Leave this console for the configured identity provider.
pub fn visit(url: &str) -> bool {
    web_sys::window().is_some_and(|w| w.location().assign(url).is_ok())
}

/// The part of the address after `#`, which names a page.
pub fn place() -> String {
    let hash = web_sys::window().map(|window| window.location().hash());
    let hash = hash.and_then(Result::ok).unwrap_or_default();
    hash.trim_start_matches('#').to_owned()
}

/// Writes the name of a page into the address.
pub fn go(place: &str) {
    if let Some(window) = web_sys::window() {
        let _ = window.location().set_hash(place);
    }
}

/// The same, without another step on the way back.
pub fn rename(place: &str) {
    if let Some(window) = web_sys::window() {
        let _ = window.location().replace(&format!("#{place}"));
    }
}

fn storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// Something that this browser remembers.
pub fn recall(name: &str) -> Option<String> {
    storage()?.get_item(&format!("ferrex.{name}")).ok()?
}

/// Remembers something in this browser.
pub fn remember(name: &str, value: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(&format!("ferrex.{name}"), value);
    }
}

/// Gives a color of the style sheet another value.
pub fn color(name: &str, value: &str) {
    let set = || -> Option<()> {
        let page = web_sys::window()?.document()?.document_element()?;
        let page: HtmlElement = page.dyn_into().ok()?;
        let name = format!("--{name}");
        page.style().set_property(&name, value).ok()
    };
    set();
}

/// Colors what a browser draws around the page, as those on phones do.
pub fn color_around(value: &str) {
    let set = || -> Option<()> {
        let document = web_sys::window()?.document()?;
        let around = document.query_selector("meta[name=theme-color]");
        around.ok()??.set_attribute("content", value).ok()
    };
    set();
}

/// Sends a request and waits for the answer. If the sign-in has run out, it
/// goes on with it first.
pub async fn ask(request: &Request) -> Answer {
    let once = async || {
        let body = request.body.as_deref();
        fetch(request.method.name(), &request.path, body).await
    };
    with_sign_in(once).await
}

async fn with_sign_in(once: impl AsyncFn() -> Option<(u16, String)>) -> Answer {
    let (status, body) = once().await.ok_or_else(Trouble::unreachable)?;
    if status != 401 {
        return Ok((status, body));
    }
    // Several requests may do so at the same moment, and the server gives all
    // of them the same.
    match fetch("POST", GO_ON, None).await {
        Some((200, _)) => once().await.ok_or_else(Trouble::unreachable),
        Some((401, _)) => Ok((status, body)),
        // The server may only just start, which is no reason to sign out.
        _ => Err(Trouble::unreachable()),
    }
}

/// Sends one request with the cookies of this server.
pub async fn fetch(
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Option<(u16, String)> {
    let body = body.map(JsValue::from_str);
    let json = "application/json";
    send(method, path, body.as_ref().map(|body| (body, json))).await
}

async fn send(
    method: &str,
    path: &str,
    body: Option<(&JsValue, &str)>,
) -> Option<(u16, String)> {
    let init = RequestInit::new();
    init.set_method(method);
    init.set_credentials(RequestCredentials::SameOrigin);
    // A browser that could keep an answer lets everybody else who asks the
    // same wait for it, and one can hang.
    let _ = js_sys::Reflect::set(&init, &"cache".into(), &"no-store".into());
    let headers = web_sys::Headers::new().ok()?;
    headers.set(OURS, "1").ok()?;
    headers.set("accept", "application/json").ok()?;
    if let Some((body, kind)) = body {
        headers.set("content-type", kind).ok()?;
        init.set_body(body);
    }
    init.set_headers(&headers);
    let window = web_sys::window()?;
    let answer = window.fetch_with_str_and_init(path, &init);
    let answer: Response =
        JsFuture::from(answer).await.ok()?.dyn_into().ok()?;
    let status = answer.status();
    let text = JsFuture::from(answer.text().ok()?).await.ok()?;
    Some((status, text.as_string()?))
}

/// Saves a file that the server makes. The browser asks for it itself, so it
/// may be larger than the memory.
pub fn download(path: &str, name: &str) {
    let click = || -> Option<()> {
        let document = web_sys::window()?.document()?;
        let link = document.create_element("a").ok()?;
        let link: HtmlAnchorElement = link.dyn_into().ok()?;
        link.set_href(path);
        link.set_download(name);
        document.body()?.append_child(&link).ok()?;
        link.click();
        link.remove();
        Some(())
    };
    click();
}

/// Lets somebody choose a file of this kind. A browser only asks right after
/// a press, so this has to be called at once.
pub fn choose(kind: &str) -> impl Future<Output = Option<File>> + use<> {
    let field = || -> Option<HtmlInputElement> {
        let document = web_sys::window()?.document()?;
        let field = document.create_element("input").ok()?;
        let field: HtmlInputElement = field.dyn_into().ok()?;
        field.set_type("file");
        field.set_accept(kind);
        field.set_class_name("unseen");
        document.body()?.append_child(&field).ok()?;
        Some(field)
    };
    let field = field();
    let chosen = field.clone().map(|field| {
        Promise::new(&mut |done, _| {
            let once = AddEventListenerOptions::new();
            once.set_once(true);
            for how in ["change", "cancel"] {
                let _ = field
                    .add_event_listener_with_callback_and_add_event_listener_options(
                        how, &done, &once,
                    );
            }
            field.click();
        })
    });
    async move {
        let (field, chosen) = (field?, chosen?);
        let how = JsFuture::from(chosen).await.ok()?;
        let how = how.dyn_into::<Event>().ok()?.type_();
        let file = field.files().and_then(|files| files.get(0));
        field.remove();
        file.filter(|_| how == "change")
    }
}

/// Sends a file as it is.
pub async fn bring(path: &str, file: &File) -> Answer {
    let once = async || {
        let body = (file.as_ref(), "application/x-tar");
        send("POST", path, Some(body)).await
    };
    with_sign_in(once).await
}

/// Puts text on the clipboard. Returns whether the browser did it.
pub async fn copy(text: &str) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    // Over plain HTTP a browser has no clipboard for pages, but still knows
    // the older way.
    if window.is_secure_context() {
        let written = window.navigator().clipboard().write_text(text);
        if JsFuture::from(written).await.is_ok() {
            return true;
        }
    }
    let older = || -> Option<bool> {
        let document = window.document()?;
        let holder = document.active_element();
        let field = document.create_element("textarea").ok()?;
        let field: HtmlTextAreaElement = field.dyn_into().ok()?;
        field.set_value(text);
        field.set_class_name("unseen");
        document.body()?.append_child(&field).ok()?;
        field.select();
        let command = js_sys::Reflect::get(&document, &"execCommand".into());
        let command: js_sys::Function = command.ok()?.dyn_into().ok()?;
        let copied = command.call1(&document, &"copy".into());
        field.remove();
        // The field took the keyboard from whoever pressed the button.
        let holder = holder.and_then(|one| one.dyn_into::<HtmlElement>().ok());
        if let Some(holder) = holder {
            let _ = holder.focus();
        }
        copied.ok()?.as_bool()
    };
    older().unwrap_or(false)
}

/// Brings the open page into view in the menu, and the pages beside it. On a
/// phone the menu is a row, and longer than the screen.
pub fn show_open_page() {
    let show = || -> Option<()> {
        let document = web_sys::window()?.document()?;
        let open = document.query_selector(".rail [aria-current]").ok()??;
        let menu = open.closest(".rail").ok()??;
        let one = open.get_bounding_client_rect();
        let all = menu.get_bounding_client_rect();
        // How far to scroll, which is less than 0 for what lies before.
        let by = |start: f64, size: f64, first: f64, room: f64| {
            let before = (start - size - first).min(0.0);
            let after = (start + 2.0 * size - first - room).max(0.0);
            before + after
        };
        menu.scroll_by_with_x_and_y(
            by(one.left(), one.width(), all.left(), all.width()),
            by(one.top(), one.height(), all.top(), all.height()),
        );
        Some(())
    };
    show();
}

/// Hears of something before anything on the page does, for as long as the
/// page is there.
fn listen(what: &str, heard: impl Fn(Event) + 'static) {
    let listener = Closure::<dyn Fn(Event)>::new(heard);
    if let Some(window) = web_sys::window() {
        let _ = window.add_event_listener_with_callback_and_bool(
            what,
            listener.as_ref().unchecked_ref(),
            true,
        );
    }
    listener.forget();
}

/// Has the browser ask before the page goes away with something that nobody
/// has saved.
pub fn ask_before_closing(would_lose: impl Fn() -> bool + 'static) {
    listen("beforeunload", move |event| {
        if would_lose() {
            event.prevent_default();
            // Older browsers ask only because of this.
            let name = "returnValue".into();
            let _ = js_sys::Reflect::set(&event, &name, &true.into());
        }
    });
}

/// What somebody used last. Tab leads from one control to the next one, or
/// back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Used {
    Pointer,
    Key,
    Tab { back: bool },
}

thread_local! {
    static USED: Cell<Used> = const { Cell::new(Used::Key) };
    /// What had the keyboard, one after the other.
    static HOLDERS: RefCell<Vec<HtmlElement>> =
        const { RefCell::new(Vec::new()) };
}

/// Follows the keyboard, so that whoever uses it always sees where they are.
pub fn follow_the_keyboard() {
    listen("pointerdown", |_| USED.set(Used::Pointer));
    listen("keydown", |event| {
        let Some(event) = event.dyn_ref::<KeyboardEvent>() else {
            return;
        };
        let (key, back) = (event.key(), event.shift_key());
        USED.set(match key.as_str() {
            "Tab" => Used::Tab { back },
            _ => Used::Key,
        });
        // Ctrl K leads to the search from everywhere on the page. A browser
        // would open its own otherwise.
        let held = event.ctrl_key() || event.meta_key();
        if let Some(dialog) = find("cancel")
            .and_then(|cancel| cancel.closest(".over").ok().flatten())
        {
            if held && key.eq_ignore_ascii_case("k") {
                event.prevent_default();
            }
            if key == "Tab" {
                let mut available =
                    successors(dialog.first_element_child(), after)
                        .take_while(|one| lies_in(one, ".over"))
                        .filter(|one| {
                            one.tag_name() == "BUTTON"
                                && one.get_attribute("tabindex").as_deref()
                                    != Some("-1")
                        });
                let first = available.next();
                let last = available.last().or_else(|| first.clone());
                let (from, to) =
                    if back { (first, last) } else { (last, first) };
                // Clicking a heading or the body of the dialog can focus
                // the panel itself. Start from the appropriate end then.
                let inside = holder().filter(|one| {
                    one.tag_name() == "BUTTON"
                        && lies_in(one, ".over")
                        && one.get_attribute("tabindex").as_deref()
                            != Some("-1")
                });
                if inside.is_none() || inside == from {
                    event.prevent_default();
                    if let Some(to) =
                        to.and_then(|node| node.dyn_into::<HtmlElement>().ok())
                    {
                        let _ = to.focus();
                    }
                }
            }
            return;
        }
        if held && key.eq_ignore_ascii_case("k") {
            event.prevent_default();
            focus("search");
        }
    });
    listen("focusin", |event| {
        let control = event.target();
        let control = control.and_then(|one| one.dyn_into().ok());
        if let Some(control) = control {
            arrive(control);
        }
    });
}

/// The keyboard came to a control. Tab leads on from what the details cover.
fn arrive(control: HtmlElement) {
    if let Used::Tab { back } = USED.get() {
        show(&control);
        if is_covered(&control) {
            pass(&control, back);
            return;
        }
    }
    HOLDERS.with_borrow_mut(|holders| {
        holders.retain(|one| one.is_connected() && *one != control);
        holders.push(control);
    });
}

/// Brings all of a control into view. For one that gets the keyboard, WebKit
/// is content with a narrow part of it.
fn show(control: &Element) {
    let way = ScrollIntoViewOptions::new();
    way.set_block(ScrollLogicalPosition::Nearest);
    way.set_inline(ScrollLogicalPosition::Nearest);
    control.scroll_into_view_with_scroll_into_view_options(&way);
}

/// Brings a part of the page into view, which may not be drawn yet. Until then
/// there may still be the one that it takes the place of.
pub async fn reveal(part: &str) {
    sleep(25).await;
    until(|| find(part).is_some()).await;
    if let Some(part) = find(part) {
        show(&part);
    }
}

/// Brings all of a button into view that somebody pressed on the part of it
/// that was there.
pub fn show_pressed(event: &dioxus::events::MouseEvent) {
    use dioxus::web::WebEventExt;
    if let Some(button) = element(&event.as_web_event(), "button") {
        show(&button);
    }
}

/// Leads the keyboard on from a control to the next one that can be seen.
fn pass(control: &Element, back: bool) {
    let step = if back { before } else { after };
    let others = successors(step(control), step);
    let others = others.filter_map(|one| one.dyn_into::<HtmlElement>().ok());
    give(others.filter(|one| one.tab_index() >= 0 && !is_covered(one)));
}

/// What begins next on the page, which is the way of Tab.
fn after(one: &Element) -> Option<Element> {
    one.first_element_child().or_else(|| {
        let around = |one: &Element| one.parent_element();
        let mut around = successors(Some(one.clone()), around);
        around.find_map(|one| one.next_element_sibling())
    })
}

/// What begins before it, which is the way back.
fn before(one: &Element) -> Option<Element> {
    let Some(beside) = one.previous_element_sibling() else {
        return one.parent_element();
    };
    successors(Some(beside), Element::last_element_child).last()
}

/// Gives the keyboard to the first control that takes it.
fn give(controls: impl Iterator<Item = HtmlElement>) {
    for control in controls {
        hold(&control);
        if holder().as_ref() == Some(&*control) {
            break;
        }
    }
}

/// The control that a page leads on to, once a form has made way for it.
pub const NEXT: &str = "next";

/// Gives the keyboard back when the details, a question or the bar for
/// changes went away with it: to the last control before that is still there,
/// or to the [`NEXT`] one after a form. Whoever uses the pointer does not need
/// it.
pub fn give_back() {
    if holder().is_some() || USED.get() == Used::Pointer {
        return;
    }
    let all = ".details, .seam, .over, .changes, .toast";
    let before = HOLDERS.with_borrow_mut(|holders| {
        // Where only a part of them went away, or the whole page, the browser
        // goes on from that place by itself.
        let went = |what| {
            holders.last().is_some_and(|last| {
                !last.is_connected()
                    && lies_in(last, what)
                    && !lies_in(last, ".work")
            })
        };
        let (went, decided) = (went(all), went(".changes"));
        holders.retain(|one| one.is_connected());
        let mut before = if went { holders.clone() } else { Vec::new() };
        before.extend(decided.then(|| find(NEXT)).flatten());
        before
    });
    // Restore an input's caret and selection without selecting its value.
    for control in before.into_iter().rev() {
        let _ = control.focus();
        if holder().is_some() {
            break;
        }
    }
}

/// What has the keyboard, if anything on the page has.
fn holder() -> Option<Element> {
    let document = web_sys::window()?.document()?;
    document
        .active_element()
        .filter(|one| one.tag_name() != "BODY")
}

/// Whether a control lies in such an element. It still does once both are
/// gone.
fn lies_in(control: &Element, what: &str) -> bool {
    control.closest(what).is_ok_and(|around| around.is_some())
}

/// The details where they lie over the work, as they do in a narrow window.
fn sheet() -> Option<Element> {
    let document = web_sys::window()?.document()?;
    // Only there they have a button of their own that closes them.
    let close = ".work > .details > .close";
    let close = document.query_selector(close).ok()??;
    let is_there = close.get_bounding_client_rect().height() > 0.0;
    close.parent_element().filter(|_| is_there)
}

/// Whether the details lie over the work now.
pub fn lies_over() -> bool {
    sheet().is_some()
}

/// Whether the details lie over a control, or leave only an edge of it that
/// nobody would notice.
fn is_covered(control: &Element) -> bool {
    const EDGE: f64 = 16.0;
    lies_in(control, ".work")
        && !lies_in(control, ".details")
        && sheet().is_some_and(|sheet| {
            let control = control.get_bounding_client_rect();
            let sheet = sheet.get_bounding_client_rect();
            sheet.left() - control.left() < control.width().min(EDGE)
        })
}

fn find(id: &str) -> Option<HtmlElement> {
    let document = web_sys::window()?.document()?;
    document.get_element_by_id(id)?.dyn_into().ok()
}

/// Waits until something is drawn or gone, which happens a little after what
/// led to it.
async fn until(is_so: impl Fn() -> bool) {
    for _ in 0..40 {
        if is_so() {
            break;
        }
        sleep(25).await;
    }
}

/// Sends the keyboard to a control. What stands in a field is selected, so
/// that typing replaces it.
pub fn focus(id: &str) {
    if let Some(control) = find(id) {
        hold(&control);
    }
}

/// Sends it to a control that has just been drawn, unless somebody is in
/// another one already.
pub fn offer(id: &str) {
    if holder().is_none() {
        focus(id);
    }
}

/// Sends it to a control that may not be drawn yet.
pub async fn focus_soon(id: &str) {
    until(|| find(id).is_some()).await;
    focus(id);
}

fn hold(control: &HtmlElement) {
    let _ = control.focus();
    if let Some(field) = control.dyn_ref::<web_sys::HtmlInputElement>() {
        field.select();
    }
}

/// Leads the keyboard to what can be changed in a row, once it is drawn. The
/// browser brings it into view.
pub async fn lead_into(row: String) {
    until(|| find(&row).is_some()).await;
    let control = || -> Option<HtmlElement> {
        let row = find(&row)?;
        let control = row.query_selector(".control :enabled").ok()?;
        let control = control.or(row.query_selector(":enabled").ok()?);
        control?.dyn_into().ok()
    };
    if let Some(control) = control() {
        hold(&control);
    }
}

/// Leads the keyboard from one part of an element to another one, counted from
/// the first.
pub fn lead_to(
    event: &dioxus::events::KeyboardEvent,
    among: &str,
    part: usize,
) {
    use dioxus::web::WebEventExt;
    let part = format!(":scope > :nth-child({})", part + 1);
    let part = element(&event.as_web_event(), among)
        .and_then(|among| among.query_selector(&part).ok()?)
        .and_then(|part| part.dyn_into::<HtmlElement>().ok());
    if let Some(part) = part {
        hold(&part);
    }
}

/// Where a key leads from one thing among others that stand in lines beside
/// each other: to the next one, to a line above or below, or to an end. Those
/// that are cut off have no place there.
pub fn lead_around(
    event: &dioxus::events::KeyboardEvent,
    among: &str,
    from: usize,
) -> Option<usize> {
    use dioxus::{prelude::*, web::WebEventExt};
    let key = event.key();
    let keys = [
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
        Key::Home,
        Key::End,
    ];
    if !keys.contains(&key) || !event.modifiers().is_empty() {
        return None;
    }
    let among = element(&event.as_web_event(), among)?;
    let end = among.get_bounding_client_rect().bottom();
    let first = among.first_element_child();
    let all = std::iter::successors(first, |one| one.next_element_sibling());
    let all = all.map(|one| (one.get_bounding_client_rect().top(), one));
    let all: Vec<_> = all.take_while(|(top, _)| *top < end - 1.0).collect();
    let (top, _) = all.first()?;
    let line = all
        .iter()
        .take_while(|(other, _)| (other - top).abs() < 1.0);
    let (line, last) = (line.count(), all.len() - 1);
    let to = match key {
        Key::ArrowLeft => from.saturating_sub(1),
        Key::ArrowRight => from + 1,
        Key::ArrowUp if from >= line => from - line,
        Key::ArrowDown if from + line <= last => from + line,
        Key::Home => 0,
        Key::End => last,
        _ => from,
    };
    let to = to.min(last);
    event.prevent_default();
    hold(all[to].1.dyn_ref()?);
    Some(to)
}

/// Scrolls a table and leads the keyboard to one of its rows.
pub fn lead_down(table: &Element, offset: f64, row: usize) {
    table.set_scroll_top(offset as i32);
    let row = format!("[aria-rowindex=\"{}\"]", row + 1);
    let row = table.query_selector(&row).ok().flatten();
    let row = row.and_then(|row| row.dyn_into::<HtmlElement>().ok());
    if let Some(row) = row {
        let _ = row.focus();
    }
}

/// Some rows of a table are not drawn any more. If one of them has the
/// keyboard, the table takes it.
pub fn keep_in(event: &dioxus::events::ScrollEvent) {
    use dioxus::web::WebEventExt;
    let table = event.as_web_event().target();
    let table = table.and_then(|one| one.dyn_into::<HtmlElement>().ok());
    let around = holder().and_then(|one| one.closest(".table").ok()?);
    if let Some(table) = table
        && around.as_ref() == Some(&*table)
    {
        let _ = table.focus();
    }
}

/// What an event is about: the nearest element around the pointer that fits.
pub fn element(event: &web_sys::Event, wanted: &str) -> Option<Element> {
    let target = event.target()?.dyn_into::<Element>().ok()?;
    target.closest(wanted).ok()?
}

/// Where the pointer is in such an element, from 0 on its left to 1.
pub fn share(
    event: &dioxus::events::PointerEvent,
    wanted: &str,
) -> Option<f64> {
    use dioxus::web::WebEventExt;
    let event = event.as_web_event();
    let around = element(&event, wanted)?.get_bounding_client_rect();
    let x = f64::from(event.client_x()) - around.left();
    (around.width() > 0.0).then(|| (x / around.width()).clamp(0.0, 1.0))
}

/// Forgets something that this browser remembered.
pub fn forget(name: &str) {
    if let Some(storage) = storage() {
        let _ = storage.remove_item(&format!("ferrex.{name}"));
    }
}
