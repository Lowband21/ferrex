use super::*;
use ferrex_client_core::catalog::{
    CatalogNotes, CatalogPlayback, CatalogTarget,
};

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}
fn grant() -> FeatureGrant {
    FeatureGrant {
        server_id: id(1),
        account_id: id(2),
        policy_revision: 1,
        corpus_revision: 3,
        permitted_libraries: vec![id(3)],
    }
}
fn copy(len: u64) -> CatalogDownload {
    let now = wall().unwrap();
    CatalogDownload {
        server: id(1),
        account: id(2),
        installation: id(4),
        permit: id(5),
        policy_revision: 1,
        corpus_revision: 3,
        issued_ms: now - 60_000,
        expires_ms: now + 3_600_000,
        byte_len: len,
        media_type: "audio/flac".into(),
        manifest_revision: 1,
        asset_revision: 1,
        edition: id(6),
        rendition: id(7),
        title: CatalogTitle {
            target: CatalogTarget {
                library: id(3),
                item: id(8),
            },
            title: "Example".into(),
            available: true,
            kind: "music.recording".into(),
            revision: 1,
            cover_path: None,
            byline: None,
            gap_from: None,
        },
        playback: CatalogPlayback {
            part: id(9),
            video: false,
            clip_start_ms: None,
            duration_ms: Some(90_000),
            resume_ms: None,
            revision: 0,
            audio_kbps: None,
        },
        media: Some(CatalogNotes::default()),
        album: None,
    }
}

fn start(dir: &Path, key: &[u8]) -> Shelf {
    let mut store =
        Shelf::open(dir, key.to_vec(), id(4), id(1), id(2), 3 * BLOCK).unwrap();
    store.reconcile(&grant(), &[id(3)], 1).unwrap();
    store
}

#[test]
fn catalog_offline_resumes_a_partial_block_transfer_and_checks_every_read() {
    let root = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut shelf = start(root.path(), &secret);
    let data = copy(BLOCK + 41);
    let entry = shelf.begin(data.clone(), Some(b"jpeg".to_vec())).unwrap();
    let key = &entry.key;
    assert_eq!(shelf.open_item(key), Err(Error::Incomplete));
    assert_eq!(
        shelf.append(key, &id(99), 0, &vec![1; BLOCK as usize]),
        Err(Error::Denied)
    );
    assert_eq!(
        shelf.append(key, &id(5), 0, &vec![1; BLOCK as usize]),
        Ok(BLOCK)
    );
    assert_eq!(
        shelf.append(key, &id(5), BLOCK, &[2; 40]),
        Err(Error::Invalid)
    );
    let file = root
        .path()
        .join(digest(&["account", &id(4), &id(1), &id(2)]))
        .join(format!("{key}.data"));
    drop(shelf);
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(b"torn")
        .unwrap();
    assert!(matches!(
        Shelf::open(root.path(), random_key(), id(4), id(1), id(2), 3 * BLOCK),
        Err(Error::Damaged)
    ));
    let mut shelf = start(root.path(), &secret);
    assert_eq!(shelf.entries(0, 1).unwrap()[0].received, BLOCK);
    let mut renewed = data.clone();
    renewed.permit = id(11);
    assert_eq!(
        shelf
            .begin(renewed.clone(), Some(b"jpeg".to_vec()))
            .unwrap()
            .received,
        BLOCK
    );
    assert_eq!(
        shelf.append(key, &id(5), BLOCK, &[2; 41]),
        Err(Error::Denied)
    );
    shelf.append(key, &id(11), BLOCK, &[2; 41]).unwrap();
    assert_eq!(shelf.open_item(key).unwrap(), renewed);
    assert_eq!(shelf.cover(key).unwrap().unwrap(), b"jpeg");
    assert_eq!(
        shelf.read(key, &id(11), BLOCK - 2, 4).unwrap(),
        [1, 1, 2, 2]
    );
    assert_eq!(shelf.read(key, &id(11), BLOCK + 40, 2), Err(Error::Invalid));
    let mut stored = std::fs::read(&file).unwrap();
    assert_ne!(&stored[..128], &[1; 128]);
    stored[51] ^= 1;
    std::fs::write(&file, stored).unwrap();
    assert_eq!(shelf.read(key, &id(11), 0, 1), Err(Error::Damaged));
    shelf.remove(key).unwrap();
    assert!(!file.exists());
}

