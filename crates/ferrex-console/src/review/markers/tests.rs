use super::*;
use crate::{access::Access, ask::Method};
use ferrex_model::playback::cues::CUES_VERSION;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn file() -> MarkerReview {
    MarkerReview {
        file_id: id(2),
        revision: id(3),
        duration_ms: 7_200_000,
        reports: vec![],
        chapters: vec![Segment {
            kind: SegmentKind::Credits,
            start_ms: 6_600_000,
            end_ms: 7_200_000,
        }],
        suggestions: vec![Suggestion {
            segment: Segment {
                kind: SegmentKind::ExtraScene,
                start_ms: 7_165_000,
                end_ms: 7_185_000,
            },
            evidence: Evidence::Interruption,
            safe: None,
            theme_id: None,
            video: 0,
            audio: Some(1),
        }],
        saved: None,
        can_undo: false,
        changed_cut: false,
        playback: PlaybackCues {
            version: CUES_VERSION,
            file_id: id(2),
            session: None,
            revision: id(3),
            duration_ms: 7_200_000,
            first_credits_ms: Some(6_600_000),
            finish_at_ms: None,
            last_position_ms: None,
            scene_hint: false,
            offers: vec![],
            scenes: vec![],
        },
    }
}

fn library() -> MarkerLibrary {
    MarkerLibrary {
        status: None,
        checked: 45,
        analyzed: 20,
        library_id: id(1),
        policy: MarkerPolicy::default(),
        files: vec![MarkerFile {
            file_id: id(2),
            analyzed: true,
            season: None,
            name: "A film".into(),
            reported: false,
            revision: Some(id(3)),
            duration_ms: Some(7_200_000),
            chapters: 1,
            recognized: 1,
            suggestions: 1,
            queued: false,
            failed: false,
            edited: false,
        }],
        next: Some(id(4)),
        total: 100,
        reported: 0,
        with_chapters: 30,
        recognized: 23,
        with_suggestions: 17,
        queued: 4,
        failed: 2,
        cache_bytes: 4096,
        estimated_read_bytes: 1 << 30,
    }
}

fn open() -> Editor {
    let mut editor = Editor::default();
    let request = editor.open(id(1), true).remove(0);
    assert_eq!(request.method, Method::Get);
    assert_eq!(
        request.path,
        format!("/api/v1/admin/playback-markers/libraries/{}", id(1))
    );
    editor.hear_library(editor.serial, Ok(library()));
    editor
}

fn selected() -> Editor {
    let mut editor = open();
    let request = editor.act(Action::Select(id(2))).remove(0);
    assert_eq!(
        request.path,
        format!("/api/v1/admin/playback-markers/files/{}", id(2))
    );
    editor.hear_file(editor.serial, Ok(file()));
    editor
}

fn refresh(editor: &mut Editor) {
    editor.act(Action::Refresh);
    let next = editor.hear_library(editor.serial, Ok(library()));
    assert!(matches!(next[0].ask, Ask::Review(_, About::MarkerFile)));
}

fn edit(request: &Request) -> EditMarkers {
    assert_eq!(request.method, Method::Post);
    serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
}

#[test]
fn preview_is_bound_to_the_exact_cut_fields_and_revision() {
    let mut editor = selected();
    assert!(editor.act(Action::Save).is_empty());
    editor.act(Action::Suggestion(0));
    assert_eq!(editor.draft.rows.len(), 3);
    editor.act(Action::Type(Field::Finish, "1:59:45".into()));
    let preview = edit(&editor.act(Action::Preview).remove(0));
    let MarkerChange::Preview { map } = preview.change else {
        panic!()
    };
    assert_eq!(map.finish_at_ms, Some(7_185_000));
    assert_eq!(map.segments[0].end_ms, 7_165_000);
    assert_eq!(map.segments[2].start_ms, 7_185_000);
    editor.hear_file(editor.serial, Ok(file()));
    assert!(editor.preview().is_some());
    editor.act(Action::Type(Field::Finish, "".into()));
    assert!(editor.act(Action::Save).is_empty());
    editor.act(Action::Preview);
    let mut changed = file();
    changed.revision = id(5);
    editor.hear_file(editor.serial, Ok(changed));
    assert!(editor.preview().is_none());
    editor.act(Action::Clear);
    editor.act(Action::Preview);
    editor.hear_file(editor.serial, Ok(file()));
    let saved = edit(&editor.act(Action::Save).remove(0));
    assert_eq!(saved.revision, id(3));
    assert_eq!(
        saved.change,
        MarkerChange::Save {
            map: MarkerMap::default()
        }
    );
    assert!(editor.act(Action::Save).is_empty());
}

#[test]
fn crossing_ranges_excess_precision_and_an_unverified_ending_stay_local() {
    let mut editor = selected();
    editor.act(Action::Type(Field::Finish, "1:49:59".into()));
    assert!(editor.act(Action::Preview).is_empty());
    editor.act(Action::Type(Field::Finish, "".into()));
    editor.act(Action::Type(Field::Start(0), "1:50:00.0001".into()));
    assert!(editor.act(Action::Preview).is_empty());
    editor.act(Action::Type(Field::Start(0), "1:50:00".into()));
    editor.act(Action::Split(0));
    assert_eq!(editor.draft.rows[0].end, "1:55:00");
    editor.act(Action::Type(Field::Start(1), "1:54:59.990".into()));
    assert!(editor.act(Action::Preview).is_empty());
    editor.act(Action::Type(Field::Start(1), "1:55:00.001".into()));
    assert_eq!(
        editor.draft.read(7_200_000).unwrap().segments[1].start_ms,
        6_900_001
    );
}

