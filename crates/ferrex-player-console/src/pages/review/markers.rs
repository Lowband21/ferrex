//! Scan status, library controls and timing edits for one cut at a time.
use super::Parts;
use crate::window::Window;
use ferrex_console::{
    desk::Message as Do,
    review::markers::{
        Action, Editor, Field, KINDS, ScanMarkers, SegmentKind,
        describe_report, describe_suggestion, playback_lines, segment_label,
        time,
    },
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Seam, Type, action, artwork, bar, choice, field, icon,
    instrument::meter, label, panel, prose, ruled, scroll, switch,
    workbench::list_seam,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column, responsive, row},
};

const LIST: Seam = list_seam("playback-markers.list");

type Body<'a> = Column<'a, Do>;

fn button<'a>(
    kit: &Kit,
    form: &Editor,
    title: &'static str,
    event: Action,
) -> ferrex_player_kit::action::Action<'a, Do> {
    action(kit, title)
        .disabled(form.busy())
        .on_press(Do::MarkerReview(event))
}

fn failures<'a>(
    kit: &Kit,
    form: &Editor,
) -> ferrex_player_kit::action::Action<'a, Do> {
    let filtered = form.failed_only();
    let label = if filtered {
        "Show all files"
    } else {
        "Show failed"
    };
    button(kit, form, label, Action::Failures(!filtered))
        .on(filtered)
        .id("markers:list:failures")
}

fn files<'a>(desk: &'a Window, kit: &Kit, pin_search: bool) -> Element<'a, Do> {
    let form = &desk.console.review.markers;
    let library = form.library();
    let names = desk
        .marker_libraries()
        .map(|lib| (lib.id, lib.name.as_str()));
    let picker = choice(kit, names, library.as_ref(), |id| {
        Do::MarkerReview(Action::Open(id))
    })
    .id("markers:library")
    .width(Length::Fill);
    let overview = button(kit, form, "Library overview", Action::Overview)
        .id("markers:overview")
        .on(form.selected.is_none() && form.confirmation().is_none())
        .width(Length::Fill);
    let filter = form
        .can_filter_failures()
        .then(|| failures(kit, form).quiet().width(Length::Fill));
    let find = field::text(kit, form.query.as_str())
        .id("markers:query")
        .placeholder("Find a file")
        .locked(form.busy())
        .on_input(|s| Do::MarkerReview(Action::Query(s)))
        .on_submit(Do::MarkerReview(Action::Find));
    let files = form.page.iter().flat_map(|page| &page.files).map(|item| {
        let selected = form
            .selected
            .as_ref()
            .is_some_and(|f| f.file_id == item.file_id);
        let kit = &kit.lit(selected);
        let lines = column![
            label(kit, item.name.as_str()).strong().fill(),
            label(kit, form.file_label(item))
                .size(Type::Small)
                .ink(if item.failed || item.reported {
                    Ink::Attention
                } else {
                    Ink::Dim
                })
                .lines(2)
                .fill(),
        ];
        ruled(kit, lines)
            .height(58.0)
            .padding(kit.pad(7.0, 10.0))
            .selected(selected)
            .id(format!("markers:file:{}", item.file_id))
            .on_press_maybe(
                (!form.busy())
                    .then_some(Do::MarkerReview(Action::Select(item.file_id))),
            )
            .into()
    });
    let next = form.page.as_ref().and_then(|p| p.next).map(|_| {
        button(kit, form, "Next page", Action::Next).width(Length::Fill)
    });
    let none =
        form.page
            .as_ref()
            .is_some_and(|p| p.files.is_empty())
            .then(|| {
                let words = if form.failed_only() {
                    "No failed files match this search"
                } else {
                    "No matching files"
                };
                prose(kit, words, Type::Small, Ink::Dim)
            });
    let files = Column::new().extend(files).push(none).push(next);
    let list = column![
        picker,
        overview,
        row![find, button(kit, form, "Find", Action::Find)]
            .spacing(kit.px(6.0)),
        filter,
    ]
    .spacing(kit.px(7.0))
    .padding(kit.px(8.0));
    if pin_search {
        list.push(scroll(kit, files)).into()
    } else {
        // In a stacked pane the controls alone can fill the whole height.
        scroll(kit, list.push(files)).into()
    }
}

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Do> {
    let form = &desk.console.review.markers;
    let list = {
        let kit = *kit;
        responsive(move |size| files(desk, &kit, size.height >= kit.px(280.0)))
    };
    let mut body = Column::new().spacing(kit.px(12.0)).padding(kit.px(16.0));
    if let Some(message) = &form.notice {
        body =
            body.push(prose(kit, message.as_str(), Type::Body, Ink::Attention));
    }
    if let Some((prompt, confirm)) = form.confirmation() {
        body = body.push(prose(kit, prompt, Type::Body, Ink::Text)).push(
            row![
                button(kit, form, "Go back", Action::Cancel),
                button(kit, form, confirm, form.confirmation_action()).lead(),
            ]
            .spacing(kit.px(8.0))
            .wrap(),
        );
    } else if let Some(selected) = &form.selected {
        let ink = if selected.failed || selected.reported {
            Ink::Attention
        } else {
            Ink::Soft
        };
        body = body
            .push(
                label(kit, selected.name.as_str())
                    .size(Type::Heading)
                    .strong()
                    .lines(2)
                    .fill(),
            )
            .push(prose(kit, form.file_label(selected), Type::Small, ink));
        if form.edge().is_none() && form.preview().is_none() {
            body = body.push(scan_status(kit, form));
        }
        body = file(kit, desk, body);
    } else if form.page.is_some() {
        body = settings(kit, form, body);
    }
    let status = if form.busy() {
        "Asking the server"
    } else if form.unsaved() {
        "Unsaved changes"
    } else {
        ""
    };
    let header = bar(kit, "Playback markers").note(status).whole().action(
        button(kit, form, "Refresh", Action::Refresh).busy(form.busy()),
    );
    Parts::new(panel(column![header, scroll(kit, body)]))
        .list(LIST, panel(list))
}