#[test]
fn catalog_offline_grant_loss_expiry_quota_and_login_changes_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut shelf = start(dir.path(), &secret);
    assert_eq!(shelf.begin(copy(4 * BLOCK), None), Err(Error::Quota));
    let mut data = copy(32);
    data.account = id(9);
    assert_eq!(shelf.begin(data, None), Err(Error::Denied));
    let mut data = copy(32);
    data.expires_ms = wall().unwrap() - 1;
    assert_eq!(shelf.begin(data, None), Err(Error::Expired));
    let key = shelf.begin(copy(32), None).unwrap().key;
    shelf.append(&key, &id(5), 0, &[0; 32]).unwrap();
    shelf.index.items.get_mut(&key).unwrap().summary.expires_ms =
        wall().unwrap() - 1;
    assert!(!shelf.valid(&key, &id(5)));
    assert_eq!(shelf.read(&key, &id(5), 0, 1), Err(Error::Expired));
    let mut next = grant();
    next.permitted_libraries.clear();
    shelf.reconcile(&next, &[id(3)], 7).unwrap();
    assert!(shelf.entries(0, 20).unwrap().is_empty());
    assert_eq!(shelf.begin(copy(32), None), Err(Error::Denied));
    assert_eq!(shelf.read(&key, &id(5), 0, 1), Err(Error::Denied));
    shelf.erase().unwrap();
    assert_eq!(shelf.entries(0, 1), Err(Error::Denied));
}

#[test]
fn catalog_offline_retries_exactly_once_and_does_not_overwrite_after_a_conflict()
 {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut shelf = start(dir.path(), &secret);
    let key = shelf.begin(copy(32), None).unwrap().key;
    shelf.append(&key, &id(5), 0, &[1; 32]).unwrap();
    shelf
        .checkpoint(&key, &id(5), 100, 100, false, false)
        .unwrap();
    assert!(shelf.pending().unwrap().is_none());
    shelf
        .checkpoint(&key, &id(5), 42_000, 20_000, false, true)
        .unwrap();
    shelf
        .checkpoint(&key, &id(5), 0, 49_000, true, true)
        .unwrap();
    let first = shelf.pending().unwrap().unwrap();
    drop(shelf);
    let mut shelf = start(dir.path(), &secret);
    assert_eq!(shelf.pending().unwrap().unwrap(), first);
    assert_eq!(
        shelf.acknowledge(&CatalogSync {
            operation_id: id(1),
            revision: None
        }),
        Err(Error::Invalid)
    );
    shelf
        .acknowledge(&CatalogSync {
            operation_id: first.operation_id,
            revision: None,
        })
        .unwrap();
    let page = shelf.page(None, 0, 10).unwrap();
    assert!(page.rows[0].local_position_only);
    let second = shelf.pending().unwrap().unwrap();
    assert!(
        !second.write_position && second.finished && second.played_ms == 49_000
    );
    shelf
        .acknowledge(&CatalogSync {
            operation_id: second.operation_id,
            revision: None,
        })
        .unwrap();
    assert!(shelf.pending().unwrap().is_none());
    drop(shelf);
    let mut shelf = start(dir.path(), &secret);
    assert!(shelf.page(None, 0, 10).unwrap().rows[0].local_position_only);
    let mut fresh = copy(32);
    fresh.permit = id(33);
    fresh.playback.resume_ms = Some(24_000);
    fresh.playback.revision = 7;
    let renewed = shelf.begin(fresh, None).unwrap();
    assert_eq!(renewed.received, 32);
    assert_eq!(renewed.resume_ms, Some(24_000));
    assert!(!renewed.local_position_only);
    assert!(!shelf.page(None, 0, 10).unwrap().rows[0].local_position_only);
    shelf.index.last_use = wall().unwrap() + 30_000;
    assert_eq!(shelf.open_item(&key), Err(Error::Clock));
}

