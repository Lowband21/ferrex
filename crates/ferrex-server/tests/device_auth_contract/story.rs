use super::*;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn story_pin_can_view_but_cannot_consent_erase_or_manage_edits(
    pool: PgPool,
) -> Result<()> {
    let (server, state, folder) = spawn(pool.clone()).await?;
    let store = state.settings_store();
    std::fs::create_dir_all(store.home())?;
    std::fs::write(
        store.home().join("ferrex.toml"),
        "experimental.story = true\n",
    )?;
    store.refresh();
    assert!(
        state
            .settings()
            .get(&ferrex_settings::catalog::experimental::STORY)
    );
    let viewer = create_user(&state, "story_pin", "Secret#123").await?;
    state
        .unit_of_work()
        .rbac
        .override_user_permission(viewer, "media:stream", true, viewer, None)
        .await?;
    let signing = signing_key();
    let login = device_login(
        &server,
        "story_pin",
        "Secret#123",
        test_device_info(Uuid::new_v4(), "story-player"),
        Some(&public_key_b64(&signing)),
        true,
    )
    .await;
    let device = serde_json::from_value(login["device_session_id"].clone())?;
    set_pin(
        &server,
        login["access_token"].as_str().unwrap(),
        &signing,
        viewer,
        device,
    )
    .await?;
    let pin = login_with_pin(&server, &signing, viewer, device).await?;
    let limited = pin["access_token"].as_str().unwrap();
    // PIN sign-in rotates the login on the player. Use a separate
    // authenticated screen to manage enrollment while the PIN is active.
    let manager = device_login(
        &server,
        "story_pin",
        "Secret#123",
        test_device_info(Uuid::new_v4(), "story-settings"),
        None,
        false,
    )
    .await;
    let password = manager["access_token"].as_str().unwrap();
    let folder = folder.path();
    let file = folder.join("clip.mkv");
    std::fs::write(&file, b"source identity only")?;
    let library = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries(id,name,library_type,paths)
        VALUES ($1,'Shorts','movies',ARRAY[$2])",
    )
    .bind(library)
    .bind(folder.to_str().unwrap())
    .execute(&pool)
    .await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
        VALUES ($1,$2,$3,'movie',$4,'clip.mkv',$5)")
        .bind(id).bind(library).bind(Uuid::now_v7()).bind(file.to_str().unwrap())
        .bind(file.metadata()?.len() as i64).execute(&pool).await?;
    let url = replace_param(v1::story::SOURCE, "{file_id}", id.to_string());
    let source = |access: &str| {
        server.get(&url).add_header("authorization", bearer(access))
    };
    let consent = |access: &str, enabled: bool| {
        server
            .put(v1::story::SETTINGS)
            .add_header("authorization", bearer(access))
            .json(&json!({"enabled":enabled}))
    };
    consent(limited, true)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    consent(password, true).await.assert_status_ok();
    let mine = source(password).await;
    mine.assert_status_ok();
    assert_eq!(mine.json::<Value>()["data"]["can_manage"], true);
    consent(limited, false)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let theirs = source(limited).await;
    theirs.assert_status_ok();
    let reply = theirs.json::<Value>();
    assert_eq!(reply["data"]["enabled"], true);
    assert_eq!(reply["data"]["can_manage"], false);
    // PIN viewers can ask for a normal pause. An explicit earlier-episode
    // override needs a full login, even when it would produce no results.
    for endpoint in [v1::story::CONTEXT, v1::story::PREVIEW, v1::story::THREADS]
    {
        let mode = if endpoint == v1::story::THREADS {
            "thread"
        } else {
            "callback"
        };
        server
            .post(endpoint)
            .add_header("authorization", bearer(limited))
            .json(&json!({"file_id":id,"revision":reply["data"]["revision"],
                  "position_ms":0,"mode":mode,"include_earlier":true}))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    server
        .post(v1::story::PREVIEW)
        .add_header("authorization", bearer(limited))
        .json(&json!({"file_id":id,"revision":reply["data"]["revision"],
              "position_ms":30_000,"mode":"movie_so_far"}))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    // A malformed selection reaches normal request validation.
    server
        .post(v1::story::CONTEXT)
        .add_header("authorization", bearer(limited))
        .json(&json!({"file_id":id,"revision":reply["data"]["revision"],
              "position_ms":0,"mode":"thread"}))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    for request in [
        server.get(v1::story::SETTINGS),
        server.get(&format!("/api/v1/story/edits/from-replay/{id}")),
        server.get(v1::story::EDITS),
        server.post(v1::story::EDITS),
        server.post(v1::story::INSPECT),
        server.post(v1::story::DRAFT),
        server.post(v1::story::ALIGN),
        server.get(&format!("/api/v1/story/edits/{id}")),
        server.delete(&format!("/api/v1/story/edits/{id}")),
        server.get(&format!("/api/v1/story/edits/{id}/scenes")),
        server.post(&format!("/api/v1/story/edits/{id}/window")),
        server.put(&format!("/api/v1/story/edits/{id}/checkpoint")),
    ] {
        request
            .add_header("authorization", bearer(limited))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    let ticket = state
        .auth_service()
        .issue_playback_session(
            viewer,
            Some(device),
            chrono::Duration::hours(1),
        )
        .await?;
    source(ticket.as_str())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    consent(password, false).await.assert_status_ok();
    drop(server);
    drop(state);
    pool.close().await;
    Ok(())
}
