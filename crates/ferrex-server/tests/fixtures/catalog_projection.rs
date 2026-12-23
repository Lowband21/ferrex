//! Exercise both HTTP readers against the same offline libraries and watch rows.
//! The movie and series intentionally share both their name and their raw UUID.
use super::*;
use ferrex_client_core::catalog::{CatalogCall, CatalogData, catalog_version};

async fn read(
    server: &TestServer,
    auth: &str,
    grant: &FeatureGrant,
    call: CatalogCall,
) -> Result<CatalogData> {
    let request = call.request(grant)?;
    let (header, version) = catalog_version();
    let outgoing = match request.method {
        FeatureMethod::Get => server.get(&request.path),
        FeatureMethod::Post => server
            .post(&request.path)
            .content_type("application/json")
            .bytes(request.body.unwrap().into()),
        _ => panic!(),
    };
    let response = outgoing
        .add_header("authorization", auth)
        .add_header(header, version.as_str())
        .await;
    response.assert_status_ok();
    assert!(response.as_bytes().len() <= request.maximum_bytes as usize);
    Ok(call
        .decode(
            grant,
            chrono::Utc::now().timestamp_millis(),
            200,
            None,
            response.as_bytes(),
        )?
        .data)
}

async fn history(
    pool: &PgPool,
    owner: Uuid,
) -> Result<(serde_json::Value, serde_json::Value)> {
    Ok(sqlx::query_as("SELECT (SELECT to_jsonb(m) FROM user_watch_progress m WHERE m.user_id=$1),
                            (SELECT to_jsonb(e) FROM user_episode_state e WHERE e.user_id=$1)")
        .bind(owner).fetch_one(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ordinary_and_catalog_routes_agree_without_moving_the_watch_ledger(
    pool: PgPool,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = common::build_test_app_with_media_root(
        pool.clone(),
        &NoopStartupHooks,
        root.path().into(),
    )
    .await?;
    let (router, state, _temp) = app.into_parts();
    let server = TestServer::new(router.with_state(state.clone()))
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "projection_viewer")
            .await?;
    let auth = format!("Bearer {token}");
    let libraries = seed_feature_library(&pool).await?;
    let set_policy =
        |expected_revision, ids: Vec<Uuid>| UpdateContentAccessRequest {
            expected_revision,
            all_libraries: false,
            library_ids: ids.into_iter().map(LibraryId).collect(),
        };
    let access_control = &state.unit_of_work().content_access;
    access_control
        .update_policy(
            owner,
            owner,
            set_policy(1, vec![libraries.movies, libraries.series]),
        )
        .await?;
    let grant = access(&server, &auth).await?;
    fixture::movie_progress(&pool, owner, id(1), 125.0, 950.0, 110, 0).await?;
    fixture::episode_progress(
        &pool,
        owner,
        1,
        1,
        34.0,
        600.0,
        112,
        false,
        fixture::episode(1, 1),
    )
    .await?;
    let before = history(&pool, owner).await?;
    let CatalogData::Directory(session) =
        read(&server, &auth, &grant, CatalogCall::directory(&grant)?).await?
    else {
        panic!()
    };
    assert_eq!(session.libraries(&grant)?.len(), 2);
    assert!(session.page(&libraries.hidden.to_string(), 1).is_err());
    let movie = media(ContentKind::Movie, id(1));
    let series = media(ContentKind::Series, id(1));
    let season = media(ContentKind::Season, fixture::season(1));
    let episode = media(ContentKind::Episode, fixture::episode(1, 1));
    let requested = [
        movie.clone(),
        series.clone(),
        season.clone(),
        episode.clone(),
        media(ContentKind::Movie, id(900_000)),
    ];
    let rows = resolve_programme(&server, &auth, &requested).await?;
    assert!(rows[4].route.is_none());
    let mut seen = std::collections::HashSet::new();
    let mut stale = None;
    for library in [libraries.movies, libraries.series] {
        let library = library.to_string();
        let CatalogData::Page(page) =
            read(&server, &auth, &grant, session.page(&library, 12)?).await?
        else {
            panic!()
        };
        assert_eq!(
            page.titles.len(),
            if library == libraries.movies.to_string() {
                3
            } else {
                5
            }
        );
        for title in &page.titles {
            let reference = session.reference(&grant, title)?;
            let Some(row) = rows.iter().find(|r| r.item == reference) else {
                continue;
            };
            let ordinary =
                row.route.as_ref().context("expected visible reference")?;
            assert_eq!(ordinary.library_id, library);
            assert_eq!(ordinary.item.media_id, title.target.item);
            assert!(seen.insert(reference.clone()));
            let detail_request = session.detail(&title.target)?;
            if reference == episode {
                stale = Some(detail_request.clone());
            }
            let CatalogData::Detail(detail) =
                read(&server, &auth, &grant, detail_request).await?
            else {
                panic!()
            };
            assert_eq!(title, &detail.summary);
            assert!(title.available);
            match reference.kind {
                ContentKind::Movie | ContentKind::Episode => {
                    let expected = if reference == movie {
                        let legacy = ReferenceRequest::new(
                            grant.clone(),
                            &Uuid::new_v4().to_string(),
                            std::slice::from_ref(&reference),
                        )?;
                        let a = send(&server, &auth, legacy.request()?).await;
                        let film = legacy
                            .decode_movie(a.status, None, &a.body)?
                            .context("legacy film")?;
                        assert_eq!(film.title, title.title);
                        film.file_id
                    } else {
                        assert_eq!(title.title, "Opening");
                        assert_eq!(
                            ordinary.series_id.as_ref(),
                            Some(&series.media_id)
                        );
                        assert_eq!(
                            ordinary.season_id.as_ref(),
                            Some(&season.media_id)
                        );
                        fixture::episode_file(1, 1).to_string()
                    };
                    let CatalogData::Opened(plan) = read(
                        &server,
                        &auth,
                        &grant,
                        session.play(&detail, None)?,
                    )
                    .await?
                    else {
                        panic!()
                    };
                    let summary = plan.summary(&grant)?;
                    assert_eq!(summary.target, title.target);
                    assert!(summary.film_ticket && summary.resume.is_none());
                    assert_eq!(plan.parts(&grant, 0, 1)?[0].asset, expected);
                    assert!(plan.playback(&grant).is_err());
                    assert!(
                        plan.save_time(
                            &grant,
                            &Uuid::new_v4().to_string(),
                            0,
                            1_000
                        )
                        .is_err()
                    );
                }
                ContentKind::Series | ContentKind::Season => {
                    let (scheme, expected) = if reference == series {
                        ("season", &season)
                    } else {
                        ("episode", &episode)
                    };
                    assert!(session.play(&detail, None).is_err());
                    assert!(detail.orderings.iter().any(|s| s == scheme));
                    let CatalogData::Children(children) = read(
                        &server,
                        &auth,
                        &grant,
                        session.children(&title.target, scheme.into())?,
                    )
                    .await?
                    else {
                        panic!()
                    };
                    let first = &children.entries[0];
                    assert_eq!(first.child.item, expected.media_id);
                    assert_eq!(first.child.library, library);
                    assert_eq!(first.position, 1);
                    let ordered =
                        children.page.expect("authorized child titles");
                    assert_eq!(ordered.revision, children.revision);
                    assert_eq!(ordered.titles.len(), children.entries.len());
                    for (item, placement) in
                        ordered.titles.iter().zip(&children.entries)
                    {
                        assert_eq!(item.target, placement.child);
                        assert_eq!(
                            item,
                            page.titles
                                .iter()
                                .find(|t| t.target == item.target)
                                .unwrap()
                        );
                    }
                }
            }
        }
    }
    assert_eq!(seen.len(), 4);
    access_control
        .update_policy(
            owner,
            owner,
            set_policy(grant.policy_revision, vec![libraries.movies]),
        )
        .await?;
    let updated = access(&server, &auth).await?;
    let request = stale.unwrap();
    assert!(request.request(&updated).is_err());
    let call = request.request(&grant)?;
    let (header, version) = catalog_version();
    server
        .post(&call.path)
        .add_header("authorization", auth.as_str())
        .add_header(header, version.as_str())
        .content_type("application/json")
        .bytes(call.body.unwrap().into())
        .await
        .assert_status(axum::http::StatusCode::NOT_FOUND);
    assert!(
        resolve_programme(&server, &auth, &requested[1..4])
            .await?
            .iter()
            .all(|v| v.route.is_none())
    );
    assert_eq!(history(&pool, owner).await?, before);
    Ok(())
}