#[test]
fn catalog_buffered_decoder_is_fenced_without_acquiring_the_storage_lock() {
    let root = tempfile::tempdir().unwrap();
    let mut shelf = start(root.path(), &random_key());
    let rights = shelf.playback_rights();
    let key = shelf.begin(copy(32), None).unwrap().key;
    shelf.append(&key, &id(5), 0, &[0; 32]).unwrap();
    assert!(!rights.valid(&key, &id(5)));
    shelf.open_item(&key).unwrap();
    assert!(rights.valid(&key, &id(5)));
    let mut replacement = copy(32);
    replacement.permit = id(77);
    shelf.begin(replacement, None).unwrap();
    assert!(!rights.valid(&key, &id(5)));
    shelf.open_item(&key).unwrap();
    assert!(rights.valid(&key, &id(77)));
    shelf.reconcile(&grant(), &[], 7).unwrap();
    assert!(!rights.valid(&key, &id(77)));
    shelf.begin(copy(32), None).unwrap_err();
    shelf.reconcile(&grant(), &[id(3)], 7).unwrap();
    shelf.begin(copy(32), None).unwrap();
    shelf.append(&key, &id(5), 0, &[0; 32]).unwrap();
    shelf.open_item(&key).unwrap();
    assert!(rights.valid(&key, &id(5)));
    drop(shelf);
    assert!(!rights.valid(&key, &id(5)));
}

#[test]
fn catalog_downloaded_playlist_restores_duplicates_past_a_page_and_drops_on_revocation()
 {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut shelf = start(dir.path(), &secret);
    let key = shelf.begin(copy(32), None).unwrap().key;
    let save = |s: &mut Shelf| {
        s.save_list(id(3), id(41), "Queue".into(), vec![key.clone(); 81])
    };
    assert_eq!(save(&mut shelf), Err(Error::Incomplete));
    shelf.append(&key, &id(5), 0, &[0; 32]).unwrap();
    save(&mut shelf).unwrap();
    drop(shelf);
    let mut shelf = start(dir.path(), &secret);
    let page = shelf.page(None, 0, 50).unwrap();
    assert_eq!(page.rows.len(), 1);
    let id_list = &page.lists[0].id;
    let page = shelf.page(Some(id_list), 50, 50).unwrap();
    assert_eq!(page.rows.len(), 31);
    let order = shelf.order(Some(id_list), 61, &key).unwrap();
    assert_eq!(order.index, 61);
    assert_eq!(order.steps.len(), 81);
    assert!(shelf.order(Some(id_list), 61, "other").is_err());
    assert!(
        shelf
            .save_list(id(3), id(41), "Rejected".into(), vec!["unknown".into()])
            .is_err()
    );
    assert_eq!(shelf.page(None, 0, 1).unwrap().lists, page.lists);
    shelf.remove_list(id_list).unwrap();
    assert_eq!(shelf.page(None, 0, 10).unwrap().rows.len(), 1);
    assert!(shelf.order(Some(id_list), 0, &key).is_err());
    save(&mut shelf).unwrap();
    shelf.reconcile(&grant(), &[], 1).unwrap();
    assert!(shelf.page(None, 0, 1).unwrap().lists.is_empty());
}

