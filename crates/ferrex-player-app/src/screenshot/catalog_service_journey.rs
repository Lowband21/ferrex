// Included in service_journey to reuse its production program adapter, renderer,
// bounded runtime draining and sanitized trace writer. No fixture state injection.
#[test]
#[ignore = "explicit isolated real server, private credentials and native renderer required"]
fn native_catalog_index_cold_details_save_and_return() {
    use crate::app::native_service_qa::{home, inputs::Inputs};
    use collections::CollectionsMessage as C;
    use ferrex_core::api::types::collections::CollectionId;
    use ferrex_core::player_prelude::{SortBy, UiGenre};
    use ferrex_player_auth::messages::AuthMessage;
    use ferrex_player_repository::QualifiedMediaQuery;
    use ferrex_player_ui::domains::ui::library_ui::all_libraries;
    use ferrex_player_ui::domains::ui::views::library_surface::WideAction;
    use ferrex_player_ui::domains::ui::views::library_surface::card_summaries;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut inputs = Inputs::load().expect("bounded normal-service QA inputs");
    let fixture = inputs.home().expect("catalog Home fixture required");
    executor::block_on(inputs.prepare_profile())
        .expect("fresh private normal-service profile");
    let credentials = inputs.credentials.take().expect("one normal login");
    let manifest = inputs.manifest.clone();
    let source = manifest["source_revision"].as_str().unwrap().to_owned();
    let origin = inputs.origin.as_str();
    let output = inputs.output.clone();
    let library = fixture.library;
    let continue_media = fixture.continue_media;
    let collection: CollectionId =
        serde_json::from_value(manifest["collection_id"].clone()).unwrap();
    let cold_media = fixture.cold_media;
    let latest = Rc::new(RefCell::new(Value::Null));
    let program = ServiceHarness {
        inner: app::application(AppConfig::new(origin).with_test_stubs(false)),
        library,
        latest: latest.clone(),
        scrolls: RefCell::new(vec![]),
        extra: Box::new(move |state| {
            let all = all_libraries::applied(state);
            let cold_loaded = state.content_access.as_ref().and_then(|grant| {
                state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .qualified_media(
                        grant,
                        None,
                        &[QualifiedMediaQuery {
                            media_id: cold_media,
                            expected_library: Some(library),
                        }],
                    )
                    .ok()
                    .map(|lookup| {
                        lookup.records.first().is_some_and(Option::is_some)
                    })
            });
            let cold_summary =
                card_summaries::lookup(state, cold_media, Some(library));
            let key = collections::collections_tab(state)
                .and_then(|t| t.workspaces.get(&collection))
                .and_then(|w| w.published())
                .and_then(|p| {
                    p.members.iter().find(|m| m.media_id == cold_media)
                })
                .map(|m| m.item_key.clone());
            let detail_id = match state.domains.ui.state.view {
                ViewState::MovieDetail { movie_id, .. } => {
                    Some(MediaID::Movie(movie_id))
                }
                _ => None,
            };
            let all_scroll =
                ferrex_player_ui::domains::ui::views::library_surface::retained(state)
                    .surfaces
                    .get(&SurfaceId::BrowseAll)
                    .map_or(0.0, |s| s.scroll_y);
            json!({"home":home::observe(state,continue_media,library).expect("bounded production Home observation"),
                "continue_loaded":home::canonical(state,continue_media,library),"cold_loaded":cold_loaded, "cold_item_key":key, "detail_id":detail_id,
                "cold_summary":cold_summary.and_then(|card|card.summary).map(|summary|json!({"title":summary.title,"year":summary.year,"poster_iid":summary.poster_iid,"backdrop_iid":summary.backdrop_iid})),
                "all_count":all.map(|a|a.index.movies.len()+a.index.series.len()),
                "all_counts":all.map(|a|json!(a.counts)),
                "all_query":all.map(|a|json!(a.normalized_query)),
                "all_error":all_libraries::retained(state).error,
                "all_scroll":all_scroll})
        }),
    };
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in program.settings().fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(100);
    let size = Size::new(1440.0, 900.0);
    let mut emulator =
        create_emulator(sender, &program, Mode::Immediate, size, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let path = output.join("catalog-service-trace.json");
    let mut trace = vec![
        json!({"source_revision":source,"run_id":manifest["run_id"],"stubs":false,
        "input_boundary":"Production reducer messages for query/Save/member actions; native pointers for the edge scrollbar and Back. Separate owner captures verify toolbar input/layout.",
        "data_boundary":"Isolated HTTP/PostgreSQL fixture with a persisted Wide preference; no production account mutation, provider inference or playback start. PNGs are headless native UI; real composited playback is a separate opt-in normal daemon probe."}),
    ];
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "normal preauth boot",
        |s| s["preauth"] == true,
    );
    for message in [
        DomainMessage::Ui(
            UiShellMessage::MainWindowOpened(window::Id::unique()).into(),
        ),
        DomainMessage::Ui(WindowUiMessage::WindowResized(size).into()),
        DomainMessage::Auth(AuthMessage::PreAuthUpdateUsername(
            credentials.username,
        )),
        DomainMessage::Auth(AuthMessage::UpdateCredential(
            credentials.password,
        )),
        DomainMessage::Auth(AuthMessage::PreAuthSubmit),
    ] {
        send(&mut emulator, &program, message);
    }
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "authenticated repository",
        |s| {
            s["authenticated"] == true
                && s["grant"]["account_id"] == manifest["account_id"]
                && s["grant"]["server_id"] == manifest["server_id"]
                && s["extra"]["cold_loaded"] == false
        },
    );
    checkpoint(&path, "cold-reference-absent", &latest, &mut trace);
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "normal Home summary/art/native geometry",
        |s| {
            s["extra"]["home"]["ready"] == true
                && s["extra"]["home"]["card_position"]["retained_full_card_and_section_visible"]
                    == true
                && s["extra"]["home"]["member"]["playback_media"]
                    == json!(continue_media)
                && s["extra"]["home"]["member"]["expected_library"]
                    == json!(library)
                && s["extra"]["home"]["member"]["resume_seconds"]
                    .as_f64()
                    .is_some_and(|p| (p - 3.0).abs() <= 0.05)
                && s["extra"]["cold_loaded"] == false
        },
    );
    capture(
        &mut emulator,
        &program,
        &output.join("00-normal-home.png"),
        size,
    );
    checkpoint(
        &path,
        "normal-home-summary-art-measured-layout",
        &latest,
        &mut trace,
    );
    let home_origin = latest.borrow()["extra"]["home"]["origin"].clone();
    emulator.update(
        &program,
        JourneyMessage::HomeAction {
            media: continue_media,
            library,
            button: WideAction::Details,
        },
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "normal Home Details exact identity",
        |s| {
            s["extra"]["detail_id"] == json!(continue_media)
                && s["extra"]["continue_loaded"] == true
                && s["extra"]["cold_loaded"] == false
        },
    );
    capture(
        &mut emulator,
        &program,
        &output.join("00-normal-home-details.png"),
        size,
    );
    checkpoint(
        &path,
        "normal-home-details-rich-identity",
        &latest,
        &mut trace,
    );
    // Native Back input uses the existing ordinary widget/cache path.
    input(&mut emulator, &program, &mut receiver, "click (102, 32)");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "normal Home exact Back",
        |s| {
            s["extra"]["home"]["ready"] == true
                && s["extra"]["home"]["card_position"]["retained_full_card_and_section_visible"]
                    == true
                && home::same_origin(
                    &home_origin,
                    &s["extra"]["home"]["origin"],
                )
                && s["extra"]["cold_loaded"] == false
        },
    );
    checkpoint(&path, "normal-home-exact-return", &latest, &mut trace);
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(UiShellMessage::ViewCollection(collection).into()),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "cold collection presentation summary",
        |s| {
            s["collection_id"] == manifest["collection_id"]
                && s["extra"]["cold_loaded"] == false
                && s["extra"]["cold_summary"]["title"].is_string()
                && !s["extra"]["cold_item_key"].is_null()
        },
    );
    checkpoint(
        &path,
        "server-member-summary-without-rich-hydration",
        &latest,
        &mut trace,
    );
    capture(
        &mut emulator,
        &program,
        &output.join("01-cold-summary-collection.png"),
        size,
    );
    let collection_origin = latest.borrow().clone();
    let key = serde_json::from_value(
        collection_origin["extra"]["cold_item_key"].clone(),
    )
    .unwrap();
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            C::MemberAction {
                collection_id: collection,
                item_key: key,
                play: false,
            }
            .into(),
        ),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "exact movie details",
        |s| {
            s["extra"]["detail_id"] == manifest["cold_media"]
                && s["extra"]["cold_loaded"] == true
        },
    );
    checkpoint(&path, "correct-details", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("02-cold-member-details.png"),
        size,
    );
    input(&mut emulator, &program, &mut receiver, "click (102, 32)");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "collection Back",
        |s| {
            s["collection_id"] == collection_origin["collection_id"]
                && s["history"] == collection_origin["history"]
        },
    );
    checkpoint(&path, "exact-collection-return", &latest, &mut trace);
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(UiShellMessage::SelectScope(Scope::BrowseAll).into()),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "complete server index",
        |s| s["extra"]["all_count"] == manifest["expected_total"],
    );
    assert_eq!(
        latest.borrow()["extra"]["all_counts"]["movies"]["total"],
        manifest["expected_movies"]
    );
    assert_eq!(
        latest.borrow()["extra"]["all_counts"]["series"]["total"],
        manifest["expected_series"]
    );
    checkpoint(&path, "complete-all-libraries", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("03-complete-all-libraries.png"),
        size,
    );
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            LibraryUiMessage::SetViewMode(SurfaceId::BrowseAll, ViewMode::Wide)
                .into(),
        ),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "complete Wide server index",
        |s| {
            s["view_mode"] == "Wide"
                && s["extra"]["all_count"] == manifest["expected_total"]
        },
    );
    checkpoint(&path, "complete-all-libraries-wide", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("03b-complete-all-libraries-wide.png"),
        size,
    );
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            LibraryUiMessage::SetViewMode(
                SurfaceId::BrowseAll,
                ViewMode::Posters,
            )
            .into(),
        ),
    );
    for message in [
        LibraryUiMessage::SetSortBy(SortBy::Title),
        LibraryUiMessage::ToggleFilterGenre(UiGenre::Action),
        LibraryUiMessage::ApplyFilters,
    ] {
        send(&mut emulator, &program, DomainMessage::Ui(message.into()));
    }
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "applied genre index",
        |s| s["extra"]["all_count"] == manifest["expected_filtered"],
    );
    checkpoint(&path, "applied-filter", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("04-filtered-all-libraries.png"),
        size,
    );
    // Use the native scrollbar at the window edge, then prove a nonzero return.
    input(
        &mut emulator,
        &program,
        &mut receiver,
        &format!("click ({}, 650)", size.width - 3.0),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "nonzero All libraries scroll",
        |s| s["extra"]["all_scroll"].as_f64().unwrap_or(0.0) > 1.0,
    );
    checkpoint(&path, "native-nonzero-scroll", &latest, &mut trace);
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            LibraryUiMessage::SetViewMode(SurfaceId::BrowseAll, ViewMode::Wide)
                .into(),
        ),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "Wide nonzero anchor",
        |s| {
            s["view_mode"] == "Wide"
                && s["extra"]["all_scroll"].as_f64().unwrap_or(0.0) > 1.0
                && s["extra"]["all_count"] == manifest["expected_filtered"]
        },
    );
    checkpoint(&path, "wide-nonzero-anchor", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("04b-filtered-wide-anchor.png"),
        size,
    );
    // Change the unsubmitted draft: Save must still capture the installed Action query.
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            LibraryUiMessage::ToggleFilterGenre(UiGenre::Drama).into(),
        ),
    );
    let caller = latest.borrow().clone();
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(LibraryUiMessage::BeginBrowseSave.into()),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "matching Save preview",
        |s| s["phase"] == "ready",
    );
    assert_eq!(
        latest.borrow()["preview_count"],
        manifest["expected_filtered"]
    );
    assert_eq!(
        latest.borrow()["query"]["query"],
        caller["extra"]["all_query"]
    );
    checkpoint(&path, "save-captured-installed-query", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("05-save-installed-query.png"),
        size,
    );
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(
            C::BrowseSaveTitleChanged(format!(
                "Indexed native {}",
                manifest["run_id"].as_str().unwrap()
            ))
            .into(),
        ),
    );
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(C::SubmitBrowseSave.into()),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "one Save receipt",
        |s| s["phase"] == "saved",
    );
    checkpoint(&path, "saved-once", &latest, &mut trace);
    let receipt = latest.borrow()["receipt"].clone();
    send(
        &mut emulator,
        &program,
        DomainMessage::Ui(C::OpenBrowseSaved.into()),
    );
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "saved collection opened",
        |s| {
            s["collection_id"] == receipt["collection_id"]
                && s["members"].as_array().is_some_and(|m| !m.is_empty())
        },
    );
    checkpoint(&path, "saved-collection-opened", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("06-saved-collection.png"),
        size,
    );
    input(&mut emulator, &program, &mut receiver, "click (52, 32)");
    until(
        &mut emulator,
        &program,
        &mut receiver,
        &latest,
        deadline,
        "exact All libraries return",
        |s| {
            s["library_view"] == true
                && s["scope"] == caller["scope"]
                && s["view_mode"] == caller["view_mode"]
                && s["history"] == caller["history"]
                && s["extra"]["all_query"] == caller["extra"]["all_query"]
                && s["extra"]["all_count"] == caller["extra"]["all_count"]
                && (s["extra"]["all_scroll"].as_f64().unwrap_or(0.0)
                    - caller["extra"]["all_scroll"].as_f64().unwrap_or(0.0))
                .abs()
                    < 1.0
        },
    );
    checkpoint(&path, "exact-all-libraries-return", &latest, &mut trace);
    capture(
        &mut emulator,
        &program,
        &output.join("07-returned-all-libraries.png"),
        size,
    );
    assert!(
        Instant::now() < deadline,
        "headless native journey completed after its absolute deadline"
    );
    checkpoint(
        &path,
        "bounded-headless-home-catalog-complete",
        &latest,
        &mut trace,
    );
}
