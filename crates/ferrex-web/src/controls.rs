//! The square parts that pages are made of, by the same names as in the
//! desktop's kit.

use crate::{bench::Bench, signs};
use dioxus::prelude::*;
use ferrex_console::{
    Facts, Mood,
    desk::{Desk, Message},
};

/// The colour of words about something that is so.
pub fn ink(mood: Mood) -> &'static str {
    match mood {
        Mood::Quiet => "dim",
        Mood::Busy => "live",
        Mood::Wrong => "warn",
    }
}

/// A sign beside words that say the same.
pub fn sign(name: &str) -> Element {
    rsx! {
        svg {
            class: "sign",
            view_box: "0 0 24 24",
            "aria-hidden": "true",
            dangerous_inner_html: signs::drawing(name),
        }
    }
}

/// The close control belongs to the caller, which also owns the lifetime.
pub fn toast(words: String, attention: bool, close: Element) -> Element {
    rsx! {
        div { class: if attention { "toast attention" } else { "toast" },
            {sign(if attention { "triangle-alert" } else { "check" })}
            p { "{words}" }
            {close}
        }
    }
}

/// A square button.
#[derive(Debug, Clone)]
pub struct Action {
    word: String,
    look: &'static str,
    sign: Option<&'static str>,
    only_sign: bool,
    busy: bool,
    off: bool,
    id: Option<&'static str>,
    message: Option<Message>,
}

/// A button with a word on it. It is only there for whoever may do what it
/// stands for.
pub fn action(word: impl Into<String>) -> Action {
    Action {
        word: word.into(),
        look: "",
        sign: None,
        only_sign: false,
        busy: false,
        off: false,
        id: None,
        message: None,
    }
}

impl Action {
    /// The one that a page leads to.
    pub fn lead(self) -> Self {
        Self {
            look: "lead",
            ..self
        }
    }

    /// Stops or deletes something.
    pub fn danger(self) -> Self {
        Self {
            look: "danger",
            ..self
        }
    }

    pub fn quiet(self) -> Self {
        Self {
            look: "quiet",
            ..self
        }
    }

    pub fn sign(self, sign: &'static str) -> Self {
        Self {
            sign: Some(sign),
            ..self
        }
    }

    /// Shows the sign alone. The word is still read out.
    pub fn only_sign(self, sign: &'static str) -> Self {
        Self {
            sign: Some(sign),
            only_sign: true,
            ..self
        }
    }

    /// Whether it is already doing what it stands for.
    pub fn busy(self, busy: bool) -> Self {
        Self { busy, ..self }
    }

    /// Whether it cannot be pressed now.
    pub fn off(self, off: bool) -> Self {
        Self { off, ..self }
    }

    /// Its name on the page, by which the keyboard gets there.
    pub fn id(self, id: &'static str) -> Self {
        Self {
            id: Some(id),
            ..self
        }
    }

    pub fn on_press(self, message: Message) -> Self {
        self.on_press_maybe(Some(message))
    }

    pub fn on_press_maybe(self, message: Option<Message>) -> Self {
        Self { message, ..self }
    }

    fn is_offered(&self, desk: &Desk) -> bool {
        self.message
            .as_ref()
            .is_none_or(|message| desk.may(message))
    }

    pub fn view(self, bench: Bench) -> Element {
        if !self.is_offered(&bench.desk.read()) {
            return rsx! {};
        }
        let Self {
            word,
            look,
            sign,
            only_sign,
            busy,
            off,
            id,
            message,
        } = self;
        // A browser takes the keyboard from a button that is `disabled`. This
        // one keeps it when its own press switches it off. Otherwise Tab does
        // not lead there.
        let message = message.filter(|_| !off && !busy);
        let off = message.is_none();
        let hint = only_sign.then(|| word.clone());
        rsx! {
            button {
                id,
                class: "action {look}",
                class: if busy { "busy" },
                class: if only_sign { "square" },
                r#type: "button",
                title: hint,
                "aria-label": "{word}",
                "aria-busy": "{busy}",
                "aria-disabled": if off { "true" },
                tabindex: if off { "-1" },
                onclick: move |event| {
                    event.stop_propagation();
                    if let Some(message) = message.clone() {
                        bench.act(message);
                    }
                },
                if let Some(name) = sign { {self::sign(name)} }
                if !only_sign { span { "{word}" } }
            }
        }
    }
}

/// Buttons beside each other along the bottom of a pane.
pub fn footer(
    bench: Bench,
    actions: impl IntoIterator<Item = Action>,
) -> Element {
    let desk = bench.desk.read();
    let actions = actions.into_iter().filter(|one| one.is_offered(&desk));
    let actions: Vec<_> = actions.collect();
    if actions.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "footer",
            for action in actions { {action.view(bench)} }
        }
    }
}