#[test]
fn catalog_offline_text_uses_the_video_permit_and_is_replaced_on_renewal() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut shelf = start(dir.path(), &secret);
    let mut video = copy(22);
    video.playback.video = true;
    video.media_type = "video/x-matroska".to_string();
    video.title.kind = "tv.episode".to_string();
    let file = CatalogSavedSubtitle {
        id: "a".repeat(64),
        format: "srt".into(),
        language: Some("eng".into()),
        title: Some("Signs".into()),
        preferred: false,
        forced: true,
        commentary: false,
        sdh: false,
        contents: "1\n00:00:01,000 --> 00:00:02,000\nExample caption\n".into(),
    };
    assert_eq!(
        shelf.begin_with_subtitles(copy(22), None, vec![file.clone()]),
        Err(Error::Invalid)
    );
    let mut bad = file.clone();
    bad.format = "../ass".into();
    assert_eq!(
        shelf.begin_with_subtitles(video.clone(), None, vec![bad]),
        Err(Error::Invalid)
    );
    let mut huge = file.clone();
    huge.contents = "x".repeat((BLOCK * 3) as usize);
    assert_eq!(
        shelf.begin_with_subtitles(video.clone(), None, vec![huge]),
        Err(Error::Quota)
    );
    let row = shelf
        .begin_with_subtitles(video.clone(), None, vec![file.clone()])
        .unwrap();
    let key = &row.key;
    assert_eq!(shelf.subtitles(key, &video.permit), Err(Error::Denied));
    shelf.append(key, &video.permit, 0, &[0; 22]).unwrap();
    shelf.open_item(key).unwrap();
    assert_eq!(
        shelf.subtitles(key, &video.permit).unwrap(),
        vec![file.clone()]
    );
    let path = shelf.disk.root_path_for_test().join(format!("{key}.words"));
    let data = std::fs::read(&path).unwrap();
    assert!(!data.windows(15).any(|w| w == b"Example caption"));
    drop(shelf);
    let mut shelf = start(dir.path(), &secret);
    shelf.open_item(key).unwrap();
    assert_eq!(
        shelf.subtitles(key, &video.permit).unwrap(),
        vec![file.clone()]
    );
    let mut damaged = data.clone();
    damaged[50] ^= 1;
    std::fs::write(&path, &damaged).unwrap();
    assert_eq!(shelf.subtitles(key, &video.permit), Err(Error::Damaged));
    std::fs::write(&path, &data).unwrap();
    assert_eq!(shelf.subtitles(key, &id(44)), Err(Error::Denied));
    let old = video.permit.clone();
    video.permit = id(44);
    let renewed = shelf.begin(video.clone(), None).unwrap();
    assert_eq!(&renewed.key, key);
    assert!(!path.exists());
    assert_eq!(shelf.subtitles(key, &old), Err(Error::Denied));
    shelf.open_item(key).unwrap();
    assert!(shelf.subtitles(key, &video.permit).unwrap().is_empty());
    video.permit = id(45);
    shelf
        .begin_with_subtitles(video.clone(), None, vec![file])
        .unwrap();
    shelf.open_item(key).unwrap();
    assert!(path.exists());
    let mut other = grant();
    other.account_id = id(46);
    assert_eq!(shelf.reconcile(&other, &[id(3)], 1), Err(Error::Denied));
    assert_eq!(shelf.subtitles(key, &video.permit), Err(Error::Denied));
    drop(shelf);
    let mut shelf = start(dir.path(), &secret);
    shelf.open_item(key).unwrap();
    shelf.reconcile(&grant(), &[], 1).unwrap();
    assert!(!path.exists());
    assert_eq!(shelf.subtitles(key, &video.permit), Err(Error::Denied));
}

