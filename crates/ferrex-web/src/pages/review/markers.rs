//! Browser rendering of the shared marker editor and maintenance controls.
mod audio;
use super::Parts;
use crate::seam::{Seam, list};
const LIST: Seam = list("playback-markers.list");
use crate::{
    bench::Bench,
    controls::{self, action, bar, choice, footer, switch},
};
use audio::Soundtrack;
use dioxus::prelude::*;
use ferrex_console::{
    desk::Message,
    review::markers::{
        Action, Editor, Field, KINDS, ScanMarkers, SegmentKind,
        describe_report, describe_suggestion, playback_lines, segment_label,
        time,
    },
};
use uuid::Uuid;

fn button(bench: Bench, title: &str, event: Action) -> Element {
    action(title)
        .off(bench.desk.read().console.review.markers.busy())
        .on_press(Message::MarkerReview(event))
        .view(bench)
}

pub(super) fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let form = &desk.console.review.markers;
    let key = form.library();
    let selected = key.map(|id| id.to_string()).unwrap_or_default();
    let names = desk
        .marker_libraries()
        .map(|lib| (lib.id.to_string(), lib.name.clone()));
    let picker = choice("Marker library", names, &selected, false, move |s| {
        if let Ok(id) = Uuid::parse_str(&s) {
            bench.act(Message::MarkerReview(Action::Open(id)));
        }
    });
    let mut links = vec![
        action("Library overview")
            .off(form.busy())
            .on_press(Message::MarkerReview(Action::Overview)),
    ];
    if form.can_filter_failures() {
        links.push(filter(form));
    }
    let back = footer(bench, links);
    let query = controls::Field {
        id: "marker-query".into(),
        name: "Find a file".into(),
        text: form.query.clone(),
        locked: form.busy(),
        placeholder: "File name".into(),
        ..Default::default()
    }
    .view(
        move |value| bench.act(Message::MarkerReview(Action::Query(value))),
        Some(Box::new(move || {
            bench.act(Message::MarkerReview(Action::Find))
        })),
        None,
    );
    let files = form.page.iter().flat_map(|page| &page.files).map(|item| {
        let id = item.file_id;
        let selected = form.selected.as_ref().is_some_and(|f| f.file_id == id);
        let summary = form.file_label(item);
        rsx! {
            div { key: "{id}", class:"file", class: if selected { "selected" },
                button { r#type:"button", disabled:form.busy(), "aria-pressed":"{selected}",
                    onclick: move |_| bench.act(Message::MarkerReview(Action::Select(id))),
                    span { class: "words",
                        b { "{item.name}" }
                        span { class: if item.failed || item.reported { "warn" } else { "dim" }, "{summary}" }
                    }
                }
            }
        }
    });
    let list = rsx! {
        {back}
        div { class: "filters", {picker} }
        div { class: "filters", {query} {button(bench, "Find", Action::Find)} }
        div { class: "scroll",
            {files}
            if form.page.as_ref().is_some_and(|p| p.files.is_empty()) {
                p { class: "summary dim", if form.failed_only() {"No matching failures"} else {"No matching files"} }
            }
            if form.page.as_ref().is_some_and(|p| p.next.is_some()) {
                {button(bench, "Next page", Action::Next)}
            }
        }
    };
    let status = if form.busy() {
        "Asking the server"
    } else if form.unsaved() {
        "Unsaved changes"
    } else {
        ""
    };
    let refresh = button(bench, "Refresh", Action::Refresh);
    let head = bar("Playback markers", status, vec![refresh]);
    let content = if let Some((prompt, word)) = form.confirmation() {
        let confirm = action(word)
            .lead()
            .on_press(Message::MarkerReview(form.confirmation_action()))
            .view(bench);
        rsx! {
            section { class: "marker-section", role: "group", "aria-label":"Confirm change",
                p { "{prompt}" }
                div { class:"marker-actions", {button(bench, "Go back", Action::Cancel)} {confirm} }
            }
        }
    } else if let Some(file) = &form.selected {
        let summary = form.file_label(file);
        rsx! {
            section { class:"marker-section",
                h3 { "{file.name}" }
                p { class:"dim", "{summary}" }
            }
            if form.edge().is_none() && form.preview().is_none() {{scan_status(bench,form)}}
            {file_editor(bench, form)}
        }
    } else if form.page.is_some() {
        settings(bench, form)
    } else {
        rsx! {}
    };
    Parts::new(rsx! {
        {head}
        div { class:"scroll marker-review",
            if let Some(message) = &form.notice {
                p { class:"summary", role:"status", "{message}" }
            }
            {content}
        }
    })
    .list(LIST, list)
}