fn season_editor() -> Editor {
    let page = crate::sample::marker_series();
    let file = page.files[0].file_id;
    let mut editor = Editor::default();
    editor.open(page.library_id, true);
    editor.hear_library(editor.serial, Ok(page));
    assert!(editor.act(Action::Select(file)).is_empty());
    editor
}

#[test]
fn season_maintenance_confirms_the_whole_season_on_a_filtered_page() {
    for mode in [ScanMarkers::Analyze, ScanMarkers::Cancel] {
        let mut editor = season_editor();
        let page = crate::sample::marker_series();
        let file = &page.files[0];
        let season = file.season.unwrap();
        editor.current.query = "S02E03".into();
        editor.current.after = Some(id(9));
        assert!(editor.act(Action::Season(mode)).is_empty());
        let (prompt, _) = editor.confirmation().unwrap();
        for word in [
            "season 2",
            &file.name,
            "12 files",
            "outside your search",
            "4.0 GB",
        ] {
            assert!(prompt.contains(word), "{prompt}");
        }
        let confirm = editor.confirmation_action();
        let request = editor.act(confirm.clone()).remove(0);
        assert_eq!(request.method, Method::Post);
        assert_eq!(
            request.path,
            format!(
                "/api/v1/admin/playback-markers/libraries/{}?q=S02E03&after={}",
                page.library_id,
                id(9),
            )
        );
        assert_eq!(
            serde_json::from_str::<MarkerMaintenance>(&request.body.unwrap())
                .unwrap(),
            MarkerMaintenance::Season {
                file_id: file.file_id,
                series_id: season.series_id,
                number: season.number,
                mode,
            }
        );
        assert!(editor.act(confirm.clone()).is_empty());
        assert!(editor.hear_library(editor.serial, Ok(page)).is_empty());
        assert!(editor.notice.as_deref().unwrap().starts_with("Season"));
        assert!(editor.act(confirm).is_empty());
    }
}

#[test]
fn season_confirmation_cannot_transfer_to_a_new_prompt_file_or_cost() {
    let mut editor = season_editor();
    editor.act(Action::Season(ScanMarkers::Analyze));
    let start = editor.confirmation_action();
    editor.act(Action::Cancel);
    editor.act(Action::Season(ScanMarkers::Cancel));
    assert!(editor.act(start).is_empty());
    assert_eq!(editor.confirmation().unwrap().1, "Confirm cancellation");
    let cancel = editor.confirmation_action();
    editor.act(Action::Overview);
    editor.act(Action::Scan(ScanMarkers::Analyze));
    assert!(editor.act(cancel).is_empty());
    assert_eq!(editor.confirmation().unwrap().1, "Analyze library");

    for change in 0..5 {
        let mut editor = season_editor();
        editor.act(Action::Season(ScanMarkers::Analyze));
        let confirm = editor.confirmation_action();
        let file = editor.selected.as_mut().unwrap();
        let season = file.season.as_mut().unwrap();
        match change {
            0 => season.files += 1,
            1 => season.estimated_read_bytes += 1,
            2 => season.number += 1,
            3 => season.series_id = id(999),
            _ => file.file_id = id(998),
        }
        editor.page.as_mut().unwrap().files[0] = file.clone();
        assert!(editor.act(confirm).is_empty());
        assert!(editor.confirmation().is_none());
        assert!(!editor.busy());
    }
}

#[test]
fn season_scope_requires_a_current_episode_and_a_fresh_page_after_conflict() {
    let mut film = selected();
    assert!(film.season_summary().is_none());
    assert!(film.act(Action::Season(ScanMarkers::Analyze)).is_empty());
    assert!(film.confirmation().is_none());
    let mut editor = season_editor();
    assert!(editor.act(Action::Season(ScanMarkers::Chapters)).is_empty());
    assert!(editor.confirmation().is_none());
    editor.act(Action::Season(ScanMarkers::Analyze));
    assert!(editor.act(Action::Confirm).is_empty());
    editor.act(Action::Season(ScanMarkers::Analyze));
    assert_eq!(editor.act(editor.confirmation_action()).len(), 1);
    editor.hear_library(
        editor.serial,
        Err(Trouble {
            status: Some(409),
            message: "Episode moved".into(),
            body: String::new(),
        }),
    );
    assert!(editor.notice.as_deref().unwrap().contains("Refresh"));
    let id = editor.selected.as_ref().unwrap().file_id;
    editor.act(Action::Select(id));
    assert!(editor.season_summary().is_none());
    editor.act(Action::Refresh);
    editor.hear_library(editor.serial, Ok(crate::sample::marker_series()));
    assert!(editor.season_summary().is_some());
}