/// Only a scan with a known total gets a meter. Keep the underlying numbers
/// readable even when one more file makes no visible difference to its width.
fn scan_status<'a>(kit: &Kit, form: &Editor) -> Option<Element<'a, Do>> {
    let status = form.scan_status()?;
    let (sign, ink) = if status.warning {
        (Icon::TriangleAlert, Ink::Attention)
    } else if status.paused {
        (Icon::Pause, Ink::Soft)
    } else if status.working.is_some() {
        (Icon::Activity, Ink::Live)
    } else {
        (Icon::Clock, Ink::Soft)
    };
    let progress = status.meter();
    let head = row![
        icon(kit, sign).ink(ink),
        label(kit, status.title)
            .size(Type::Heading)
            .strong()
            .lines(3)
            .fill(),
    ]
    .align_y(Alignment::Center)
    .spacing(kit.px(8.0));
    let mut lines = column![head].spacing(kit.px(6.0));
    if let Some((done, total, words)) = progress {
        let share = done as f32 / total as f32;
        lines = lines.push(
            row![meter(kit, share), label(kit, words).strong()]
                .align_y(Alignment::Center)
                .spacing(kit.px(12.0)),
        );
    }
    if !status.detail.is_empty() {
        lines = lines.push(prose(kit, status.detail, Type::Body, Ink::Text));
    }
    if !status.counts.is_empty() {
        lines = lines.push(prose(kit, status.counts, Type::Small, Ink::Soft));
    }
    if let Some(working) = status.working {
        lines = lines.push(prose(kit, working, Type::Small, Ink::Live));
    }
    if let Some(issue) = status.issue {
        lines = lines.push(prose(kit, issue, Type::Small, Ink::Attention));
    }
    for recent in status.recent {
        lines = lines.push(
            label(kit, recent)
                .size(Type::Small)
                .ink(Ink::Soft)
                .lines(2)
                .fill(),
        );
    }
    if !status.updated.is_empty() {
        lines = lines.push(prose(kit, status.updated, Type::Small, Ink::Dim));
    }
    if form.selected.is_none() {
        let disabled = form.busy() || form.unsaved();
        let pause = status.can_pause.then(|| {
            let (word, sign) = if status.paused {
                ("Resume scans", Icon::Play)
            } else {
                ("Pause scans", Icon::Pause)
            };
            let pause = button(kit, form, word, Action::Pause(!status.paused))
                .icon(sign)
                .disabled(disabled)
                .id("markers:pause");
            if status.paused { pause.lead() } else { pause }
        });
        let retry = status.can_retry.then(|| {
            button(kit, form, "Retry failed", Action::RetryFailed)
                .icon(Icon::RefreshCw)
                .disabled(disabled)
                .id("markers:retry")
        });
        if pause.is_some() || retry.is_some() {
            lines = lines.push(
                Row::new()
                    .push(pause)
                    .push(retry)
                    .spacing(kit.px(6.0))
                    .wrap()
                    .vertical_spacing(kit.px(6.0)),
            );
        }
    }
    Some(lines.into())
}