/// The name of a pane, a note, and buttons on its right.
pub fn bar(name: &str, note: &str, actions: Vec<Element>) -> Element {
    rsx! {
        div { class: "bar",
            h2 { "{name}" }
            span { class: "note", "{note}" }
            div { class: "actions", for action in actions { {action} } }
        }
    }
}

/// The one sentence on top of a page.
pub fn statement(
    sentence: &str,
    note: Option<&str>,
    trail: Option<Element>,
) -> Element {
    rsx! {
        div { class: "statement",
            div { class: "words",
                h1 { "{sentence}" }
                if let Some(note) = note { p { "{note}" } }
            }
            {trail}
        }
    }
}

/// A row that leads to something, or tells something.
#[derive(Debug, Clone)]
pub struct Entry {
    name: String,
    sign: Option<&'static str>,
    picture: Option<Option<String>>,
    /// Whether that is a poster.
    is_tall: bool,
    detail: Option<(String, &'static str)>,
    aside: Option<(String, String)>,
    selected: bool,
    progress: Option<f32>,
    message: Option<Message>,
}

pub fn entry(name: impl Into<String>) -> Entry {
    Entry {
        name: name.into(),
        sign: None,
        picture: None,
        is_tall: false,
        detail: None,
        aside: None,
        selected: false,
        progress: None,
        message: None,
    }
}

impl Entry {
    pub fn sign(self, sign: &'static str) -> Self {
        Self {
            sign: Some(sign),
            ..self
        }
    }

    /// Artwork in front of it, by its address, or an empty place for it.
    pub fn picture(self, address: Option<String>) -> Self {
        Self {
            picture: Some(address),
            ..self
        }
    }

    /// The same for a poster.
    pub fn poster(self, address: Option<String>) -> Self {
        Self {
            is_tall: true,
            ..self.picture(address)
        }
    }

    pub fn detail(self, words: impl Into<String>, ink: &'static str) -> Self {
        Self {
            detail: Some((words.into(), ink)),
            ..self
        }
    }

    /// Two short things on the right, one above the other.
    pub fn aside(
        self,
        above: impl Into<String>,
        below: impl Into<String>,
    ) -> Self {
        Self {
            aside: Some((above.into(), below.into())),
            ..self
        }
    }

    pub fn selected(self, selected: bool) -> Self {
        Self { selected, ..self }
    }

    /// How far it is, from 0 to 1, as a line below it.
    pub fn progress(self, progress: Option<f32>) -> Self {
        Self { progress, ..self }
    }

    pub fn on_press(self, message: Message) -> Self {
        Self {
            message: Some(message),
            ..self
        }
    }