#[test]
fn maintenance_distinguishes_library_scope_file_scope_and_cost() {
    let mut editor = open();
    editor.act(Action::Type(Field::Cache, "16385".into()));
    assert!(editor.act(Action::SaveSettings).is_empty());
    editor.act(Action::Type(Field::Cache, "0".into()));
    editor.act(Action::Type(Field::From, "22".into()));
    editor.act(Action::Type(Field::Until, "3".into()));
    editor.act(Action::Toggle(Flag::Analyze, true));
    let request = editor.act(Action::SaveSettings).remove(0);
    let body = request.body.unwrap();
    let settings: MarkerMaintenance = serde_json::from_str(&body).unwrap();
    let MarkerMaintenance::Settings { policy } = settings else {
        panic!()
    };
    assert_eq!(
        (policy.from_hour, policy.until_hour, policy.cache_mib),
        (22, 3, 0)
    );
    assert!(policy.analyze);
    editor.hear_library(editor.serial, Ok(library()));
    assert!(editor.act(Action::Scan(ScanMarkers::Analyze)).is_empty());
    let (prompt, _) = editor.confirmation().unwrap();
    assert!(prompt.contains("100 files") && prompt.contains("Estimated"));
    let request = editor.act(Action::Confirm).remove(0);
    assert_eq!(
        serde_json::from_str::<MarkerMaintenance>(&request.body.unwrap())
            .unwrap(),
        MarkerMaintenance::Scan {
            file_id: None,
            mode: ScanMarkers::Analyze
        }
    );
    let mut editor = selected();
    let request = editor.act(Action::Scan(ScanMarkers::Chapters)).remove(0);
    assert_eq!(
        serde_json::from_str::<MarkerMaintenance>(&request.body.unwrap())
            .unwrap(),
        MarkerMaintenance::Scan {
            file_id: Some(id(2)),
            mode: ScanMarkers::Chapters
        }
    );
}

#[test]
fn a_late_reply_cannot_replace_another_library_and_search_is_encoded() {
    let mut editor = open();
    editor.act(Action::Query("a & b".into()));
    let request = editor.act(Action::Find).remove(0);
    assert!(request.path.ends_with("?q=a%20%26%20b"));
    editor.hear_library(editor.serial, Ok(library()));
    let next = editor.act(Action::Next).remove(0);
    assert!(next.path.ends_with(&format!("&after={}", id(4))));
    let serial = editor.serial;
    editor.open(id(10), false);
    editor.hear_library(serial, Ok(library()));
    assert!(editor.page.is_none() && editor.busy());
}

#[test]
fn refresh_and_scans_follow_the_visible_page_and_refresh_the_selected_status() {
    let mut console = crate::console::Console::new(Access::all());
    let editor = &mut console.review.markers;
    *editor = open();
    editor.act(Action::Query("a & b".into()));
    editor.act(Action::Find);
    editor.hear_library(editor.serial, Ok(library()));
    let next = editor.act(Action::Next).remove(0);
    assert!(
        next.path
            .ends_with(&format!("?q=a%20%26%20b&after={}", id(4)))
    );
    editor.hear_library(editor.serial, Ok(library()));
    editor.act(Action::Select(id(2)));
    editor.hear_file(editor.serial, Ok(file()));
    editor.act(Action::Query("still typing".into()));
    let scan = editor.act(Action::Scan(ScanMarkers::Analyze)).remove(0);
    assert_eq!(scan.method, Method::Post);
    assert_eq!(scan.path, next.path);
    let mut queued = library();
    queued.files[0].queued = true;
    assert!(editor.hear_library(editor.serial, Ok(queued)).is_empty());
    assert!(editor.selected.as_ref().unwrap().queued);
    assert_eq!(editor.query, "still typing");

    let request = editor.act(Action::Refresh).remove(0);
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.path, next.path);
    let mut done = library();
    done.files[0].suggestions = 0;
    done.files[0].recognized = 2;
    let body = serde_json::json!({"data": done}).to_string();
    let reads = console.answer(request.ask, Ok((200, body)));
    assert_eq!(reads.len(), 1);
    assert!(reads[0].path.ends_with(&format!("/files/{}", id(2))));
    let mut current = file();
    current.suggestions.clear();
    let body = serde_json::json!({"data": current}).to_string();
    assert!(
        console
            .answer(reads[0].ask.clone(), Ok((200, body)))
            .is_empty()
    );
    let editor = &mut console.review.markers;
    assert!(!editor.busy());
    let selected = editor.selected.as_ref().unwrap();
    assert!(!selected.queued && !selected.failed);
    assert_eq!((selected.recognized, selected.suggestions), (2, 0));
    assert_eq!(selected, &editor.page.as_ref().unwrap().files[0]);
    assert!(editor.review.as_ref().unwrap().suggestions.is_empty());
    editor.act(Action::Overview);
    assert_eq!(editor.act(Action::Refresh)[0].path, next.path);
}

#[test]
fn refresh_handles_unpublished_failures_and_lost_results_without_stale_reads() {
    let mut editor = selected();
    editor.act(Action::Refresh);
    let mut failed = library();
    failed.files[0].revision = None;
    failed.files[0].failed = true;
    assert!(editor.hear_library(editor.serial, Ok(failed)).is_empty());
    assert!(editor.review.is_none());
    assert!(editor.selected.as_ref().unwrap().failed);
    assert!(!editor.busy());
    editor.act(Action::Refresh);
    let mut gone = library();
    gone.files.clear();
    assert!(editor.hear_library(editor.serial, Ok(gone)).is_empty());
    assert!(editor.selected.is_none());
    assert!(editor.notice.is_some());
}