fn controls<'a>(kit: &Kit, form: &Editor) -> Element<'a, Do> {
    let whole = form.selected.is_none();
    let scans = row![
        button(
            kit,
            form,
            if whole {
                "Check library chapters"
            } else {
                "Check chapters"
            },
            Action::Scan(ScanMarkers::Chapters)
        ),
        button(
            kit,
            form,
            if whole {
                "Analyze library"
            } else {
                "Analyze file"
            },
            Action::Scan(ScanMarkers::Analyze)
        ),
        button(
            kit,
            form,
            if whole {
                "Cancel library scans"
            } else {
                "Cancel file scan"
            },
            Action::Scan(ScanMarkers::Cancel)
        )
        .quiet(),
    ]
    .spacing(kit.px(6.0))
    .wrap();
    let help = "A chapter check reads named chapters and sidecar files. Analysis also checks sound and pictures for openings, credits and extra scenes.";
    let controls = column![scans, prose(kit, help, Type::Small, Ink::Dim)]
        .spacing(kit.px(8.0));
    let Some(summary) = form.season_summary() else {
        return controls.into();
    };
    column![
        controls,
        prose(kit, summary, Type::Small, Ink::Dim),
        row![
            button(
                kit,
                form,
                "Analyze season",
                Action::Season(ScanMarkers::Analyze)
            )
            .id("markers:season:analyze"),
            button(
                kit,
                form,
                "Cancel season scans",
                Action::Season(ScanMarkers::Cancel)
            )
            .quiet()
            .id("markers:season:cancel"),
        ]
        .spacing(kit.px(6.0))
        .wrap(),
    ]
    .spacing(kit.px(8.0))
    .into()
}

fn input<'a>(
    kit: &Kit,
    form: &Editor,
    key: Field,
    value: &'a str,
    title: &'static str,
    placeholder: &'static str,
    audition: bool,
) -> Element<'a, Do> {
    let field = field::text(kit, value)
        .id(format!("markers:{key:?}"))
        .placeholder(placeholder)
        .locked(form.busy())
        .width(kit.px(134.0))
        .on_input(move |text| Do::MarkerReview(Action::Type(key, text)));
    let sample = audition.then(|| {
        let word = match key {
            Field::Start(_) => "Check start",
            Field::End(_) => "Check end",
            _ => "Check finish",
        };
        button(kit, form, word, Action::Audition(key))
            .quiet()
            .id(format!("markers:check:{key:?}"))
            .disabled(form.busy() || value.trim().is_empty())
    });
    column![
        label(kit, title).size(Type::Small).ink(Ink::Dim),
        field,
        sample
    ]
    .spacing(kit.px(4.0))
    .into()
}

fn settings<'a>(kit: &Kit, form: &'a Editor, mut body: Body<'a>) -> Body<'a> {
    body = body
        .push(scan_status(kit, form))
        .push(controls(kit, form))
        .push(bar(kit, "Library coverage"))
        .push(prose(
            kit,
            "Counts and library scans include files outside your search.",
            Type::Small,
            Ink::Soft,
        ));
    let mut counts = Row::new().spacing(kit.px(12.0));
    for (name, value) in form.coverage() {
        counts = counts.push(
            column![
                label(kit, name)
                    .ink(Ink::Dim)
                    .size(Type::Small)
                    .lines(2)
                    .fill(),
                label(kit, value).strong(),
            ]
            .width(kit.px(170.0)),
        );
    }
    body = body.push(counts.wrap()).push(bar(kit, "Library settings"));
    for (key, title, on) in form.flags() {
        body = body.push(
            switch(kit, on, move |v| Do::MarkerReview(Action::Toggle(key, v)))
                .id(format!("markers:{key:?}"))
                .named(title)
                .disabled(form.busy()),
        );
    }
    let mut hours = Row::new().spacing(kit.px(12.0));
    for (key, title, value) in form.schedule() {
        hours = hours.push(input(kit, form, key, value, title, "", false));
    }
    body.push(hours.wrap())
        .push(prose(kit, "These hours apply to all scans, including manual requests. Enter 0–23 UTC. Equal hours allow work all day. A zero cache limit disables reuse.", Type::Small, Ink::Dim))
        .push(button(kit, form, "Save library settings", Action::SaveSettings)
            .disabled(form.busy() || !form.unsaved()).lead())
}