    pub fn view(self, bench: Bench) -> Element {
        let content = rsx! {
            if let Some(name) = self.sign { {sign(name)} }
            if let Some(address) = &self.picture {
                span {
                    class: "thumb",
                    class: if self.is_tall { "tall" },
                    {picture(address.as_deref())}
                }
            }
            span { class: "words",
                b { "{self.name}" }
                if let Some((words, ink)) = &self.detail {
                    span { class: "{ink}", "{words}" }
                }
            }
            if let Some((above, below)) = &self.aside {
                span { class: "aside",
                    b { "{above}" }
                    span { "{below}" }
                }
            }
            if let Some(done) = self.progress { {progress(done)} }
        };
        let desk = bench.desk.read();
        let message = self.message.filter(|message| desk.may(message));
        let Some(message) = message else {
            return rsx! {
                div {
                    class: "entry",
                    class: if self.selected { "selected" },
                    {content}
                }
            };
        };
        rsx! {
            button {
                class: "entry",
                class: if self.selected { "selected" },
                r#type: "button",
                "aria-pressed": "{self.selected}",
                onclick: move |_| bench.act(message.clone()),
                {content}
            }
        }
    }
}

/// The line that fills along the bottom of a row or a picture.
pub fn progress(done: f32) -> Element {
    let done = 100.0 * done.clamp(0.0, 1.0);
    rsx! { span { class: "progress", i { width: "{done:.1}%" } } }
}

/// Artwork by its address below the server's. Another address is another
/// picture, which starts over.
pub fn picture(address: Option<&str>) -> Element {
    let picture = address.map(|address| {
        let address = address.to_owned();
        rsx! { Picture { key: "{address}", address: address.clone() } }
    });
    rsx! { {picture.into_iter()} }
}

/// The server may still have to fetch a picture itself, so one that is
/// missing is asked for a few more times.
#[component]
fn Picture(address: String) -> Element {
    let mut tries = use_signal(|| 0_u32);
    let mut shown = use_signal(|| false);
    let again = tries();
    let source = match again {
        0 => address,
        _ if address.contains('?') => format!("{address}&again={again}"),
        _ => format!("{address}?again={again}"),
    };
    rsx! {
        img {
            class: "picture",
            class: if shown() { "shown" },
            src: "{source}",
            alt: "",
            onload: move |_| shown.set(true),
            onerror: move |_| async move {
                if again < 4 {
                    crate::web::sleep(2_000 << again).await;
                    tries.set(again + 1);
                }
            },
        }
    }
}

/// Names and values below each other.
pub fn facts(known: Facts) -> Element {
    rsx! {
        dl { class: "facts",
            for (name, value) in known {
                dt { "{name}" }
                dd { "{value}" }
            }
        }
    }
}

/// Something that needs somebody.
pub fn attention(
    title: &str,
    detail: &str,
    action: Option<Element>,
) -> Element {
    rsx! {
        div { class: "attention",
            {sign("triangle-alert")}
            div { class: "words", b { "{title}" } p { "{detail}" } }
            {action}
        }
    }
}

/// Nothing is here, or not yet. Says what would be, or what to do.
pub fn empty(sign: &str, title: &str, detail: &str) -> Element {
    nothing_yet(sign, title, detail, rsx! {})
}

/// The same, with the button that changes it.
pub fn nothing_yet(
    sign: &str,
    title: &str,
    detail: &str,
    action: Element,
) -> Element {
    rsx! {
        div { class: "empty",
            {self::sign(sign)}
            h3 { "{title}" }
            p { "{detail}" }
            {action}
        }
    }
}

/// An answer is on its way.
pub fn loading(title: &str) -> Element {
    rsx! {
        div { class: "empty loading", role: "status",
            i { class: "wait" }
            h3 { "{title}" }
        }
    }
}

/// A few choices beside each other.
pub fn segments<T: Clone + PartialEq + 'static>(
    entries: impl IntoIterator<Item = (T, String)>,
    chosen: &T,
    off: bool,
    choose: impl Fn(T) + Clone + 'static,
) -> Element {
    let entries = entries.into_iter();
    let entries = entries.map(|(value, name)| (value, name, None));
    counted_segments(entries, chosen, off, choose)
}

/// The same with how much there is of each.
pub fn counted_segments<T: Clone + PartialEq + 'static>(
    entries: impl IntoIterator<Item = (T, String, Option<String>)>,
    chosen: &T,
    off: bool,
    choose: impl Fn(T) + Clone + 'static,
) -> Element {
    let entries = entries.into_iter().map(|(value, name, count)| {
        let on = value == *chosen;
        let choose = choose.clone();
        rsx! {
            button {
                key: "{name}",
                r#type: "button",
                role: "radio",
                class: if on { "on" },
                "aria-checked": "{on}",
                disabled: off,
                onclick: move |_| choose(value.clone()),
                "{name}"
                if let Some(count) = count {
                    " "
                    b { class: "dim", "{count}" }
                }
            }
        }
    });
    rsx! { div { class: "segments", role: "radiogroup", {entries} } }
}

/// One of many choices.
pub fn choice(
    name: &str,
    entries: impl IntoIterator<Item = (String, String)>,
    chosen: &str,
    off: bool,
    choose: impl Fn(String) + 'static,
) -> Element {
    let entries = entries.into_iter().map(|(value, name)| {
        let selected = value == chosen;
        rsx! {
            option { key: "{value}", value: "{value}", selected, "{name}" }
        }
    });
    rsx! {
        span { class: "choice",
            select {
                "aria-label": "{name}",
                disabled: off,
                onchange: move |event| choose(event.value()),
                {entries}
            }
            {sign("chevron-down")}
        }
    }
}

/// A box to tick beside something that has buttons of its own.
pub fn tick(name: &str, on: bool, turn: impl Fn(bool) + 'static) -> Element {
    rsx! {
        button {
            class: "tick",
            r#type: "button",
            role: "checkbox",
            "aria-label": "{name}",
            "aria-checked": "{on}",
            onclick: move |_| turn(!on),
            i { if on { {sign("check")} } }
        }
    }
}

/// On or off, with the word beside it.
pub fn switch(
    name: &str,
    on: bool,
    off: bool,
    turn: impl Fn(bool) + 'static,
) -> Element {
    rsx! {
        button {
            class: "switch",
            class: if on { "on" },
            r#type: "button",
            role: "switch",
            "aria-label": "{name}",
            "aria-checked": "{on}",
            disabled: off,
            onclick: move |_| turn(!on),
            i {}
            span { if on { "On" } else { "Off" } }
        }
    }
}