#[test]
fn catalog_offline_missing_cut_does_not_block_other_listens() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut shelf = start(dir.path(), &secret);
    let first = shelf.begin(copy(32), None).unwrap().key;
    shelf.append(&first, &id(5), 0, &[0; 32]).unwrap();
    let mut other = copy(32);
    other.permit = id(6);
    other.title.target.item = id(10);
    let second = shelf.begin(other, None).unwrap().key;
    shelf.append(&second, &id(6), 0, &[1; 32]).unwrap();
    for (key, permit) in [(&first, 5), (&first, 5), (&second, 6)] {
        shelf
            .checkpoint(key, &id(permit), 0, 50_000, true, true)
            .unwrap();
    }
    let waiting = shelf.pending().unwrap().unwrap();
    for code in [401, 403, 409, 500] {
        assert_eq!(
            shelf.defer_unavailable(&waiting.operation_id, code),
            Err(Error::Invalid)
        );
    }
    assert_eq!(shelf.defer_unavailable(&id(77), 404), Err(Error::Invalid));
    shelf.defer_unavailable(&waiting.operation_id, 404).unwrap();
    let ready = shelf.pending().unwrap().unwrap();
    assert_eq!(ready.target.item, id(10));
    let original = CatalogSync {
        operation_id: waiting.operation_id.clone(),
        revision: Some(1),
    };
    assert_eq!(shelf.acknowledge(&original), Err(Error::Invalid));
    shelf
        .acknowledge(&CatalogSync {
            operation_id: ready.operation_id,
            revision: Some(1),
        })
        .unwrap();
    assert!(shelf.pending().unwrap().is_none());
    drop(shelf);

    let mut shelf = start(dir.path(), &secret);
    assert_eq!(shelf.pending().unwrap(), Some(waiting));
    shelf.acknowledge(&original).unwrap();
    let next = shelf.pending().unwrap().unwrap();
    assert_eq!(next.expected_revision, 1);
    assert_ne!(next.operation_id, original.operation_id);
    shelf.defer_unavailable(&next.operation_id, 410).unwrap();
    assert!(shelf.pending().unwrap().is_none());
    shelf.reconcile(&grant(), &[id(3)], 1).unwrap();
    assert_eq!(shelf.pending().unwrap(), Some(next));
    shelf.reconcile(&grant(), &[], 1).unwrap();
    assert!(shelf.pending().unwrap().is_none());
}

#[test]
fn catalog_offline_budget_keeps_partial_copies_and_the_selected_limit() {
    let root = tempfile::tempdir().unwrap();
    let secret = random_key();
    let open = |ceiling| {
        let mut store = Shelf::open(
            root.path(),
            secret.to_vec(),
            id(4),
            id(1),
            id(2),
            ceiling,
        )
        .unwrap();
        store.reconcile(&grant(), &[id(3)], 1).unwrap();
        store
    };
    let mut store = open(256 * GIB);
    let initial = store.page(None, 0, 10).unwrap();
    assert_eq!((initial.limit_bytes, initial.reserved_bytes), (16 * GIB, 0));
    assert_eq!(initial.limits_gib, LIMITS_GIB);
    assert_eq!(store.set_limit(0), Err(Error::Quota));
    assert_eq!(store.set_limit(17), Err(Error::Quota));
    // Only metadata is reserved. No multi-gigabyte media need be written.
    let large = copy(18 * GIB);
    assert_eq!(store.begin(large.clone(), None), Err(Error::Quota));
    store.set_limit(32).unwrap();
    let pin = store.begin(large, None).unwrap();
    assert_eq!(pin.received, 0);
    let page = store.page(None, 0, 10).unwrap();
    assert!(page.reserved_bytes > 18 * GIB);
    assert_eq!(page.limits_gib, [32, 64, 128, 256]);
    assert_eq!(store.set_limit(16), Err(Error::Quota));
    drop(store);
    let mut store = open(64 * GIB);
    let restored = store.page(None, 0, 10).unwrap();
    assert_eq!(restored.limit_bytes, 32 * GIB);
    assert_eq!(restored.limits_gib, [32, 64]);
    assert_eq!(restored.rows, [pin.clone()]);
    assert_eq!(store.set_limit(128), Err(Error::Quota));
    store.remove(&pin.key).unwrap();
    store.set_limit(2).unwrap();
    let empty = store.page(None, 0, 10).unwrap();
    assert_eq!((empty.limit_bytes, empty.reserved_bytes), (2 * GIB, 0));
    for (enabled, days) in [(&[id(3)][..], 0), (&[id(9)][..], 1), (&[][..], 7)]
    {
        store.reconcile(&grant(), enabled, days).unwrap();
        assert!(store.page(None, 0, 10).unwrap().limits_gib.is_empty());
        assert_eq!(store.set_limit(8), Err(Error::Quota));
    }
    store.erase().unwrap();
    assert_eq!(store.set_limit(8), Err(Error::Denied));
}