fn input(
    bench: Bench,
    key: Field,
    label: &str,
    text: &str,
    placeholder: &str,
) -> Element {
    let id = format!("marker-{key:?}");
    let sample = match key {
        Field::Start(_) => Some("Check start"),
        Field::End(_) => Some("Check end"),
        Field::Finish => Some("Check finish"),
        _ => None,
    }
    .map(|word| {
        action(word)
            .quiet()
            .off(
                text.trim().is_empty()
                    || bench.desk.read().console.review.markers.busy(),
            )
            .on_press(Message::MarkerReview(Action::Audition(key)))
            .view(bench)
    });
    let field = controls::Field {
        id: id.clone(),
        name: label.into(),
        text: text.into(),
        placeholder: placeholder.into(),
        locked: bench.desk.read().console.review.markers.busy(),
        numeric: matches!(key, Field::From | Field::Until | Field::Cache),
        ..Default::default()
    }
    .view(
        move |s| bench.act(Message::MarkerReview(Action::Type(key, s))),
        None,
        None,
    );
    rsx! { div { class:"marker-time",
        label { class:"dim", r#for: "{id}", "{label}" }
        {field}
        {sample}
    } }
}

fn scans(bench: Bench, form: &Editor) -> Element {
    let titles = if form.selected.is_none() {
        [
            "Check library chapters",
            "Analyze library",
            "Cancel library scans",
        ]
    } else {
        ["Check chapters", "Analyze file", "Cancel file scan"]
    };
    rsx! {
        div { class:"marker-actions",
            {button(bench, titles[0], Action::Scan(ScanMarkers::Chapters))}
            {button(bench, titles[1], Action::Scan(ScanMarkers::Analyze))}
            {button(bench, titles[2], Action::Scan(ScanMarkers::Cancel))}
        }
        if let Some(summary) = form.season_summary() {
            p { class:"dim", "{summary}" }
            div { class:"marker-actions",
                {button(bench, "Analyze season", Action::Season(ScanMarkers::Analyze))}
                {button(bench, "Cancel season scans", Action::Season(ScanMarkers::Cancel))}
            }
        }
    }
}

fn filter(form: &Editor) -> controls::Action {
    action(if form.failed_only() {
        "Show all files"
    } else {
        "Show failed"
    })
    .off(form.busy())
    .on_press(Message::MarkerReview(Action::Failures(!form.failed_only())))
}

fn scan_status(bench: Bench, form: &Editor) -> Element {
    let Some(status) = form.scan_status() else {
        return rsx! {};
    };
    let meter=status.meter().map(|(done,total,fraction)|{
        rsx!{
            div { class:"marker-progress",
                progress { value:"{done}", max:"{total}", "aria-label":"Files processed", "aria-valuetext":"{fraction}" }
                b { "{fraction}" }
            }
        }
    });
    let enabled = !form.busy() && !form.unsaved();
    let toggle = action(if status.paused {
        "Resume scans"
    } else {
        "Pause scans"
    })
    .off(!enabled)
    .on_press(Message::MarkerReview(Action::Pause(!status.paused)));
    let toggle = if status.paused { toggle.lead() } else { toggle };
    let retry = action("Retry failed")
        .off(!enabled)
        .on_press(Message::MarkerReview(Action::RetryFailed));
    rsx! {
        section { class:"marker-section marker-status", "aria-label":"Scan progress",
            div { class:"marker-state",
                h3 { role:"status", class:if status.warning || status.paused {"warn"}, "{status.title}" }
                if !status.updated.is_empty() {span {class:"dim","{status.updated}"}}
            }
            {meter}
            if !status.detail.is_empty(){p { "{status.detail}" }}
            if !status.counts.is_empty(){p {class:"marker-tally","{status.counts}"}}
            if let Some(working)=status.working {p {class:"live","{working}"}}
            if let Some(issue)=status.issue {p {class:"warn","{issue}"}}
            for line in status.recent {p {class:"dim","{line}"}}
            if form.selected.is_none() && status.can_pause {
                div {class:"marker-actions",
                    {toggle.view(bench)}
                    if status.can_retry {{retry.view(bench)}}
                }
            }
        }
    }
}

fn settings(bench: Bench, form: &Editor) -> Element {
    let flags = form.flags().map(|(flag, word, on)| {
        let control = switch(word, on, form.busy(), move |value| {
            bench.act(Message::MarkerReview(Action::Toggle(flag, value)));
        });
        rsx! { div { class:"marker-flag", span { "{word}" } {control} } }
    });
    let schedule = form
        .schedule()
        .into_iter()
        .map(|(key, label, value)| input(bench, key, label, value, ""));
    let save = action("Save library settings")
        .lead()
        .off(!form.unsaved() || form.busy())
        .on_press(Message::MarkerReview(Action::SaveSettings))
        .view(bench);
    let counts = form.coverage().into_iter().map(|(title, value)| {
        rsx! {
            div { dt { class:"dim", "{title}" } dd { "{value}" } }
        }
    });
    rsx! {
        {scan_status(bench,form)}
        section { class:"marker-section",
            h3 { "Library scans" }
            p { class:"dim", "Check named chapters and sidecars first. Analysis also examines sound and pictures. Both cover the whole library, including files outside your search." }
            {scans(bench, form)}
        }
        section { class:"marker-section",
            h3 { "Library coverage" }
            p { class:"dim", "Latest results for all files. A successful scan can find no markers." }
            dl { class:"marker-counts", {counts} }
        }
        section { class:"marker-section",
            h3 { "Library settings" }
            {flags}
            div { class:"marker-actions", {schedule} }
            p { class:"dim", "Hours apply to all scans, including manual requests. Use 0–23 UTC. Equal hours allow work all day. A zero cache disables feature reuse." }
            div { class:"marker-actions", {save} }
        }
    }
}

fn file_editor(bench: Bench, form: &Editor) -> Element {
    let Some(review) = &form.review else {
        return rsx! {
            if !form.busy() {
                section { class:"marker-section",
                    p { {form.inspection_help()} }
                    {scans(bench, form)}
                }
            }
        };
    };
    if let Some(edge) = form.edge().filter(|_| {
        bench
            .desk
            .read()
            .may(&Message::MarkerReview(Action::Listen))
    }) {
        let title = edge.title();
        let span = edge.span();
        let instructions = edge.instructions();
        let back = if edge.editable() {
            "Back to editing"
        } else {
            "Back to reports"
        };
        let images = edge.frames.iter().enumerate().map(|(i, image)| {
            let stamp = time(image.at_ms);
            let src = image.image_data();
            if !edge.editable() {
                return rsx! {
                    div { class:"marker-frame", key:"{i}",
                        img { src:"{src}", width:"192", height:"108", alt:"Frame at {stamp}" }
                        span { "{stamp}" }
                    }
                };
            }
            rsx! {
                button { class:"marker-frame", key:"{i}", r#type:"button",
                    "aria-label":"Set time to {stamp}", onclick:move |_| {
                        bench.act(Message::MarkerReview(Action::UseFrame(i)))
                    },
                    img { src:"{src}", width:"192", height:"108", alt:"" }
                    span { "{stamp}" }
                }
            }
        });
        return rsx! {
            section { class:"marker-section",
                h3 { "{title}" }
                p { "{span}" }
                p { class:"dim", "{instructions}" }
                div { class:"marker-actions",
                    {button(bench, back, Action::Cancel)}
                    if edge.wav().is_some() { Soundtrack { bench } }
                    else { span { class:"dim", "Audio unavailable for this sample." } }
                }
                div { class:"marker-filmstrip", {images} }
            }
        };
    }
    if let Some(preview) = form.preview() {
        let markers = form
            .preview_map()
            .into_iter()
            .flat_map(|map| &map.segments)
            .map(segment_label);
        let finish = form
            .preview_map()
            .and_then(|map| map.finish_at_ms)
            .map(time);
        let save = action("Save for this file")
            .id("markers-save")
            .lead()
            .off(form.busy())
            .on_press(Message::MarkerReview(Action::Save))
            .view(bench);
        return rsx! {
            section { class:"marker-section",
                h3 { "Markers to save" }
                for mark in markers { p { "{mark}" } }
                if let Some(stamp) = finish { p { "Reviewed finish · {stamp}" } }
                h3 { "Playback preview" }
                for line in playback_lines(preview) { p { "{line}" } }
                if form.draft.rows.is_empty() {
                    p { class:"warn", "Saving an empty list hides all inherited markers for this file." }
                }
                if !review.reports.is_empty() {
                    p { class:"warn", "Saving clears all timing reports for this file." }
                }
                div { class:"marker-actions",
                    {button(bench, "Back to editing", Action::Cancel)}
                    {save}
                }
            }
        };
    }
    let reports = form.report_title().map(|title| {
        let can_check = bench.desk.read().may(&Message::MarkerReview(Action::Listen));
        let rows = review.reports.iter().enumerate().map(|(i, report)| {
            let (issue, times) = describe_report(report);
            rsx! {
                div { class:"marker-evidence", key:"{i}", role:"group", "aria-label":"{issue} · {times}",
                    div {
                        b { class:"warn", "{issue}" }
                        p { class:"dim", "{times}" }
                    }
                    if can_check {
                        div { class:"marker-actions",
                            {button(bench, "Check skip start", Action::Audition(Field::ReportStart(i)))}
                            {button(bench, "Check landing", Action::Audition(Field::ReportTarget(i)))}
                        }
                    }
                }
            }
        });
        let help = form.report_help();
        let dismiss = action("Dismiss reports")
            .id("markers-dismiss")
            .off(!form.can_dismiss_reports())
            .on_press(Message::MarkerReview(Action::DismissReports))
            .view(bench);
        rsx! {
            section { class:"marker-section", "aria-label":"Timing reports",
                h3 { "{title}" }
                {rows}
                p { class:"dim", "{help}" }
                div { class:"marker-actions", {dismiss} }
            }
        }
    });
    let suggestions = review.suggestions.iter().enumerate().map(|(i, s)| {
        let label = segment_label(&s.segment);
        let detail = describe_suggestion(s);
        rsx! {
            div { class:"marker-evidence",
                div { b { "{label}" } p { class:"dim", "{detail}" } }
                {button(bench, "Add to draft", Action::Suggestion(i))}
            }
        }
    });
    let inherited = review.chapters.iter().enumerate().map(|(i, segment)| {
        let label = segment_label(segment);
        rsx! {
            div { class:"marker-evidence",
                span { "{label}" }
                {button(bench, "Add to draft", Action::Chapter(i))}
            }
        }
    });
    let rows = form.draft.rows.iter().enumerate().map(|(i, row)| {
        let options = KINDS.into_iter().enumerate().map(|(n, (_, label))| (n.to_string(), label.to_owned()));
        let current = KINDS.iter().position(|(k, _)| *k == row.kind).unwrap_or_default().to_string();
        let label = format!("Segment {}", i + 1);
        let kind = choice(&label, options, &current, form.busy(), move |value| {
            if let Some((kind, _)) = value.parse::<usize>().ok().and_then(|index| KINDS.get(index)) {
                bench.act(Message::MarkerReview(Action::ChangeKind(i, *kind)));
            }
        });
        let start = input(bench, Field::Start(i), "Start", &row.start, "0:00");
        let end = input(bench, Field::End(i), "End", &row.end, "0:00");
        rsx! {
            div { class:"marker-row", key:"{i}", role:"group", "aria-label":"{label}",
                div { class:"marker-time", span { class:"dim", "{label}" } {kind} }
                {start} {end}
                div { class:"marker-actions",
                    {button(bench, "Split", Action::Split(i))}
                    {button(bench, "Remove", Action::Remove(i))}
                }
            }
        }
    });
    let finish = input(
        bench,
        Field::Finish,
        "Finish at",
        &form.draft.finish,
        "Automatic",
    );
    let preview = action("Preview")
        .lead()
        .id("markers-preview")
        .off(form.busy())
        .on_press(Message::MarkerReview(Action::Preview))
        .view(bench);
    let duration = time(review.duration_ms);
    let reference = form.reference().map(|s| segment_label(&s));
    rsx! {
        section { class:"marker-section",
            if review.changed_cut { p { class:"warn", "The file changed. Check this cut before using earlier edits or sidecar times." } }
            {scans(bench, form)}
        }
        {reports}
        section { class:"marker-section",
            h3 { "Current playback" }
            for line in playback_lines(&review.playback) { p { class:"dim", "{line}" } }
            if let Some(opening) = reference {
                p { "{opening} · Matching requires completed analysis for this file." }
                div { class:"marker-actions", {button(bench, "Approve as series opening", Action::Approve)} }
            }
        }
        if !review.suggestions.is_empty() {
            section { class:"marker-section", h3 { "Suggestions" } {suggestions} }
        }
        if review.saved.is_some() && !review.chapters.is_empty() {
            section { class:"marker-section", h3 { "Inherited markers" } {inherited} }
        }
        section { class:"marker-section",
            h3 { "Markers for this cut · {duration}" }
            p { class:"dim", "Check both edges of every interval. Saving replaces all inherited markers. Use 1:25 or 1:02:03.450." }
            {rows}
            div { class:"marker-actions",
                {button(bench, "Add segment", Action::Add(SegmentKind::Opening))}
                {button(bench, "Add scene", Action::Add(SegmentKind::ExtraScene))}
                {button(bench, "Clear list", Action::Clear)}
            }
            {finish}
            p { class:"dim", "Set a finish time only after checking the entire remainder for scenes. Leave blank for the server rule." }
            div { class:"marker-actions",
                {preview}
                if review.can_undo { {button(bench, "Undo saved edit", Action::Undo)} }
                if review.saved.is_some() { {button(bench, "Restore inherited", Action::Reset)} }
            }
        }
    }
}