#[test]
fn maintenance_cannot_replace_a_draft_or_commit_a_failed_page_change() {
    let mut editor = open();
    editor.act(Action::Next);
    editor.hear_library(editor.serial, Err(Trouble::unreachable()));
    editor.act(Action::Select(id(2)));
    editor.hear_file(editor.serial, Ok(file()));
    editor.act(Action::Type(Field::Start(0), "1:51:00".into()));
    let scan = editor.act(Action::Scan(ScanMarkers::Cancel)).remove(0);
    assert!(!scan.path.contains("after="));
    let mut changed = library();
    changed.files[0].revision = Some(id(9));
    assert!(editor.hear_library(editor.serial, Ok(changed)).is_empty());
    assert!(editor.unsaved());
    assert_eq!(editor.draft.rows[0].start, "1:51:00");
    assert_eq!(editor.review.as_ref().unwrap().revision, id(3));
    assert!(editor.notice.as_deref().unwrap().contains("Refresh"));
}

#[test]
fn approved_theme_uses_saved_bounds_and_a_fresh_cut() {
    let mut editor = selected();
    refresh(&mut editor);
    let mut saved = file();
    saved.saved = Some(MarkerMap {
        segments: vec![Segment {
            kind: SegmentKind::Opening,
            start_ms: 31_250,
            end_ms: 97_300,
        }],
        finish_at_ms: None,
    });
    editor.hear_file(editor.serial, Ok(saved.clone()));
    assert!(editor.reference().is_some());
    editor.act(Action::Approve);
    let action = edit(&editor.act(Action::Confirm).remove(0));
    assert_eq!(
        action.change,
        MarkerChange::ApproveTheme {
            start_ms: 31_250,
            end_ms: 97_300
        }
    );
    saved.changed_cut = true;
    editor.hear_file(editor.serial, Ok(saved));
    assert!(editor.reference().is_none());
}

#[test]
fn marker_routes_require_the_review_edit_right() {
    let reader = Access::new(false, ["libraries:scan"]);
    let reviewer = Access::new(false, ["libraries:update"]);
    for method in [Method::Get, Method::Post] {
        for path in [FILE, LIBRARY] {
            assert!(reviewer.allows(method, path));
            assert!(!reader.allows(method, path));
        }
    }
}

#[test]
fn audition_is_ephemeral_and_does_not_leak_into_watch_or_edit_requests() {
    use crate::sample::reply;
    use ferrex_api_types::api::types::playback::markers::EdgeRequest;

    let mut editor = selected();
    let request = editor.act(Action::Audition(Field::Start(0))).remove(0);
    assert_eq!(request.method, Method::Post);
    assert_eq!(
        request.path,
        format!("/api/v1/admin/playback-markers/files/{}/edge", id(2))
    );
    let query: EdgeRequest =
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        query,
        EdgeRequest {
            revision: id(3),
            at_ms: 6_600_000
        }
    );
    let mut sample = reply(&request).unwrap().unwrap();
    // The sample server answered for a different cut.
    editor.hear_edge(editor.serial, Ok(sample.clone()));
    assert!(editor.edge().is_none() && !editor.unsaved());

    let current = crate::sample::marker_file();
    sample.1 = sample
        .1
        .replace(&current.file_id.to_string(), &id(2).to_string())
        .replace(&current.revision.to_string(), &id(3).to_string());
    editor.act(Action::Audition(Field::Start(0)));
    editor.hear_edge(editor.serial, Ok(sample.clone()));
    let filmstrip = editor.edge().unwrap();
    assert_eq!(filmstrip.frames.len(), 2);
    assert_eq!(filmstrip.frames[0].at_ms, 6_599_960);
    assert!(!editor.unsaved());
    assert!(editor.act(Action::UseFrame(0)).is_empty());
    assert!(editor.edge().is_none() && editor.unsaved());
    let preview = editor.act(Action::Preview).remove(0);
    assert!(!preview.body.as_ref().unwrap().contains("frames"));
    let MarkerChange::Preview { map } = edit(&preview).change else {
        panic!()
    };
    assert_eq!(map.segments[0].start_ms, 6_599_960);
    editor.hear_file(editor.serial, Ok(file()));
    editor.act(Action::Cancel);
    editor.act(Action::Audition(Field::End(0)));
    let old = editor.serial;
    editor.dismiss_edge();
    editor.hear_edge(old, Ok(sample));
    assert!(editor.edge().is_none() && !editor.busy());
    assert!(editor.unsaved());
    assert_eq!(editor.draft.rows[0].start, "1:49:59.96");
}

