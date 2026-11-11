use super::*;
use ferrex_core::player_prelude::AuthToken;
use ferrex_player_api::{
    ApiClient, adapters::ApiClientAdapter, collection_authoring::*,
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    time::{Duration, Instant},
};

#[tokio::test(flavor = "current_thread")]
async fn d6_collections_handoff_reads_complete_snapshot_then_returns_exact_caller()
 {
    let (mut state, id) = fixture(3).await;
    let source = collections::collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .clone();
    let grant = state.content_access.clone().unwrap();
    let authority = CollectionAuthoringAuthority {
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
    };
    let snapshot = CollectionEditableSnapshot {
        schema_version: 1,
        state: CollectionAuthoringState {
            schema_version: 1,
            collection_id: id,
            definition_revision: source.detail.summary.version.revision,
            title: source.detail.summary.title.clone(),
            duplicate_policy: Default::default(),
            definition: CollectionAuthoringDefinition::Manual,
            authority: authority.clone(),
        },
        observation: CollectionEditObservation {
            definition_revision: source.detail.summary.version.revision,
            authority,
            live_version: None,
            ordered_membership_hash: "complete-fixture-membership".into(),
            member_count: source.members.len(),
        },
        items: source
            .members
            .iter()
            .map(|member| CollectionEditableMember {
                item_key: member.item_key.clone(),
                position: member.position,
                media_id: Some(member.media_id),
                title: Some(member.title.clone()),
                availability: CollectionEditableAvailability::Available,
            })
            .collect(),
        complete: true,
    };
    let replies = [
        (
            "/api/v1/users/me/content-access".to_string(),
            serde_json::to_value(grant.snapshot()).unwrap(),
        ),
        (
            "/api/v1/collections/authoring-capabilities".into(),
            serde_json::json!({"schema_version":1,"browse_query_v1":true,"atomic_edit_v1":true,"live_order_v1":false,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":1000,"max_batch_edits":512}),
        ),
        (
            format!("/api/v1/collections/{id}/authoring-members"),
            serde_json::to_value(snapshot).unwrap(),
        ),
    ];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for (path, data) in replies {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("bounded authoring fixture: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut bytes = [0; 2048];
                let count = stream.read(&mut bytes).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&bytes[..count]);
            }
            assert!(
                request
                    .starts_with(format!("GET {path} HTTP/1.1\r\n").as_bytes()),
                "the handoff must perform the canonical three reads, without a write or second loader"
            );
            let body =
                serde_json::json!({"status":"success","data":data}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let client = Arc::new(ApiClient::new(url.clone()));
    client
        .set_token(Some(AuthToken {
            access_token: "d6-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: Some(grant.account_id),
            scope: Default::default(),
        }))
        .await;
    state.server_url = url;
    state.api_service = Arc::new(ApiClientAdapter::new(client));
    // Rebind the fake account before installing its observed partial page.
    drop(collections::update_collections_ui(
        &mut state,
        M::LoadEditSnapshot(id),
    ));
    let mut partial = source.clone();
    partial.members.truncate(1);
    partial.complete = false;
    let tab = tab_mut(&mut state);
    tab.summaries.push(partial.detail.summary.clone());
    tab.detail_states.insert(
        id,
        CollectionDetailLoadState::Loaded(partial.detail.clone()),
    );
    let workspace = tab.workspaces.entry(id).or_default();
    workspace.observe(partial).unwrap();
    assert!(
        workspace.begin_edit().is_err(),
        "the observed page cannot itself establish a complete edit base"
    );
    let current = state.domains.ui.state.view.clone();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    drop(nav::prepare(&mut state));
    let caller = nav::key("collection-controls", id.to_string(), "edit");
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(caller.clone())
    );
    let origin = occurrence_key(id, &source.members[0]);
    let retained = library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::Collection(id));
    retained.scroll_y = 417.0;
    retained.focused = Some(origin.clone());
    retained.anchor = Some(origin.clone());
    let scroll = retained.scroll_id.clone();
    let task = shell_ui::tenfoot::enter_editor(
        &mut state,
        EditorTarget::Collection(id),
    )
    .task;
    assert!(!state.interface_mode.is_tenfoot());
    let workspace =
        &collections::collections_tab(&state).unwrap().workspaces[&id];
    assert!(
        workspace.edit_loading
            && !workspace.is_editing()
            && workspace.error.is_none()
    );
    let mut stream =
        iced_runtime::task::into_stream(task).expect("full snapshot read");
    let mut completed = false;
    while let Some(action) =
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
    {
        if let Action::Output(DomainMessage::Ui(UiMessage::Collections(
            message,
        ))) = action
        {
            drop(collections::update_collections_ui(&mut state, message));
            completed = true;
        }
    }
    assert!(completed);
    server.join().unwrap();
    let workspace =
        &collections::collections_tab(&state).unwrap().workspaces[&id];
    assert!(
        workspace.is_editing()
            && !workspace.edit_loading
            && workspace.error.is_none()
    );
    assert!(workspace.qualified_source.is_some());
    assert_eq!(workspace.draft.as_ref().unwrap().members, source.members);
    drop(shell_ui::tenfoot::return_from_editor(&mut state));
    assert!(state.interface_mode.is_tenfoot());
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail {collection_id} if collection_id==id)
    );
    assert!(
        state.domains.ui.state.navigation.depth() == 2
            && matches!(
                crate::domains::ui::shell_ui::navigation::below_view(&state),
                Some(ViewState::Library)
            )
    );
    assert_eq!(
        state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&caller)
    );
    let retained =
        &library_surface::retained(&state).surfaces[&SurfaceId::Collection(id)];
    assert_eq!(retained.scroll_id, scroll);
    assert_eq!(retained.scroll_y, 417.0);
    assert_eq!(retained.focused.as_ref(), Some(&origin));
    assert_eq!(retained.anchor.as_ref(), Some(&origin));
    assert!(
        collections::collections_tab(&state).unwrap().workspaces[&id]
            .is_editing(),
        "mode return preserves the canonical draft until its owner explicitly Saves or Cancels"
    );
}