/// Feedback for a form occupies the same space while editing and on submit.
/// Whatever stands on further lines is quieter, for whoever wants to know more.
pub fn guidance(words: Option<String>) -> Element {
    let words = words.unwrap_or_default();
    let mut lines = words.lines();
    let first = lines.next().unwrap_or_default();
    rsx! {
        p { class: "problem form-guidance", "aria-live": "polite", "aria-atomic": "true",
            "{first}"
            for (at, line) in lines.enumerate() { span { key: "{at}", "{line}" } }
        }
    }
}

/// A field that text is typed into.
#[derive(Debug, Clone, Default)]
pub struct Field {
    pub id: String,
    pub name: String,
    pub text: String,
    pub placeholder: String,
    pub sign: Option<&'static str>,
    pub unit: String,
    pub wrong: Option<String>,
    pub validates: bool,
    /// Whether what is wrong with the whole form can be put right here.
    pub marked: bool,
    pub locked: bool,
    /// Shows dots, unless it is `shown`.
    pub secret: bool,
    pub shown: bool,
    pub numeric: bool,
}

impl Field {
    pub fn view(
        self,
        type_text: impl Fn(String) + 'static,
        submit: Option<Box<dyn Fn()>>,
        steps: Option<Box<dyn Fn(i32)>>,
    ) -> Element {
        let kind = if self.secret && !self.shown {
            "password"
        } else {
            "text"
        };
        let bench = consume_context::<Bench>();
        let wrong = self.marked || self.wrong.is_some();
        let reveal = self.secret.then(|| {
            let (word, name) = if self.shown {
                ("Hide", "eye-off")
            } else {
                ("Show", "eye")
            };
            let reveal = action(word).quiet().only_sign(name);
            reveal
                .on_press(Message::Reveal(self.id.clone()))
                .view(bench)
        });
        let steps = steps.map(std::rc::Rc::new);
        let stepper = steps.clone().map(|steps| {
            let (more, less) = (steps.clone(), steps);
            rsx! {
                span { class: "steps",
                    button {
                        r#type: "button", tabindex: "-1",
                        "aria-label": "Less", disabled: self.locked,
                        onclick: move |_| less(-1),
                        {sign("minus")}
                    }
                    button {
                        r#type: "button", tabindex: "-1",
                        "aria-label": "More", disabled: self.locked,
                        onclick: move |_| more(1),
                        {sign("plus")}
                    }
                }
            }
        });
        rsx! {
            div { class: "holder",
                div {
                    class: "field",
                    class: if wrong { "wrong" },
                    class: if self.locked { "locked" },
                    if let Some(name) = self.sign { {sign(name)} }
                    input {
                        id: "{self.id}",
                        r#type: kind,
                        "aria-label": "{self.name}",
                        "aria-invalid": "{wrong}",
                        "aria-describedby": if self.validates { "{self.id}-guidance" },
                        value: "{self.text}",
                        placeholder: "{self.placeholder}",
                        readonly: self.locked,
                        spellcheck: "false",
                        autocomplete: "off",
                        inputmode: if self.numeric { "numeric" },
                        oninput: move |event| type_text(event.value()),
                        onkeydown: move |event: KeyboardEvent| {
                            let step = match event.key() {
                                Key::ArrowUp => 1,
                                Key::ArrowDown => -1,
                                Key::Enter => {
                                    if let Some(submit) = &submit {
                                        submit();
                                    }
                                    return;
                                }
                                _ => return,
                            };
                            if let Some(steps) = &steps {
                                event.prevent_default();
                                steps(step);
                            }
                        },
                    }
                    if !self.unit.is_empty() {
                        span { class: "unit", "{self.unit}" }
                    }
                    {stepper}
                    {reveal}
                    if self.locked { {sign("lock")} }
                }
                if self.validates {
                    p { id: "{self.id}-guidance", class: "problem", "aria-live": "polite",
                        if let Some(wrong) = &self.wrong { "{wrong}" }
                    }
                }
            }
        }
    }
}

/// A line to copy, with a button that does it. A long name goes on in the next
/// line behind one of its dots.
pub fn code(bench: Bench, title: &str, text: String) -> Element {
    let copy = action("Copy").quiet().sign("copy");
    let copy = copy.on_press(Message::Copy(text.clone()));
    lines(title, &text, Some(copy.view(bench)))
}

/// The same with something else beside its name, or with nothing.
pub fn lines(title: &str, text: &str, trail: Option<Element>) -> Element {
    rsx! {
        div { class: "code",
            div { h3 { "{title}" } {trail} }
            pre {
                for part in text.split_inclusive('.') { "{part}" wbr {} }
            }
        }
    }
}