#[test]
fn undo_and_restore_require_separate_confirmations_and_current_revision() {
    let mut editor = selected();
    refresh(&mut editor);
    let mut marked = file();
    marked.saved = Some(MarkerMap::default());
    marked.can_undo = true;
    editor.hear_file(editor.serial, Ok(marked.clone()));
    assert!(editor.act(Action::Undo).is_empty());
    editor.act(Action::Cancel);
    assert!(editor.act(Action::Confirm).is_empty());
    editor.act(Action::Reset);
    let request = edit(&editor.act(Action::Confirm).remove(0));
    assert_eq!(request.change, MarkerChange::Reset);
    marked.saved = None;
    marked.revision = id(12);
    marked.playback.revision = id(12);
    editor.hear_file(editor.serial, Ok(marked));
    assert_eq!(editor.draft.rows.len(), 1);
    editor.act(Action::Undo);
    let request = edit(&editor.act(Action::Confirm).remove(0));
    assert_eq!(request.change, MarkerChange::Undo);
    assert_eq!(request.revision, id(12));
}

fn reported() -> Editor {
    let mut editor = open();
    editor.act(Action::Select(id(2)));
    let mut review = file();
    review.reports = vec![
        ReportedTiming {
            kind: CueKind::Credits,
            from_ms: 6_600_800,
            to_ms: 7_184_200,
            issue: TimingIssue::MissedScene,
            generated: true,
        },
        ReportedTiming {
            kind: CueKind::Opening,
            from_ms: 2_300,
            to_ms: 76_200,
            issue: TimingIssue::TooLate,
            generated: false,
        },
    ];
    editor.hear_file(editor.serial, Ok(review));
    editor
}

#[test]
fn dismissing_reports_keeps_the_map_and_counts_files_only_once() {
    let mut editor = reported();
    assert!(
        editor
            .coverage()
            .contains(&("Files with reports", "1".into()))
    );
    assert!(
        describe_file(editor.selected.as_ref().unwrap())
            .starts_with("Timing reported")
    );
    assert_eq!(editor.report_title().as_deref(), Some("2 timing reports"));
    let reports = &editor.review.as_ref().unwrap().reports;
    assert_eq!(
        describe_report(&reports[0]),
        (
            "Credits · Missed scene".into(),
            "1:50:00.8 → 1:59:44.2 · Generated skip on hold".into()
        )
    );
    assert_eq!(
        describe_report(&reports[1]),
        (
            "Opening · Too late".into(),
            "0:02.3 → 1:16.2 · Reported skip".into()
        )
    );
    let mut early = reports[0].clone();
    early.issue = TimingIssue::TooEarly;
    let (issue, detail) = describe_report(&early);
    assert_eq!(issue, "Credits · Too early");
    assert!(!detail.contains("on hold"));

    assert!(editor.act(Action::DismissReports).is_empty());
    let (prompt, confirm) = editor.confirmation().unwrap();
    assert!(
        prompt.contains("A film")
            && prompt.contains("dismiss 2 timing reports")
    );
    assert!(prompt.contains("held skip"));
    assert_eq!(confirm, "Keep timings and dismiss");
    editor.act(Action::Cancel);
    assert!(editor.act(Action::Confirm).is_empty());
    editor.act(Action::DismissReports);
    let submitted = edit(&editor.act(Action::Confirm).remove(0));
    assert_eq!(submitted.revision, id(3));
    assert_eq!(submitted.change, MarkerChange::DismissReports);
    assert!(editor.act(Action::Confirm).is_empty());
    let mut cleared = file();
    cleared.revision = id(12);
    cleared.playback.revision = cleared.revision;
    editor.hear_file(editor.serial, Ok(cleared));
    assert!(editor.notice.as_deref().unwrap().contains("unchanged"));
    assert!(!editor.selected.as_ref().unwrap().reported);
    let page = editor.page.as_ref().unwrap();
    assert!(!page.files[0].reported);
    assert_eq!(page.reported, 0);
    assert_eq!(page.files[0].revision, Some(id(12)));
    assert!(editor.report_title().is_none());
    editor.act(Action::DismissReports);
    assert!(editor.confirmation().is_none());
}

#[test]
fn dismissing_cannot_overwrite_a_draft_or_acknowledge_unseen_reports() {
    let mut editor = reported();
    editor.act(Action::DismissReports);
    editor.selected.as_mut().unwrap().revision = Some(id(8));
    assert!(editor.act(Action::Confirm).is_empty());
    assert!(editor.notice.as_deref().unwrap().contains("Refresh"));

    let mut editor = reported();
    editor.act(Action::DismissReports);
    assert_eq!(editor.act(Action::Confirm).len(), 1);
    editor.hear_file(
        editor.serial,
        Err(Trouble {
            status: Some(409),
            message: "New report".into(),
            body: String::new(),
        }),
    );
    assert!(!editor.can_dismiss_reports());
    assert!(editor.report_help().contains("Refresh"));
    editor.act(Action::DismissReports);
    assert!(editor.confirmation().is_none());
    assert_eq!(editor.page.as_ref().unwrap().reported, 1);

    let mut editor = reported();
    editor.act(Action::Type(Field::Start(0), "1:50:01".into()));
    editor.act(Action::DismissReports);
    assert!(editor.unsaved() && editor.confirmation().is_none());
    assert_eq!(editor.draft.rows[0].start, "1:50:01");
    let preview = edit(&editor.act(Action::Preview).remove(0));
    let MarkerChange::Preview { map } = preview.change else {
        panic!()
    };
    editor.hear_file(editor.serial, Ok(file()));
    assert_eq!(editor.report_title().as_deref(), Some("2 timing reports"));
    assert!(editor.preview().is_some());
    let saved = edit(&editor.act(Action::Save).remove(0));
    assert_eq!(saved.change, MarkerChange::Save { map });
    editor.hear_file(editor.serial, Ok(file()));
    assert_eq!(editor.page.as_ref().unwrap().reported, 0);
}

