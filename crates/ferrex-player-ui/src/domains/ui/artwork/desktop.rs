//! The desktop's editor for the pictures of a collection or a channel: how
//! each of them looks, and where it comes from.
use super::{
    view::{Preview, artwork_image, preview},
    *,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, attention, bar, cell, empty, ends, failed,
    field, framed, icon, item, label, loading,
    notice::working,
    paint::{Edges, Paint, Side},
    panel, press, prose, scroll, slider,
    slider::Slider,
    space, surface, tabs, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Id, Row, column, container, responsive, row},
};

/// The editor in place of the page that it was opened from.
pub fn editor_view(state: &State) -> Option<Element<'_, UiMessage>> {
    let ui = &state.domains.ui.state;
    let desk = Desk {
        state,
        editor: ui.artwork.editor.as_ref()?,
        kit: ui.size_provider.kit(),
    };
    Some(responsive(move |room| desk.view(room)).into())
}

/// How far from the edge the words of an [`item`] start.
const LINE: f32 = 14.0;

#[derive(Clone, Copy)]
struct Desk<'a> {
    state: &'a State,
    editor: &'a Editor,
    kit: Kit,
}

impl<'a> Desk<'a> {
    fn view(self, room: Size) -> Element<'a, UiMessage> {
        let kit = &self.kit;
        let (wide, tall) =
            (room.width / kit.scale(), room.height / kit.scale());
        let narrow = wide < 760.0;
        let below: Element<'a, UiMessage> = if narrow {
            let height = kit.px((0.4 * tall).clamp(160.0, 320.0));
            let all = column![
                self.picture(height.into()),
                surface(Paint::none(), self.sources(true))
                    .padding(Padding::ZERO.top(1.0))
                    .edge(Side::Top, tone::seam_strong()),
            ];
            scroll(kit, all).id("artwork-page").into()
        } else {
            // The search stays in view while its results scroll, if there is
            // room for some of them below it.
            let low = tall < 520.0;
            let sources = self.sources(low);
            let sources = if low {
                scroll(kit, sources).id("artwork-sources").into()
            } else {
                sources
            };
            let sources = surface(Paint::none(), sources)
                .padding(Padding::ZERO.left(1.0))
                .edge(Side::Left, tone::seam_strong())
                .width(Length::FillPortion(2))
                .height(Length::Fill);
            let picture = container(self.picture(Length::Fill))
                .width(Length::FillPortion(3));
            row![picture, sources].height(Length::Fill).into()
        };
        let page = column![
            self.top(narrow),
            self.pictures(narrow),
            // What is below keeps the keyboard when a problem comes or goes.
            Column::new().push(self.problem()),
            below,
        ];
        panel(page.height(Length::Fill)).into()
    }

    /// Sends a message only while something can be changed.
    fn sends(self, message: Message) -> Option<UiMessage> {
        self.editor.is_editable().then(|| message.into())
    }

    /// Whose pictures they are, and how to end this.
    fn top(self, narrow: bool) -> Element<'a, UiMessage> {
        let (kit, editor) = (&self.kit, self.editor);
        let named = |words: &'static str| {
            action(kit, words).id(format!("artwork-{words}"))
        };
        let (close, save) = if editor.unknown {
            ("Check save and close", "Retry original save")
        } else {
            ("Close", "Save artwork")
        };
        let close = named(close)
            .on_press_maybe((!editor.busy).then(|| Message::Close.into()));
        let reset = named("Reset all to automatic")
            .on_press_maybe(self.sends(Message::Reset));
        let reset = if narrow {
            reset.only_icon(Icon::RotateCcw)
        } else {
            reset
        };
        let saving = editor.busy && editor.command.is_some();
        let save = named(save)
            .lead()
            .busy(saving)
            .on_press_maybe(editor.can_save().then(|| Message::Save.into()));
        let top = bar(kit, "Artwork")
            .note(editor.title.as_str())
            .back(close)
            .action(reset)
            .action(save);
        // Saving shows on its own button.
        if !editor.busy || saving {
            return top.into();
        }
        let words = if editor.pending_upload.is_some() {
            "Uploading…"
        } else {
            "Working…"
        };
        let words = label(kit, words).size(Type::Small).ink(Ink::Soft);
        let waits = row![working(kit), words]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center);
        top.trail(waits).into()
    }

    /// The three pictures, and what is in the place of each.
    fn pictures(self, narrow: bool) -> Element<'a, UiMessage> {
        let (kit, editor) = (&self.kit, self.editor);
        let before = overrides(&editor.base);
        let all = [Variant::Poster, Variant::Backdrop, Variant::Thumbnail];
        let cells = all.map(|variant| {
            let (name, at) = (variant.label(), variant.index());
            let cell = cell(kit, name)
                .selected(variant == editor.variant)
                .id(format!("artwork-{name}"));
            let origin = variants(&editor.base)[at].map(|now| now.origin);
            let (words, ink) = if editor.overrides[at] != before[at] {
                ("Changed", Ink::Live)
            } else {
                let words = match origin {
                    None | Some(ArtworkOrigin::Automatic) => "Automatic",
                    Some(ArtworkOrigin::Selected) => "Chosen",
                    Some(ArtworkOrigin::Uploaded) => "Uploaded",
                };
                (words, Ink::Dim)
            };
            let cell = if narrow { cell } else { cell.note(words, ink) };
            match self.sends(Message::Variant(variant)) {
                Some(message) => cell.on_press(message),
                None => cell,
            }
        });
        tabs(kit, cells).into()
    }

    /// What did not work, and what to do about it.
    fn problem(self) -> Option<Element<'a, UiMessage>> {
        let (kit, editor) = (&self.kit, self.editor);
        // While it uploads again it stays, and so does the keyboard.
        let again = editor.pending_upload.is_some().then(|| {
            action(kit, "Retry upload")
                .bare()
                .id("artwork-Retry upload")
                .busy(editor.busy)
                .on_press(Message::RetryUpload.into())
        });
        let words = match &editor.error {
            Some(error) => error.as_str(),
            None if again.is_some() && !editor.busy => {
                "The upload is not finished."
            }
            None => return None,
        };
        let (what, next) = words.split_once(". ").unwrap_or((words, ""));
        let what = what.trim_end_matches('.');
        Some(attention(kit, what, next).action(again).into())
    }

    /// The picture as it will look, and which part of it shows.
    fn picture(self, height: Length) -> Element<'a, UiMessage> {
        let shown = responsive(move |room| self.shown(room));
        let well = surface(Paint::well(), shown)
            .width(Length::Fill)
            .height(height);
        column![well, self.part()].into()
    }

    fn shown(self, room: Size) -> Element<'a, UiMessage> {
        let (kit, editor) = (&self.kit, self.editor);
        let ratio = editor.variant.ratio();
        // Larger than this, the pictures of most titles would be blurred.
        let widest = match editor.variant {
            Variant::Poster => 400.0,
            Variant::Backdrop | Variant::Thumbnail => 960.0,
        };
        let edges = 2.0 * kit.px(space::WIDE);
        let width = (room.width - edges)
            .min((room.height - edges) * ratio)
            .clamp(0.0, kit.px(widest))
            .floor();
        let height = (width / ratio).floor();
        let Preview {
            iid,
            size,
            crop,
            preview,
        } = preview(self.state, editor);
        let picture = if iid.is_some() {
            artwork_image(iid, size, crop, preview, width, height)
        } else {
            let known = variants(&editor.base)[editor.variant.index()];
            let words = if known.is_some() {
                "Ferrex chooses a picture when you save"
            } else {
                "There is no picture yet"
            };
            let paint = Paint::fill(tone::track());
            let words = prose(kit, words, Type::Small, Ink::Dim).center();
            surface(paint.edges(Edges::all(tone::seam_strong())), words)
                .padding(kit.px(space::SMALL))
                .width(width)
                .height(height)
                .center()
                .into()
        };
        surface(Paint::none(), picture).fill().center().into()
    }

    /// How near the picture is, and which part of it shows.
    fn part(self) -> Element<'a, UiMessage> {
        let kit = &self.kit;
        let Preview { iid, crop, .. } = preview(self.state, self.editor);
        let open = self.editor.is_editable() && iid.is_some();
        let zoom = 10000.0 / f32::from(crop.width);
        // Nothing can move while all of the picture shows.
        let place = |from: u16, size: u16| {
            (size < 10000).then(|| f32::from(from) / f32::from(10000 - size))
        };
        let (across, down) =
            (place(crop.x, crop.width), place(crop.y, crop.height));
        let zoomed =
            slider(kit, 1.0..=4.0, zoom, |to| Message::Zoom(to).into())
                .step(0.05)
                .rest(1.0)
                .id("artwork-zoom")
                .disabled(!open);
        let moved = |place: Option<f32>, to: fn(f32) -> Message| {
            slider(kit, 0.0..=1.0, place.unwrap_or(0.5), move |at| {
                to(at).into()
            })
            .step(0.01)
            .rest(0.5)
            .disabled(!open || place.is_none())
        };
        let line = |name,
                    slider: Slider<'a, UiMessage>,
                    amount: Option<f32>| {
            let amount = amount.map(|amount| format!("{:.0}%", 100.0 * amount));
            Row::new()
                .push(label(kit, name).ink(Ink::Soft).width(kit.px(76.0)))
                .push(slider)
                .push(
                    label(kit, amount.unwrap_or_else(|| "–".to_owned()))
                        .right()
                        .width(kit.px(52.0)),
                )
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center)
        };
        let hint = (open && across.or(down).is_none()).then(|| {
            label(kit, "Zoom in to move the picture")
                .size(Type::Small)
                .ink(Ink::Dim)
        });
        let head = ends(
            label(kit, "Crop and position").strong(),
            Row::new().push(hint),
        );
        let across_slider = moved(across, Message::Horizontal);
        let down_slider = moved(down, Message::Vertical);
        let lines = Column::new()
            .push(head.gap(kit.px(space::GAP)))
            .push(line("Zoom", zoomed, Some(zoom)))
            .push(line(
                "Horizontal",
                across_slider.id("artwork-horizontal"),
                across,
            ))
            .push(line("Vertical", down_slider.id("artwork-vertical"), down));
        surface(Paint::none(), lines)
            .padding(kit.pad(space::GAP, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam_strong())
            .into()
    }

    /// Where the picture comes from. All of it is one page in a window with
    /// too little room to let only the results of the search scroll.
    fn sources(self, one_page: bool) -> Element<'a, UiMessage> {
        let (kit, editor) = (&self.kit, self.editor);
        let at = editor.variant.index();
        let now = variants(&editor.base)[at].map(|now| now.iid);
        let source = self.source();
        let existing = match source {
            Some(ArtworkSelection::Existing { iid }) => Some(*iid),
            _ => None,
        };
        let kept = existing.is_some() && existing == now;
        let uploaded = matches!(source, Some(ArtworkSelection::Upload { .. }));
        let way = |words: &'static str, icon, remark, chosen, message| {
            item(kit, words)
                .icon(icon)
                .remark(remark)
                .selected(chosen)
                .id(format!("artwork-{words}"))
                .on_press_maybe(message)
        };
        let current = if now.is_some() {
            way(
                "Use current image",
                Icon::Image,
                "The one that is in use now.",
                kept,
                self.sends(Message::Current),
            )
        } else {
            way(
                "Use current image",
                Icon::Image,
                "There is none right now.",
                false,
                None,
            )
        };
        let ways = column![
            way(
                "Use automatic",
                Icon::Sparkles,
                "Ferrex chooses one from the titles.",
                source.is_none(),
                self.sends(Message::Automatic),
            ),
            current,
            way(
                "Upload image",
                Icon::Upload,
                "JPEG, PNG or WebP · up to 8 MiB",
                uploaded,
                self.sends(Message::PickFile),
            ),
        ];
        // Nothing else moves when the search comes or goes.
        if !editor.is_editable() {
            return ways.into();
        }
        let found = existing.is_some() && !kept;
        let found = found.then(|| {
            row![
                icon(kit, Icon::Check).size(16.0).ink(Ink::Live),
                label(kit, "Chosen").size(Type::Small).ink(Ink::Soft),
            ]
            .spacing(kit.px(space::TINY))
            .align_y(Alignment::Center)
        });
        let query = field::text(kit, &editor.search.query)
            .icon(Icon::Search)
            .placeholder("Search titles in your libraries")
            .id("artwork-query")
            .width(Length::Fill)
            .on_input(|words| Message::Query(words).into());
        let head = ends(
            label(kit, "Choose from library").strong(),
            Row::new().push(found),
        );
        let search = column![head.gap(kit.px(space::GAP)), query]
            .spacing(kit.px(space::SMALL));
        let search = surface(Paint::none(), search)
            .padding(kit.pad(space::GAP, LINE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam());
        column![ways, search, self.results(one_page)].into()
    }

    /// What was chosen, if it is not left to Ferrex.
    fn source(self) -> Option<&'a ArtworkSelection> {
        let chosen = &self.editor.overrides[self.editor.variant.index()];
        chosen.as_ref().map(|chosen| &chosen.source)
    }

    /// What the search found, or why it found nothing.
    fn results(self, one_page: bool) -> Element<'a, UiMessage> {
        let kit = &self.kit;
        let search = &self.editor.search;
        let again = |words| {
            action(kit, words)
                .id("artwork-Retry search")
                .on_press(Message::RetrySearch.into())
        };
        let nothing: Element<'a, UiMessage> = if search.loading {
            let words = "Pictures of the titles that match appear here.";
            loading(kit, "Searching your libraries", words).into()
        } else if let Some(error) = &search.error {
            // Words that are too long were never sent. To send them again
            // would not help.
            let again = search.request.is_some().then(|| again("Retry search"));
            failed(kit, "The search did not work", error.as_str())
                .action(again)
                .into()
        } else if let (Some(request), false) =
            (&search.request, search.choices.is_empty())
        {
            let request = request.id;
            let found = responsive(move |room| self.found(room.width, request))
                .height(Length::Shrink);
            let more = search.more.then(|| {
                let words = "More titles match. Refine your search.";
                prose(kit, words, Type::Small, Ink::Dim)
            });
            let all = Column::new()
                .push(found)
                .push(more)
                .spacing(kit.px(space::GAP))
                .padding(Padding {
                    top: 0.0,
                    right: kit.px(LINE),
                    bottom: kit.px(space::EDGE),
                    left: kit.px(LINE),
                });
            return if one_page {
                all.into()
            } else {
                scroll(kit, all).id("artwork-results").into()
            };
        } else if search.query.trim().is_empty() {
            let words = "Type the title of a film, a series or an episode.";
            empty(kit, Icon::Image, "Pictures from your libraries", words)
                .into()
        } else if search.request.is_none() {
            // Another way was tried since.
            let words = "Search again to see the pictures.";
            empty(kit, Icon::Search, "The results are closed", words)
                .action(again("Search again"))
                .into()
        } else {
            let words = "Try another title.";
            empty(kit, Icon::Search, "No matching artwork found", words).into()
        };
        if one_page {
            container(nothing).height(kit.px(220.0)).into()
        } else {
            nothing
        }
    }

    /// The pictures that the search found, cut as they would be.
    fn found(self, room: f32, request: Uuid) -> Element<'a, UiMessage> {
        let kit = &self.kit;
        let gap = kit.px(space::GAP);
        let least = kit.px(match self.editor.variant {
            Variant::Poster => 96.0,
            Variant::Backdrop | Variant::Thumbnail => 160.0,
        });
        let columns = ((room + gap) / (least + gap)).floor().max(1.0);
        let width = ((room + gap) / columns - gap).floor().max(0.0);
        let choices = self.editor.search.choices.iter();
        let cards = choices.map(|one| self.candidate(one, request, width));
        Row::with_children(cards).spacing(gap).wrap().into()
    }

    fn candidate(
        self,
        choice: &'a candidates::Choice,
        request: Uuid,
        width: f32,
    ) -> Element<'a, UiMessage> {
        let (kit, editor) = (&self.kit, self.editor);
        let iid = choice.iid;
        let chosen = self.source() == Some(&ArtworkSelection::Existing { iid });
        // The round corners of the picture need some of the card around them,
        // and the lines of the card lie around all of it.
        let inset = kit.px(space::SMALL) + 1.0;
        let inside = (width - 2.0 * inset).max(0.0);
        let picture = artwork_image(
            Some(iid),
            Some(choice.category.image_size()),
            ArtworkCrop::default(),
            None,
            inside,
            (inside / editor.variant.ratio()).round(),
        );
        let check =
            chosen.then(|| icon(kit, Icon::Check).size(16.0).ink(Ink::Live));
        let name = label(kit, choice.title.as_str()).size(Type::Small);
        let name = Row::new()
            .push(check)
            .push(name.lines(2).fill())
            .spacing(kit.px(space::TINY))
            // As high as two lines, so that all cards are alike.
            .height(kit.px(2.0 * 18.0));
        let content = column![picture, name].spacing(kit.px(space::SMALL));
        let select = Message::Select(CandidateSelection {
            request,
            visit: editor.visit,
            variant: editor.variant,
            iid,
        });
        let card = press(kit, content, |status| {
            let fill = if status.pressed {
                tone::pressed()
            } else if status.hovered {
                tone::hover()
            } else {
                tone::raised()
            };
            Paint::fill(fill).edges(Edges::all(tone::seam()))
        })
        .padding(inset)
        .width(width)
        .align_y(Alignment::Start)
        .named(choice.title.as_str())
        .id(Id::from(format!("artwork-candidate:{request}:{iid}")))
        .on_press(select.into());
        framed(kit, chosen, 0.0, card)
    }
}