#[test]
fn playlist_independent_resume_is_local_to_one_repeat_and_never_syncs() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut s = start(dir.path(), &secret);
    let key = s.begin(copy(32), None).unwrap().key;
    s.append(&key, &id(5), 0, &[0; 32]).unwrap();
    s.checkpoint(&key, &id(5), 11000, 9000, false, false)
        .unwrap();
    let pin = |s: &mut Shelf| {
        s.save_order(
            id(3),
            id(42),
            "Independent".into(),
            vec![key.clone(); 3],
            false,
        )
        .unwrap()
    };
    pin(&mut s);
    let page = s.page(None, 0, 50).unwrap();
    assert!(!page.lists[0].record_listens);
    let list = &page.lists[0].id;
    let slots = s.order(Some(list), 1, &key).unwrap().steps;
    assert_eq!(s.step_label(&slots[1]).unwrap().0, page.rows[0].title.title);
    let mut stale = slots[1].clone();
    stale.slot = 99;
    assert!(s.step_label(&stale).is_err());
    assert_eq!(s.open_step(&slots[1]).unwrap().playback.resume_ms, None);
    s.checkpoint_step(&slots[1], &id(5), 25700, 24500, false, true)
        .unwrap();
    drop(s);
    let mut s = start(dir.path(), &secret);
    assert_eq!(
        s.open_step(&slots[1]).unwrap().playback.resume_ms,
        Some(25700)
    );
    assert_eq!(s.open_step(&slots[2]).unwrap().playback.resume_ms, None);
    assert_eq!(
        s.page(Some(list), 1, 1).unwrap().rows[0].resume_ms,
        Some(25700)
    );
    assert_eq!(s.open_item(&key).unwrap().playback.resume_ms, Some(11000));
    assert!(s.pending().unwrap().is_none());
    pin(&mut s);
    assert!(s.open_step(&slots[1]).is_err());
    assert!(s.step_label(&slots[1]).is_err());
    s.checkpoint_step(&slots[1], &id(5), 0, 90000, true, true)
        .unwrap();
    let renewed = s.order(Some(list), 1, &key).unwrap().steps;
    assert_ne!(renewed[1].independent, slots[1].independent);
    assert_eq!(
        s.open_step(&renewed[1]).unwrap().playback.resume_ms,
        Some(25700)
    );
    assert_eq!(s.open_step(&renewed[0]).unwrap().playback.resume_ms, None);
    s.save_order(id(3), id(42), "Edited".into(), vec![key.clone(); 2], false)
        .unwrap();
    let edited = s.order(Some(list), 1, &key).unwrap().steps;
    assert_eq!(s.open_step(&edited[1]).unwrap().playback.resume_ms, None);
    assert!(s.pending().unwrap().is_none());
    let personal = s.order(None, 0, &key).unwrap().steps.remove(0);
    s.checkpoint_step(&personal, &id(5), 0, 90000, true, true)
        .unwrap();
    assert!(s.pending().unwrap().is_some());
}

#[test]
fn downloaded_album_preserves_the_release_order_across_reopen_and_playlist_edits()
 {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut s = start(dir.path(), &secret);
    let first = s.begin(copy(32), None).unwrap().key;
    s.append(&first, &id(5), 0, &[0; 32]).unwrap();
    let mut another = copy(32);
    another.title.target.item = id(24);
    another.permit = id(33);
    let second = s.begin(another, None).unwrap().key;
    let release = vec![second.clone(), first.clone()];
    s.save_order(
        id(3),
        id(9),
        "Evening".into(),
        vec![first.clone(); 2],
        false,
    )
    .unwrap();
    assert!(matches!(
        s.save_album(id(3), id(9), "Evening".into(), release.clone()),
        Err(Error::Incomplete)
    ));
    assert_eq!(s.page(None, 0, 50).unwrap().lists.len(), 1);
    s.append(&second, &id(33), 0, &[0; 32]).unwrap();
    for _ in 0..2 {
        s.save_album(id(3), id(9), "Evening".into(), release.clone())
            .unwrap();
    }
    drop(s);
    let mut s = start(dir.path(), &secret);
    let page = s.page(None, 0, 50).unwrap();
    assert_eq!((page.lists.len(), page.rows.len()), (2, 2));
    let album = page.lists.iter().find(|v| v.album).unwrap();
    let edited = page.lists.iter().find(|v| !v.album).unwrap();
    assert!(
        album.record_listens && !edited.record_listens && edited.id != album.id
    );
    s.remove_list(&edited.id).unwrap();
    let steps = s.order(Some(&album.id), 0, &second).unwrap().steps;
    assert!(steps.iter().all(|s| s.independent.is_none()));
    assert_eq!(
        steps.into_iter().map(|s| s.key).collect::<Vec<_>>(),
        release
    );
    s.remove_list(&album.id).unwrap();
    assert_eq!(s.page(None, 0, 50).unwrap().rows.len(), 2);
}