#[test]
fn both_report_boundaries_can_be_checked_without_editing_the_draft() {
    use crate::sample::{marker_library, reply, reported_marker_file};
    let mut editor = Editor::default();
    let library = marker_library();
    editor.open(library.library_id, false);
    editor.hear_library(editor.serial, Ok(library));
    let file = reported_marker_file();
    editor.act(Action::Select(file.file_id));
    editor.hear_file(editor.serial, Ok(file));
    let original = editor.draft.rows[0].start.clone();
    for (field, at_ms) in [
        (Field::ReportStart(0), 6_600_800),
        (Field::ReportTarget(0), 7_184_200),
    ] {
        let request = editor.act(Action::Audition(field)).remove(0);
        editor.hear_edge(editor.serial, reply(&request).unwrap());
        let edge = editor.edge().unwrap();
        assert_eq!(edge.at_ms, at_ms);
        assert!(!edge.editable());
        assert!(!editor.can_dismiss_reports());
        editor.act(Action::UseFrame(0));
        assert!(editor.edge().is_some());
        editor.act(Action::Cancel);
        assert_eq!(editor.draft.rows[0].start, original);
        assert!(!editor.unsaved() && editor.can_dismiss_reports());
    }
    assert!(
        editor
            .act(Action::Audition(Field::ReportTarget(1)))
            .is_empty()
    );
}

fn live() -> Editor {
    let mut editor = Editor::default();
    let page = crate::sample::marker_library();
    editor.open(page.library_id, false);
    editor.hear_library(editor.serial, Ok(page));
    assert!(editor.poll(1_000).is_none());
    editor
}

fn pending_poll(editor: &mut Editor, now: i64) -> u64 {
    let request = editor.poll(now).unwrap();
    assert_eq!(request.method, Method::Get);
    assert!(request.path.contains("/status?files="));
    let Ask::Review(n, About::MarkerStatus) = request.ask else {
        panic!("expected status request");
    };
    assert!(!editor.busy());
    assert!(editor.poll(now + 1).is_none());
    n
}

#[test]
fn the_active_request_has_a_denominator_independent_of_coverage_and_search() {
    let mut editor = live();
    let view = editor.scan_status().unwrap();
    assert_eq!(view.progress, Some((314, 318)));
    assert!(
        view.counts.contains("1 running") && view.counts.contains("1 retrying")
    );
    assert!(view.counts.starts_with("Library queue"));
    assert!(view.issue.unwrap().starts_with("Example failure"));
    assert!(view.working.unwrap().contains("Analyzing credits"));
    assert!(view.can_pause && view.can_retry);
    editor.act(Action::Query("typed, not submitted".into()));
    let n = pending_poll(&mut editor, 4_000);
    let mut next = editor.page.as_ref().unwrap().status.clone().unwrap();
    next.runs[0].completed += 1;
    next.runs[0].pending -= 1;
    next.waiting -= 1;
    editor.hear_status(n, Ok(next), 4_100);
    assert_eq!(editor.scan_status().unwrap().progress, Some((315, 318)));
    assert_eq!(editor.query, "typed, not submitted");
    // The failed-files switch also leaves the current 50-file page.
    let request = editor.act(Action::Failures(true)).remove(0);
    assert!(request.path.ends_with("?failed=true"));
    assert!(!request.path.contains("typed"));
    editor.hear_library(editor.serial, Ok(crate::sample::marker_library()));
    assert!(editor.failed_only());
    editor.act(Action::Query("demo".into()));
    assert!(
        editor.act(Action::Find)[0]
            .path
            .ends_with("?q=demo&failed=true")
    );
}