fn file<'a>(kit: &Kit, desk: &'a Window, mut body: Body<'a>) -> Body<'a> {
    let form = &desk.console.review.markers;
    let audition = desk.may(&Do::MarkerReview(Action::Audition(Field::Finish)));
    let Some(review) = &form.review else {
        if !form.busy() {
            body = body
                .push(prose(
                    kit,
                    form.inspection_help(),
                    Type::Small,
                    Ink::Soft,
                ))
                .push(controls(kit, form));
        }
        return body;
    };
    if review.changed_cut {
        body = body.push(prose(kit, "The file changed. Check this cut before using earlier edits or sidecar times.", Type::Body, Ink::Attention));
    }
    if let Some(edge) = form.edge().filter(|_| audition) {
        body = body
            .push(bar(kit, edge.title()))
            .push(prose(kit, edge.span(), Type::Body, Ink::Soft))
            .push(prose(kit, edge.instructions(), Type::Small, Ink::Dim));
        let back = if edge.editable() {
            "Back to editing"
        } else {
            "Back to reports"
        };
        let mut controls =
            row![button(kit, form, back, Action::Cancel)].spacing(kit.px(8.0));
        if cfg!(feature = "mpv") && edge.wav().is_some() {
            controls = controls
                .push(button(kit, form, "Play audio", Action::Listen).lead())
                .push(button(kit, form, "Stop", Action::StopListening));
        } else {
            body = body.push(
                label(kit, "Audio unavailable for this sample.").ink(Ink::Dim),
            );
        }
        #[cfg(feature = "mpv")]
        if desk.audition.as_ref().is_some_and(|a| a.failed()) {
            body = body.push(
                label(kit, "This device could not play the sample.")
                    .ink(Ink::Attention),
            );
        }
        let mut strip = Row::new().spacing(kit.px(10.0));
        for (i, frame) in edge.frames.iter().enumerate() {
            let size = iced::Size::new(kit.px(192.0), kit.px(108.0));
            let image = artwork(
                kit,
                desk.frames.get(i).cloned(),
                "Frame unavailable",
                size,
            );
            let at: Element<'a, Do> = if edge.editable() {
                action(kit, time(frame.at_ms))
                    .width(Length::Fill)
                    .id(format!("markers:frame:{i}"))
                    .on_press(Do::MarkerReview(Action::UseFrame(i)))
                    .into()
            } else {
                label(kit, time(frame.at_ms))
                    .size(Type::Small)
                    .fill()
                    .into()
            };
            strip = strip.push(
                column![image, at].width(size.width).spacing(kit.px(3.0)),
            );
        }
        return body.push(controls.wrap()).push(strip.wrap());
    }
    if let Some(preview) = form.preview() {
        if let Some(map) = form.preview_map() {
            body = body.push(bar(kit, "Markers to save"));
            for segment in &map.segments {
                body = body.push(prose(
                    kit,
                    segment_label(segment),
                    Type::Body,
                    Ink::Text,
                ));
            }
            if let Some(t) = map.finish_at_ms {
                body = body
                    .push(label(kit, format!("Reviewed finish · {}", time(t))));
            }
        }
        body = body.push(bar(kit, "Playback preview"));
        for line in playback_lines(preview) {
            body = body.push(prose(kit, line, Type::Body, Ink::Text));
        }
        if form.draft.rows.is_empty() {
            body = body.push(prose(kit, "Saving an empty list hides all inherited markers for this file.", Type::Body, Ink::Attention));
        }
        if !review.reports.is_empty() {
            body = body.push(prose(
                kit,
                "Saving clears all timing reports for this file.",
                Type::Small,
                Ink::Attention,
            ));
        }
        return body.push(
            row![
                button(kit, form, "Back to editing", Action::Cancel),
                button(kit, form, "Save for this file", Action::Save)
                    .lead()
                    .id("markers:save"),
            ]
            .spacing(kit.px(8.0))
            .wrap(),
        );
    }
    body = body.push(controls(kit, form));
    if let Some(title) = form.report_title() {
        body = body.push(bar(kit, title));
        for (i, report) in review.reports.iter().enumerate() {
            let (issue, times) = describe_report(report);
            let details = column![
                label(kit, issue).strong().ink(Ink::Attention).fill(),
                prose(kit, times, Type::Small, Ink::Soft),
            ]
            .spacing(kit.px(4.0))
            .width(Length::Fill);
            let checks = audition.then(|| {
                row![
                    button(
                        kit,
                        form,
                        "Check skip start",
                        Action::Audition(Field::ReportStart(i))
                    )
                    .quiet()
                    .id(format!("markers:report:start:{i}")),
                    button(
                        kit,
                        form,
                        "Check landing",
                        Action::Audition(Field::ReportTarget(i))
                    )
                    .quiet()
                    .id(format!("markers:report:target:{i}")),
                ]
                .spacing(kit.px(6.0))
                .wrap()
            });
            body = body.push(column![details, checks].spacing(kit.px(4.0)));
        }
        body = body
            .push(prose(kit, form.report_help(), Type::Small, Ink::Soft))
            .push(
                button(kit, form, "Dismiss reports", Action::DismissReports)
                    .id("markers:dismiss")
                    .disabled(!form.can_dismiss_reports()),
            );
    }
    body = body.push(bar(kit, "Current playback"));
    for line in playback_lines(&review.playback) {
        body = body.push(prose(kit, line, Type::Small, Ink::Soft));
    }
    if let Some(opening) = form.reference() {
        body = body
            .push(prose(
                kit,
                format!(
                    "{} · Matching requires completed analysis for this file.",
                    segment_label(&opening)
                ),
                Type::Small,
                Ink::Dim,
            ))
            .push(button(
                kit,
                form,
                "Approve as series opening",
                Action::Approve,
            ));
    }
    if !review.suggestions.is_empty() {
        body = body.push(bar(kit, "Suggestions"));
        for (i, suggestion) in review.suggestions.iter().enumerate() {
            let details = column![
                label(kit, segment_label(&suggestion.segment))
                    .strong()
                    .fill(),
                prose(
                    kit,
                    describe_suggestion(suggestion),
                    Type::Small,
                    Ink::Dim
                )
            ]
            .width(Length::Fill);
            body = body.push(
                row![
                    details,
                    button(kit, form, "Add to draft", Action::Suggestion(i))
                ]
                .align_y(Alignment::Center)
                .spacing(kit.px(8.0)),
            );
        }
    }
    if review.saved.is_some() && !review.chapters.is_empty() {
        body = body.push(bar(kit, "Inherited markers"));
        for (i, segment) in review.chapters.iter().enumerate() {
            body = body.push(
                row![
                    label(kit, segment_label(segment)).fill(),
                    button(kit, form, "Add to draft", Action::Chapter(i)),
                ]
                .align_y(Alignment::Center),
            );
        }
    }
    body = body.push(bar(kit, "Markers for this cut").note(time(review.duration_ms)))
        .push(prose(kit, "Check both edges of every interval. Saving replaces all inherited markers. Use 1:25 or 1:02:03.450.", Type::Small, Ink::Soft));
    for (i, row) in form.draft.rows.iter().enumerate() {
        let kind = choice(kit, KINDS, Some(&row.kind), move |k| {
            Do::MarkerReview(Action::ChangeKind(i, k))
        })
        .id(format!("markers:kind:{i}"))
        .disabled(form.busy())
        .width(kit.px(150.0));
        let kind = column![
            label(kit, format!("Segment {}", i + 1))
                .size(Type::Small)
                .ink(Ink::Dim),
            kind
        ]
        .spacing(kit.px(4.0));
        let tools = row![
            button(kit, form, "Split", Action::Split(i)).quiet(),
            button(kit, form, "Remove", Action::Remove(i)).quiet(),
        ];
        body = body.push(
            row![
                kind,
                input(
                    kit,
                    form,
                    Field::Start(i),
                    &row.start,
                    "Start",
                    "0:00",
                    audition
                ),
                input(
                    kit,
                    form,
                    Field::End(i),
                    &row.end,
                    "End",
                    "0:00",
                    audition
                ),
                tools,
            ]
            .align_y(Alignment::Start)
            .spacing(kit.px(8.0))
            .wrap(),
        );
    }
    let add = row![
        button(kit, form, "Add segment", Action::Add(SegmentKind::Opening)),
        button(kit, form, "Add scene", Action::Add(SegmentKind::ExtraScene)),
        button(kit, form, "Clear list", Action::Clear).quiet(),
    ]
    .spacing(kit.px(6.0))
    .wrap();
    let mut actions = Row::new().spacing(kit.px(6.0)).push(
        button(kit, form, "Preview", Action::Preview)
            .lead()
            .id("markers:preview"),
    );
    if review.can_undo {
        actions =
            actions.push(button(kit, form, "Undo saved edit", Action::Undo));
    }
    if review.saved.is_some() {
        actions =
            actions.push(button(kit, form, "Restore inherited", Action::Reset));
    }
    body.push(add)
        .push(input(kit, form, Field::Finish, &form.draft.finish, "Finish at", "Automatic", audition))
        .push(prose(kit, "Set a finish time only after checking the entire remainder for scenes. Leave blank for the server rule.", Type::Small, Ink::Dim))
        .push(actions.wrap())
}