#[test]
fn mixed_collection_pins_require_all_libraries_and_preserve_each_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_key();
    let mut s = start(dir.path(), &secret);
    let mut audience = grant();
    audience.permitted_libraries.push(id(20));
    let libraries = audience.permitted_libraries.clone();
    s.reconcile(&audience, &libraries, 7).unwrap();
    let a = s.begin(copy(32), None).unwrap().key;
    s.append(&a, &id(5), 0, &[0; 32]).unwrap();
    let mut second = copy(32);
    second.title.target.library = id(20);
    second.permit = id(22);
    let b = s.begin(second, None).unwrap().key;
    assert_ne!(a, b);
    let order = vec![a.clone(), b.clone(), a.clone()];
    assert_eq!(
        s.save_collection(id(40), "Trip".into(), order.clone(), false),
        Err(Error::Incomplete)
    );
    s.append(&b, &id(22), 0, &[1; 32]).unwrap();
    assert_eq!(
        s.save_order(id(3), id(40), "Legacy".into(), order.clone(), false),
        Err(Error::Denied)
    );
    s.save_list(id(3), id(40), "One library".into(), vec![a.clone()])
        .unwrap();
    s.save_collection(id(40), "Trip".into(), order.clone(), false)
        .unwrap();
    let local = s.page(None, 0, 10).unwrap();
    assert_eq!(local.lists.len(), 2);
    let key = local
        .lists
        .iter()
        .find(|l| l.name == "Trip")
        .unwrap()
        .id
        .clone();
    let third = s.order(Some(&key), 2, &a).unwrap().steps.remove(2);
    s.checkpoint_step(&third, &id(5), 5400, 4000, false, true)
        .unwrap();
    assert!(s.pending().unwrap().is_none());
    let encoded = serde_json::to_value(&s.index).unwrap();
    assert_eq!(encoded["lists"].as_object().unwrap().len(), 1);
    assert_eq!(encoded["collection_orders"].as_object().unwrap().len(), 1);
    let mut legacy = encoded;
    legacy.as_object_mut().unwrap().remove("collection_orders");
    assert!(
        serde_json::from_value::<Index>(legacy)
            .unwrap()
            .valid_lists()
    );
    drop(s);
    let mut s = Shelf::open(
        dir.path(),
        secret.to_vec(),
        id(4),
        id(1),
        id(2),
        3 * BLOCK,
    )
    .unwrap();
    s.reconcile(&audience, &libraries, 7).unwrap();
    s.save_collection(id(40), "Trip".into(), order, false)
        .unwrap();
    let rows = s.page(Some(&key), 0, 10).unwrap().rows;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].resume_ms, None);
    assert_eq!(rows[1].key, b);
    assert_eq!(rows[2].resume_ms, Some(5400));
    s.reconcile(&grant(), &[id(3)], 7).unwrap();
    let remaining = s.page(None, 0, 10).unwrap();
    assert_eq!(remaining.lists.len(), 1);
    assert_eq!(remaining.lists[0].name, "One library");
    assert!(s.order(Some(&key), 0, &a).is_err());
    assert!(s.open_item(&b).is_err());
    assert!(s.open_item(&a).is_ok());
}