#[test]
fn paused_work_is_visible_and_resume_sends_no_other_setting_or_new_scan() {
    let mut editor = live();
    let next = editor.page.as_mut().unwrap().status.as_mut().unwrap();
    next.policy.paused = true;
    next.active = None;
    next.worker = MarkerWorker::Playback;
    let view = editor.scan_status().unwrap();
    assert_eq!(view.title, "Scans paused");
    assert!(view.paused && view.detail.contains("Resume scans"));
    assert!(editor.act(Action::Pause(true)).is_empty());
    let request = editor.act(Action::Pause(false)).remove(0);
    let action: serde_json::Value =
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(action, serde_json::json!({"action":"pause","paused":false}));
    editor.hear_library(editor.serial, Ok(crate::sample::marker_library()));
    assert!(editor.act(Action::RetryFailed).is_empty());
    assert!(editor.confirmation().unwrap().0.contains("1 failed file"));
    let request = editor.act(Action::Confirm).remove(0);
    assert_eq!(
        request.body.as_deref(),
        Some(r#"{"action":"retry_failed"}"#)
    );
}

#[test]
fn polling_and_old_answers_never_discard_a_draft_or_start_a_stale_action() {
    let mut editor = live();
    let n = pending_poll(&mut editor, 4_000);
    let mut status = editor.page.as_ref().unwrap().status.clone().unwrap();
    status.policy.paused = true;
    editor.act(Action::Type(Field::Cache, "14".into()));
    editor.hear_status(n, Ok(status.clone()), 4_050);
    assert_eq!(editor.settings.cache, "14");
    assert!(editor.unsaved());
    assert!(editor.act(Action::RetryFailed).is_empty());
    assert!(editor.act(Action::Pause(false)).is_empty());
    let mut editor = live();
    let n = pending_poll(&mut editor, 4_000);
    editor.open(id(1), true);
    editor.hear_library(editor.serial, Ok(library()));
    editor.hear_status(n, Ok(status), 4_500);
    assert_eq!(editor.library(), Some(id(1)));
    assert!(editor.page.as_ref().unwrap().status.is_none());
    assert!(editor.poll(100_000).is_none());
}

#[test]
fn losing_contact_is_visible_and_a_late_reply_cannot_reanimate_a_lease() {
    let mut editor = live();
    let first = pending_poll(&mut editor, 4_000);
    let status = editor.page.as_ref().unwrap().status.clone().unwrap();
    assert!(editor.poll(30_000).is_none());
    let stale = editor.scan_status().unwrap();
    assert!(stale.warning && stale.working.is_none());
    assert!(stale.updated.contains("unavailable"));
    let retry = pending_poll(&mut editor, 40_000);
    editor.hear_status(first, Ok(status.clone()), 40_100);
    assert!(editor.scan_status().unwrap().warning);
    editor.hear_status(retry, Ok(status), 40_300);
    assert!(editor.scan_status().unwrap().working.is_some());
}

#[test]
fn a_background_completion_refreshes_results_without_closing_a_confirmation() {
    let mut editor = live();
    let n = pending_poll(&mut editor, 4_000);
    let mut page = crate::sample::marker_library();
    let mut status = page.status.take().unwrap();
    status.waiting = 0;
    status.leased = 0;
    status.retrying = 0;
    status.failed = 0;
    status.jobs.clear();
    status.active = None;
    status.runs[0].completed = 318;
    status.runs[0].pending = 0;
    status.runs[0].failed = 0;
    editor.act(Action::Scan(ScanMarkers::Analyze));
    editor.hear_status(n, Ok(status.clone()), 4_200);
    assert!(editor.confirmation().is_some());
    assert!(editor.poll(4_300).is_none());
    editor.act(Action::Cancel);
    let req = editor.poll(4_400).unwrap();
    let Ask::Review(n, About::MarkerCoverage) = req.ask else {
        panic!("expected a coverage refresh");
    };
    page.status = Some(status);
    page.analyzed = 318;
    editor.hear_coverage(n, Ok(page), 4_500);
    assert_eq!(editor.scan_status().unwrap().title, "Scan complete");
    assert_eq!(editor.page.as_ref().unwrap().analyzed, 318);
}

#[test]
fn a_closed_window_and_busy_worker_have_different_next_steps() {
    let mut editor = live();
    let status = editor.page.as_mut().unwrap().status.as_mut().unwrap();
    status.active = None;
    status.policy.from_hour = 22;
    status.policy.until_hour = 5;
    status.opens_in_secs = Some(1000);
    status.worker = MarkerWorker::Converting;
    assert!(editor.scan_status().unwrap().detail.contains("22:00 UTC"));
    editor
        .page
        .as_mut()
        .unwrap()
        .status
        .as_mut()
        .unwrap()
        .opens_in_secs = None;
    assert_eq!(
        editor.scan_status().unwrap().title,
        "Waiting for conversion"
    );
    editor
        .page
        .as_mut()
        .unwrap()
        .status
        .as_mut()
        .unwrap()
        .worker = MarkerWorker::Offline;
    assert_eq!(
        editor.scan_status().unwrap().title,
        "Scan worker unavailable"
    );
}

#[test]
fn an_unfinished_file_keeps_its_draft_through_a_background_scan() {
    let mut editor = selected();
    let mut status = crate::sample::marker_library().status.unwrap();
    status.library_id = id(1);
    status.jobs[0].file_id = id(2);
    status.active.as_mut().unwrap().file_id = id(2);
    editor.page.as_mut().unwrap().status = Some(status.clone());
    editor.act(Action::Type(Field::Finish, "1:48:01".into()));
    editor.poll(1_000);
    let n = pending_poll(&mut editor, 4_000);
    editor.hear_status(n, Ok(status.clone()), 4_100);
    assert!(editor.scan_status().unwrap().working.is_some());
    let n = pending_poll(&mut editor, 7_100);
    status.active = None;
    status.jobs.clear();
    editor.hear_status(n, Ok(status), 7_110);
    assert_eq!(editor.draft.finish, "1:48:01");
    assert!(editor.unsaved());
    assert!(editor.poll(7_230).is_none());
}

#[test]
fn a_large_scan_shows_its_first_file_and_only_finishes_at_the_last() {
    for (done, expected) in [
        (0, "0%"),
        (1, "<0.1%"),
        (15, "0.1%"),
        (14999, "99.9%"),
        (15000, "100%"),
    ] {
        let view = ScanStatus {
            progress: Some((done, 15_000)),
            ..Default::default()
        };
        let (n, total, words) = view.meter().unwrap();
        assert_eq!((n, total), (done, 15_000));
        assert!(words.ends_with(&format!("of 15,000 · {expected}")));
    }
    let invalid = ScanStatus {
        progress: Some((0, 0)),
        ..Default::default()
    };
    assert!(invalid.meter().is_none());
}

#[test]
fn a_file_rescan_keeps_the_bulk_meter_and_names_the_actual_job() {
    let mut editor = live();
    let status = editor.page.as_mut().unwrap().status.as_mut().unwrap();
    let mut single = status.runs[0].clone();
    single.scope = MarkerScope::File;
    single.kind = MarkerKind::Chapters;
    single.requested_at_us += 1;
    single.completed = 0;
    single.total = 1;
    single.failed = 0;
    single.pending = 1;
    status.runs[0].pending -= 1;
    status.runs.insert(0, single);
    let view = editor.scan_status().unwrap();
    assert_eq!(view.title, "Analyzing media");
    assert_eq!(view.progress, Some((314, 317)));
    assert!(view.detail.contains("1 cancelled or replaced"));
    assert!(view.recent[0].contains("File chapter check"));
    let status = editor.page.as_mut().unwrap().status.as_mut().unwrap();
    status.jobs[0].kind = MarkerKind::Chapters;
    assert_eq!(editor.scan_status().unwrap().title, "Checking chapters");
}

#[test]
fn an_import_waiting_for_indexing_does_not_hide_a_finished_library() {
    let mut editor = live();
    let status = editor.page.as_mut().unwrap().status.as_mut().unwrap();
    status.runs[0].completed = 318;
    status.runs[0].pending = 0;
    status.runs[0].failed = 0;
    status.active = None;
    status.jobs.clear();
    status.waiting = 0;
    status.leased = 0;
    status.retrying = 0;
    status.failed = 0;
    status.indexing = 1;
    let view = editor.scan_status().unwrap();
    assert_eq!(view.title, "Waiting for indexing");
    assert_eq!(view.progress, None);
    assert!(view.recent[0].contains("Library analysis · 318 succeeded"));
}

#[test]
fn a_second_console_can_start_and_finish_the_same_scan_between_polls() {
    let mut editor = live();
    let mut page = crate::sample::marker_library();
    for row in &mut page.files {
        row.queued = false;
        row.failed = false;
    }
    let status = page.status.as_mut().unwrap();
    status.active = None;
    status.jobs.clear();
    status.waiting = 0;
    status.leased = 0;
    status.retrying = 0;
    status.failed = 0;
    status.runs[0].pending = 0;
    status.runs[0].completed = 318;
    status.runs[0].failed = 0;
    let mut next = status.clone();
    editor.page = Some(page);
    let n = pending_poll(&mut editor, 21_000);
    next.runs[0].elapsed_secs += 20;
    editor.hear_status(n, Ok(next.clone()), 21_005);
    assert!(editor.poll(21_010).is_none());
    let n = pending_poll(&mut editor, 41_005);
    next.runs[0].requested_at_us += 1;
    editor.hear_status(n, Ok(next), 41_010);
    assert!(matches!(
        editor.poll(41_015).unwrap().ask,
        Ask::Review(_, About::MarkerCoverage)
    ));
}

#[test]
fn the_pause_switch_is_separate_from_a_new_consoles_settings_draft() {
    let mut editor = live();
    let n = pending_poll(&mut editor, 4_000);
    let mut status = editor.page.as_ref().unwrap().status.clone().unwrap();
    status.policy.paused = true;
    editor.act(Action::Type(Field::Cache, "131".into()));
    editor.hear_status(n, Ok(status), 4_050);
    let request = editor.act(Action::SaveSettings).remove(0);
    let change: MarkerMaintenance =
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert!(
        matches!(change,MarkerMaintenance::Configure {policy} if policy.cache_mib==131)
    );
}

#[test]
fn confirmations_explain_replacement_and_pause_before_queuing_more_work() {
    let mut editor = live();
    editor
        .page
        .as_mut()
        .unwrap()
        .status
        .as_mut()
        .unwrap()
        .policy
        .paused = true;
    editor.act(Action::Scan(ScanMarkers::Chapters));
    let (message, _) = editor.confirmation().unwrap();
    assert!(message.contains("replaces pending scans"));
    assert!(message.contains("Resume scans"));
}
#[test]
fn a_legacy_pause_explains_its_switch_without_offering_new_endpoints() {
    let mut editor = open();
    editor.page.as_mut().unwrap().policy.paused = true;
    let view = editor.scan_status().unwrap();
    assert_eq!(view.title, "Scans paused");
    assert!(view.detail.contains("Pause all scans"));
    assert!(
        !view.can_pause && !view.can_retry && !editor.can_filter_failures()
    );
    assert!(editor.act(Action::Failures(true)).is_empty());
    assert!(editor.act(Action::Pause(false)).is_empty());
    assert!(editor.poll(999_000).is_none());
}
