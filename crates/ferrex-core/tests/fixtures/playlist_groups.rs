use super::playlist_visibility::{change, permissions};
use super::*;
use PlaylistAction as A;
use ferrex_core::{
    api::types::sharing::{
        ChannelProgress as Progress, SharingVisibility as V,
    },
    database::repositories::catalog::{
        PlaylistChange as C, PlaylistProgramme, PlaylistSeat as Seat,
    },
};

fn ticket(station: Uuid, p: &PlaylistProgramme) -> PlaylistOpen {
    let mut request = open(p.target, Presentation::Audio);
    request.rendition = Some(p.rendition);
    PlaylistOpen {
        station,
        occurrence: p.occurrence,
        file: p.file,
        request,
    }
}
fn receipt(
    plan: &OpenPlan,
    ms: u64,
    elapsed: u64,
    revision: i64,
) -> (SavePosition, PlaybackEvidence) {
    let evidence = PlaybackEvidence {
        lease: plan.lease.as_ref().unwrap().id,
        finished: false,
        played_ms: Some(elapsed),
    };
    (
        save(
            plan,
            Locator::Time {
                part: plan.manifest.parts[0].id,
                offset_ms: ms,
            },
            revision,
        ),
        evidence,
    )
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_three_screens_two_accounts_share_one_clock_and_distinct_qualified_listens(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "owner").await;
    let guest = account(&pool, "guest").await;
    let outside = account(&pool, "outside").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let author = permissions(owner.account_id(), true);
    let a = item(&pool, lib, ItemKind::Recording, "Opening").await;
    let b = item(&pool, lib, ItemKind::Recording, "Missing").await;
    let c = item(&pool, lib, ItemKind::Recording, "Finale").await;
    for target in [a, c] {
        let cut = edition(&pool, target).await;
        rendition(&pool, target, cut, Content::Audio, &[PartId::generate()])
            .await;
    }
    let list = repo
        .playlists(
            &owner,
            lib,
            &A::Create {
                name: "Sequence".into(),
                items: vec![a.item, b.item, a.item, c.item],
                rule: None,
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let station = list.access.unwrap().station;
    let id = list.key.id;
    let resolve = async |who: &AuthorizedCorpus, change| {
        repo.playlist_programme(who, station, change, &[]).await
    };
    let personal = resolve(&owner, C::Start).await.unwrap().unwrap();
    assert!(!personal.shared);
    assert!(resolve(&guest, C::Start).await.is_err());
    assert!(
        resolve(&guest, C::Current(personal.occurrence))
            .await
            .is_err()
    );
    assert!(
        repo.playlist_programme(
            &owner,
            station,
            C::Next(personal.occurrence),
            std::slice::from_ref(&guest)
        )
        .await
        .is_err()
    );
    let companion = repo
        .playlist_programme(
            &owner,
            station,
            C::Current(personal.occurrence),
            std::slice::from_ref(&owner),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(companion.file, personal.file);
    let login = Uuid::new_v4();
    let seat = Seat {
        order: None,
        login,
        station,
        occurrence: personal.occurrence,
        checkpoint: true,
    };
    assert!(
        repo.open_playlist(&guest, &ticket(station, &personal), seat)
            .await
            .is_err()
    );
    let plan = repo
        .open_playlist(&owner, &ticket(station, &personal), seat)
        .await
        .unwrap();
    let (save, event) = receipt(&plan, 4_000, 4_000, 0);
    repo.save_screen(&owner, &save, Some(&event), Some(seat))
        .await
        .unwrap();
    assert_eq!(
        resolve(&owner, C::Start)
            .await
            .unwrap()
            .unwrap()
            .position_ms,
        4_000
    );
    let invite = change(1, V::Shared, vec![guest.account_id()]);
    repo.playlist_sharing(&owner, &author, lib, id, Some(&invite))
        .await
        .unwrap();
    assert!(resolve(&outside, C::Start).await.is_err());
    let first = resolve(&guest, C::Start).await.unwrap().unwrap();
    let occurrence = first.occurrence;
    assert!(
        first.shared && first.record_listens && !first.previous && first.next
    );
    assert_eq!(first.position_ms, 0);
    assert_eq!(first.target, a);
    let order = repo
        .playlists(
            &guest,
            lib,
            &A::Read {
                list: PlaylistKey { id, revision: 2 },
                cursor: None,
            },
        )
        .await
        .unwrap();
    let entry = |i: usize| order.entries[i].id;
    assert_eq!(first.entry, entry(0));
    assert_ne!(entry(0), entry(2));
    assert_eq!(
        resolve(&owner, C::Current(occurrence))
            .await
            .unwrap()
            .unwrap()
            .file,
        first.file
    );
    assert!(
        repo.playlist_programme(
            &owner,
            station,
            C::Next(occurrence),
            std::slice::from_ref(&outside)
        )
        .await
        .is_err()
    );
    let portion = repo
        .playlist_order_page(&owner, station, occurrence, 2, 2)
        .await
        .unwrap();
    assert_eq!(
        portion,
        (
            2,
            false,
            vec![
                (entry(2), "3 · Opening".into()),
                (entry(3), "4 · Finale".into())
            ]
        )
    );
    assert!(
        repo.playlist_order_page(&outside, station, occurrence, 2, 2)
            .await
            .is_err()
    );
    for bad in [Uuid::new_v4(), entry(0), entry(1)] {
        assert!(
            resolve(&guest, C::Pick(occurrence, bad))
                .await
                .unwrap()
                .is_none()
        );
    }
    let login = Uuid::new_v4();
    let seat = |checkpoint| Seat {
        order: None,
        login,
        station,
        occurrence,
        checkpoint,
    };
    let ask = ticket(station, &first);
    assert!(
        repo.open_playlist(&outside, &ask, seat(false))
            .await
            .is_err()
    );
    assert!(
        repo.open_playlist(
            &guest,
            &PlaylistOpen {
                file: Uuid::new_v4(),
                ..ask.clone()
            },
            seat(true)
        )
        .await
        .is_err()
    );
    let personal = repo
        .open(&owner, &open(a, Presentation::Audio))
        .await
        .unwrap();
    let (saved, proof) = receipt(&personal, 12_000, 12_000, 0);
    repo.save_playback(&owner, &saved, Some(&proof))
        .await
        .unwrap();
    let mut prior = None;
    for (who, checkpoint, elapsed, ms) in [
        (&guest, true, 21_001, 25_000),
        (&guest, false, 32_000, 33_000),
        (&owner, false, 20_999, 36_000),
    ] {
        let plan = repo
            .open_playlist(who, &ask, seat(checkpoint))
            .await
            .unwrap();
        assert!(
            plan.position.is_none()
                && !plan.lease.as_ref().unwrap().linked_listening
        );
        let (save, evidence) = receipt(&plan, ms, elapsed, 0);
        assert!(
            repo.save_playback(who, &save, Some(&evidence))
                .await
                .is_err()
        );
        for _ in 0..2 {
            assert_eq!(
                repo.save_screen(
                    who,
                    &save,
                    Some(&evidence),
                    Some(seat(checkpoint))
                )
                .await
                .unwrap()
                .revision,
                1
            );
        }
        let (stale, proof) = receipt(&plan, 200, 30_000, 0);
        assert!(
            repo.save_screen(who, &stale, Some(&proof), Some(seat(checkpoint)))
                .await
                .is_err()
        );
        if who.account_id() == owner.account_id() {
            prior = Some(plan);
        }
    }
    let counts = async |who: &AuthorizedCorpus| {
        sqlx::query_scalar::<_,i64>(
        "SELECT count(*) FROM catalog_history WHERE account_id=$1 AND counted_at IS NOT NULL")
        .bind(who.account_id()).fetch_one(&pool).await.unwrap()
    };
    assert_eq!((counts(&guest).await, counts(&owner).await), (1, 0));
    let (qualified, proof) = receipt(&prior.unwrap(), 28_000, 21_000, 1);
    repo.save_screen(&owner, &qualified, Some(&proof), Some(seat(false)))
        .await
        .unwrap();
    assert_eq!(counts(&owner).await, 1);
    assert!(
        repo.open(&guest, &open(a, Presentation::Audio))
            .await
            .unwrap()
            .position
            .is_none()
    );
    let place = async || {
        sqlx::query_scalar::<_,i64>(
        "SELECT position_ms FROM catalog_playlist_places WHERE station=$1 AND viewer IS NULL")
        .bind(station).fetch_optional(&pool).await.unwrap()
    };
    assert_eq!(place().await, Some(25_000));
    let second = resolve(&guest, C::Next(occurrence)).await.unwrap().unwrap();
    assert_eq!((second.entry, second.target), (entry(2), a));
    assert_ne!(second.occurrence, first.occurrence);
    assert!(resolve(&owner, C::Current(occurrence)).await.is_err());
    assert!(repo.open_playlist(&owner, &ask, seat(true)).await.is_err());
    let write = Seat {
        order: None,
        login,
        station,
        occurrence: second.occurrence,
        checkpoint: true,
    };
    let plan = repo
        .open_playlist(&guest, &ticket(station, &second), write)
        .await
        .unwrap();
    let (tick, evidence) = receipt(&plan, 22_000, 22_000, 0);
    repo.save_screen(&guest, &tick, Some(&evidence), Some(write))
        .await
        .unwrap();
    assert_eq!(counts(&guest).await, 2);

    // A second occurrence of the same song. Two overlapping screens
    // provide 15 seconds of evidence, not 30. A newly bound output can
    // carry those seconds through a Move without touching the guest.
    let passenger = Seat {
        checkpoint: false,
        ..write
    };
    let parallel = Seat {
        login: Uuid::new_v4(),
        ..passenger
    };
    let hop = ticket(station, &second);
    let main = repo.open_playlist(&owner, &hop, passenger).await.unwrap();
    let same = repo.open_playlist(&owner, &hop, parallel).await.unwrap();
    for (view, renderer) in [(&main, passenger), (&same, parallel)] {
        let (save, evidence) = receipt(view, 15_000, 15_000, 0);
        repo.save_screen(&owner, &save, Some(&evidence), Some(renderer))
            .await
            .unwrap();
    }
    assert_eq!(counts(&owner).await, 1);
    let arrived = Seat {
        login: Uuid::new_v4(),
        ..passenger
    };
    let receiving = repo.open_playlist(&owner, &hop, arrived).await.unwrap();
    let (save, evidence) = receipt(&receiving, 21_000, 6_000, 0);
    repo.save_screen(&owner, &save, Some(&evidence), Some(arrived))
        .await
        .unwrap();
    let (late, proof) = receipt(&main, 21_000, 21_000, 1);
    repo.save_screen(&owner, &late, Some(&proof), Some(passenger))
        .await
        .unwrap();
    assert_eq!((counts(&owner).await, counts(&guest).await), (2, 2));
    let elapsed:i64=sqlx::query_scalar("SELECT played_ms FROM catalog_history WHERE account_id=$1 AND session_id=$2")
        .bind(owner.account_id()).bind(second.occurrence).fetch_one(&pool).await.unwrap();
    assert_eq!(elapsed, 21_000);
    let on_home = async |who: &AuthorizedCorpus| {
        sqlx::query_scalar::<_,Option<i64>>(
        "SELECT position_ms FROM catalog_viewers WHERE account_id=$1 AND library_id=$2 AND item_id=$3")
        .bind(who.account_id()).bind(lib.0).bind(a.item.0).fetch_one(&pool).await.unwrap()
    };
    assert_eq!(
        (on_home(&owner).await, on_home(&guest).await),
        (Some(12_000), None)
    );
    let solo = repo
        .open(&owner, &open(a, Presentation::Audio))
        .await
        .unwrap();
    assert_eq!(
        solo.position.unwrap().bookmark.location,
        saved.bookmark.location
    );
    let resumed = resolve(&owner, C::Start).await.unwrap().unwrap();
    assert_eq!((resumed.entry, resumed.position_ms), (entry(2), 22_000));
    let back = resolve(&owner, C::Previous(resumed.occurrence))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back.entry, first.entry);
    let end = resolve(&guest, C::Pick(back.occurrence, entry(3)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end.target, c);
    assert!(
        resolve(&guest, C::Next(end.occurrence))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(place().await, None);
    let (later, proof) = receipt(&plan, 9000, 23_000, 1);
    repo.playlist_sharing(
        &owner,
        &author,
        lib,
        id,
        Some(&change(2, V::Private, vec![])),
    )
    .await
    .unwrap();
    assert!(
        repo.save_screen(&guest, &later, Some(&proof), Some(write))
            .await
            .is_err()
    );
    assert!(
        resolve(&guest, C::Current(second.occurrence))
            .await
            .is_err()
    );
    let mine = resolve(&owner, C::Start).await.unwrap().unwrap();
    assert!(!mine.shared);
    assert_eq!(mine.position_ms, 4_000);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_individual_host_and_private_queue_preserve_independent_policy_through_move(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "owner").await;
    let guest = account(&pool, "listener").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let author = permissions(owner.account_id(), true);
    let song = item(&pool, lib, ItemKind::Recording, "Repeated").await;
    let cut = edition(&pool, song).await;
    rendition(&pool, song, cut, Content::Audio, &[PartId::generate()]).await;
    let list = repo
        .playlists(
            &owner,
            lib,
            &A::Create {
                name: "Private listening".into(),
                items: vec![song.item, song.item],
                rule: None,
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let station = list.access.unwrap().station;
    let mut invite = change(1, V::Public, vec![]);
    invite.channel_progress = Some(Progress::Individual);
    invite.record_listens = Some(false);
    repo.playlist_sharing(&owner, &author, lib, list.key.id, Some(&invite))
        .await
        .unwrap();
    let resolve = async |who: &AuthorizedCorpus, change| {
        repo.playlist_programme(who, station, change, &[]).await
    };
    let group = resolve(&guest, C::Start).await.unwrap().unwrap();
    assert!(!group.record_listens && !group.shared);
    let current = group.occurrence;
    assert!(resolve(&owner, C::Current(current)).await.is_ok());
    assert!(resolve(&owner, C::Next(current)).await.is_err());
    for (who, ms) in [(&guest, 23_000), (&owner, 35_000)] {
        let seat = Seat {
            order: None,
            login: Uuid::new_v4(),
            station,
            occurrence: current,
            checkpoint: true,
        };
        let screen = repo
            .open_playlist(who, &ticket(station, &group), seat)
            .await
            .unwrap();
        let (save, event) = receipt(&screen, ms, ms, 0);
        repo.save_screen(who, &save, Some(&event), Some(seat))
            .await
            .unwrap();
        let steal = QueueAction::Remember {
            id: Uuid::new_v4(),
            sequence: 1,
            lease: event.lease,
            content: Uuid::new_v4(),
            at: 0,
            repeat: QueueRepeat::Off,
            order: Some(QueueOrder {
                items: vec![song.item],
                original: vec![],
            }),
        };
        assert!(repo.play_queue(who, lib, &steal).await.is_err());
    }
    assert_eq!(
        resolve(&guest, C::Start)
            .await
            .unwrap()
            .unwrap()
            .position_ms,
        23_000
    );
    assert_eq!(
        resolve(&owner, C::Start)
            .await
            .unwrap()
            .unwrap()
            .position_ms,
        0
    );
    let context = PersonalPlaylist {
        station,
        record_listens: false,
    };
    let request = open(song, Presentation::Audio);
    let own = async |playlist| {
        repo.open_personal(
            &guest,
            &PersonalOpen {
                playlist,
                request: request.clone(),
            },
        )
        .await
    };
    assert!(
        own(PersonalPlaylist {
            record_listens: true,
            ..context
        })
        .await
        .is_err()
    );
    let plan = own(context).await.unwrap();
    let (save, event) = receipt(&plan, 32_000, 32_000, 0);
    let id = Uuid::new_v4();
    let content = Uuid::new_v4();
    let action = QueueAction::Remember {
        id,
        sequence: 1,
        lease: event.lease,
        content,
        at: 1,
        repeat: QueueRepeat::All,
        order: Some(QueueOrder {
            items: vec![song.item; 2],
            original: vec![],
        }),
    };
    repo.play_queue(&guest, lib, &action).await.unwrap();
    repo.save_playback(&guest, &save, Some(&event))
        .await
        .unwrap();
    let latest = async || {
        repo.play_queue(&guest, lib, &QueueAction::Latest)
            .await
            .unwrap()
    };
    let QueueResponse::Window(copy) = latest().await else {
        panic!()
    };
    assert!(!copy.synchronized);
    assert_eq!(
        (copy.at, copy.playlist, copy.position_ms),
        (1, Some(context), Some(32_000))
    );
    let successor = Uuid::new_v4();
    let move_to = |plan: &OpenPlan| QueueAction::Move {
        id,
        sequence: 1,
        lease: plan.lease.as_ref().unwrap().id,
        successor,
        content,
        revision: 0,
    };
    let ordinary = repo.open(&guest, &request).await.unwrap();
    assert!(
        repo.play_queue(&guest, lib, &move_to(&ordinary))
            .await
            .is_err()
    );
    let second = own(context).await.unwrap();
    let moved = repo
        .play_queue(&guest, lib, &move_to(&second))
        .await
        .unwrap();
    assert!(matches!(
        moved,
        QueueResponse::Moved {
            position_ms: 32_000,
            ..
        }
    ));
    let (save, event) = receipt(&second, 40_000, 8000, 0);
    repo.save_playback(&guest, &save, Some(&event))
        .await
        .unwrap();
    let live_order = QueueAction::Remember {
        id: successor,
        sequence: 2,
        lease: event.lease,
        content,
        at: 1,
        repeat: QueueRepeat::All,
        order: Some(QueueOrder {
            items: vec![song.item; 2],
            original: vec![],
        }),
    };
    repo.play_queue(&guest, lib, &live_order).await.unwrap();
    let key = listening_station(successor, event.lease, 2);
    let group = repo
        .playlist_programme(&guest, key, C::Start, &[])
        .await
        .unwrap()
        .unwrap();
    assert!(group.personal_queue && !group.record_listens);
    let here = Seat {
        order: None,
        login: Uuid::new_v4(),
        station: key,
        occurrence: group.occurrence,
        checkpoint: true,
    };
    let screen = repo
        .open_playlist(&guest, &ticket(key, &group), here)
        .await
        .unwrap();
    let (tick, proof) = receipt(&screen, 41_000, 25_000, 0);
    repo.save_screen(&guest, &tick, Some(&proof), Some(here))
        .await
        .unwrap();
    let QueueResponse::Window(mine) = latest().await else {
        panic!()
    };
    assert!(mine.synchronized);
    assert_eq!((mine.at, mine.position_ms), (1, Some(41_000)));
    assert_eq!(
        resolve(&guest, C::Start)
            .await
            .unwrap()
            .unwrap()
            .position_ms,
        23_000
    );
    let counts:(i64,i64,i64)=sqlx::query_as(
        "SELECT (SELECT count(*) FROM catalog_history),(SELECT count(*) FROM catalog_positions),
                (SELECT count(*) FROM catalog_playlist_places WHERE viewer IS NULL)"
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (0, 0, 0));
    let (_, _, _, retired) = repo
        .playlist_audience(
            &owner,
            &author,
            lib,
            list.key.id,
            Some(&change(2, V::Private, vec![])),
        )
        .await
        .unwrap();
    assert_eq!(retired, [key]);
    assert!(
        repo.playlist_programme(&guest, key, C::Current(group.occurrence), &[])
            .await
            .is_err()
    );
    assert!(matches!(latest().await, QueueResponse::Empty));
    assert!(own(context).await.is_err());
    let mut again = change(3, V::Shared, vec![guest.account_id()]);
    again.channel_progress = Some(Progress::Individual);
    again.record_listens = Some(false);
    repo.playlist_sharing(&owner, &author, lib, list.key.id, Some(&again))
        .await
        .unwrap();
    assert!(
        repo.playlist_programme(&guest, key, C::Current(group.occurrence), &[])
            .await
            .is_err()
    );
    assert!(
        repo.open_playlist(&guest, &ticket(key, &group), here)
            .await
            .is_err()
    );
    let expired: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_leases WHERE id=ANY($1::uuid[])
        AND expires_at<=clock_timestamp()",
    )
    .bind(vec![event.lease, proof.lease])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(expired, 2);
    let QueueResponse::Window(saved) = latest().await else {
        panic!()
    };
    assert_eq!((saved.position_ms, saved.at), (Some(41_000), 1));
    assert!(own(context).await.is_ok());
    let mut change = change(4, V::Public, vec![]);
    change.record_listens = Some(true);
    repo.playlist_sharing(&owner, &author, lib, list.key.id, Some(&change))
        .await
        .unwrap();
    assert!(own(context).await.is_err());
    assert!(resolve(&owner, C::Current(current)).await.is_err());
    assert!(matches!(latest().await, QueueResponse::Empty));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_long_order_missing_span_and_late_group_receipt(pool: PgPool) {
    use std::time::Instant;
    let lib = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "first").await;
    let other = account(&pool, "second").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let a = item(&pool, lib, ItemKind::Recording, "Echo").await;
    let b = item(&pool, lib, ItemKind::Recording, "Unavailable").await;
    let cut = edition(&pool, a).await;
    rendition(&pool, a, cut, Content::Audio, &[PartId::generate()]).await;
    let list = repo
        .playlists(
            &listener,
            lib,
            &A::Create {
                name: "Repeats".into(),
                items: vec![a.item],
                rule: None,
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let station = list.access.unwrap().station;
    sqlx::query("INSERT INTO catalog_playlist_entries(library_id,playlist_id,item_id,position)
        SELECT $1,$2,CASE WHEN n<=131 THEN $3::uuid ELSE $4::uuid END,n
        FROM generate_series(1,9999) n")
        .bind(lib.0).bind(list.key.id).bind(b.item.0).bind(a.item.0).execute(&pool).await.unwrap();
    let author = permissions(listener.account_id(), true);
    repo.playlist_sharing(
        &listener,
        &author,
        lib,
        list.key.id,
        Some(&change(1, V::Public, vec![])),
    )
    .await
    .unwrap();
    let entry = async |slot: i32| {
        sqlx::query_scalar::<_,Uuid>(
        "SELECT id FROM catalog_playlist_entries WHERE library_id=$1 AND playlist_id=$2 AND position=$3")
        .bind(lib.0).bind(list.key.id).bind(slot).fetch_one(&pool).await.unwrap()
    };
    let resolve = async |change| {
        repo.playlist_programme(&listener, station, change, &[])
            .await
            .unwrap()
            .unwrap()
    };
    let before = Instant::now();
    let head = resolve(C::Start).await;
    let start = before.elapsed();
    let before = Instant::now();
    let next = resolve(C::Next(head.occurrence)).await;
    let skip = before.elapsed();
    assert_eq!(next.entry, entry(132).await);
    let around = repo
        .playlist_order_page(&other, station, next.occurrence, u32::MAX, 12)
        .await
        .unwrap();
    assert_eq!(around.0, 132);
    assert_eq!(around.2[0], (next.entry, "133 · Echo".to_owned()));
    let edge = repo
        .playlist_order_page(&other, station, next.occurrence, 130, 5)
        .await
        .unwrap();
    assert_eq!(edge.2.len(), 3);
    assert_eq!(edge.2[0], around.2[0]);
    let before = Instant::now();
    let page = repo
        .playlist_order_page(&other, station, next.occurrence, 9996, 12)
        .await
        .unwrap();
    let read = before.elapsed();
    assert_eq!((page.0, page.1, page.2.len()), (9996, false, 4));
    assert_eq!(page.2[3].1, "10000 · Echo");
    assert!(
        repo.playlist_programme(
            &other,
            station,
            C::Pick(next.occurrence, entry(99).await),
            &[]
        )
        .await
        .unwrap()
        .is_none()
    );
    let back = resolve(C::Previous(next.occurrence)).await;
    assert_eq!(back.entry, head.entry);
    let before = Instant::now();
    let last = resolve(C::Pick(back.occurrence, page.2[3].0)).await;
    let seek = before.elapsed();
    assert!(last.previous && !last.next);
    assert_eq!(last.entry, entry(9999).await);
    let late_join = repo
        .playlist_programme(&other, station, C::Current(last.occurrence), &[])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            late_join.entry,
            late_join.target,
            late_join.previous,
            late_join.next
        ),
        (last.entry, last.target, true, false)
    );
    let old = Seat {
        order: None,
        login: Uuid::new_v4(),
        station,
        occurrence: last.occurrence,
        checkpoint: true,
    };
    let prior = repo
        .open_playlist(&listener, &ticket(station, &last), old)
        .await
        .unwrap();
    let (save, proof) = receipt(&prior, 4000, 4000, 0);
    repo.save_screen(&listener, &save, Some(&proof), Some(old))
        .await
        .unwrap();
    let fresh = repo
        .playlist_programme(&other, station, C::Start, &[])
        .await
        .unwrap()
        .unwrap();
    assert_eq!((fresh.entry, fresh.position_ms), (last.entry, 4000));
    let seat = Seat {
        order: None,
        login: Uuid::new_v4(),
        station,
        occurrence: fresh.occurrence,
        checkpoint: true,
    };
    let plan = repo
        .open_playlist(&other, &ticket(station, &fresh), seat)
        .await
        .unwrap();
    let (save, proof) = receipt(&plan, 9000, 5000, 0);
    repo.save_screen(&other, &save, Some(&proof), Some(seat))
        .await
        .unwrap();
    let (late, evidence) = receipt(&prior, 6800, 6800, 1);
    repo.save_screen(&listener, &late, Some(&evidence), Some(old))
        .await
        .unwrap();
    sqlx::query("UPDATE catalog_playlist_runs SET touched_at=transaction_timestamp()-interval '5 minutes' WHERE occurrence=$1")
        .bind(last.occurrence).execute(&pool).await.unwrap();
    let final_group = resolve(C::Start).await;
    assert_eq!(
        (final_group.entry, final_group.position_ms),
        (last.entry, 9000)
    );
    let stale = repo
        .playlist_programme(
            &listener,
            station,
            C::Current(last.occurrence),
            &[],
        )
        .await;
    assert!(stale.is_err());
    assert_eq!(
        resolve(C::Current(fresh.occurrence)).await.entry,
        last.entry
    );
    eprintln!(
        "playlist 10000 entries: start {start:?}, skip 131 missing {skip:?}, last page {read:?}, confirmed pick {seek:?}"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_own_devices_adopt_only_the_acknowledged_queue_and_keep_shuffle_repeats_and_credit(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "listener").await;
    let other = account(&pool, "another").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let a = item(&pool, lib, ItemKind::Recording, "A").await;
    let b = item(&pool, lib, ItemKind::Recording, "B").await;
    for t in [a, b] {
        let cut = edition(&pool, t).await;
        rendition(&pool, t, cut, Content::Audio, &[PartId::generate()]).await;
    }
    let order = QueueOrder {
        items: vec![a.item, b.item, a.item],
        original: vec![2, 0, 1],
    };
    let origin = repo
        .open(&owner, &open(a, Presentation::Audio))
        .await
        .unwrap();
    let lease = origin.lease.as_ref().unwrap().id;
    let id = Uuid::new_v4();
    let content = Uuid::new_v4();
    let remember = |sequence, repeat| QueueAction::Remember {
        id,
        lease,
        content,
        sequence,
        at: 2,
        repeat,
        order: Some(order.clone()),
    };
    repo.play_queue(&owner, lib, &remember(1, QueueRepeat::One))
        .await
        .unwrap();
    let old = listening_station(id, lease, 1);
    let (start, evidence) = receipt(&origin, 15_000, 15_000, 0);
    repo.save_playback(&owner, &start, Some(&evidence))
        .await
        .unwrap();
    // Cancel a pending admission. A subsequent edit revokes that target.
    let stale = repo
        .playlist_programme(&owner, old, C::Start, &[])
        .await
        .unwrap()
        .unwrap();
    repo.play_queue(&owner, lib, &remember(2, QueueRepeat::All))
        .await
        .unwrap();
    assert!(
        repo.playlist_programme(&owner, old, C::Current(stale.occurrence), &[])
            .await
            .is_err()
    );
    let station = listening_station(id, lease, 2);
    let resolve = async |change| {
        repo.playlist_programme(&owner, station, change, &[])
            .await
            .unwrap()
            .unwrap()
    };
    assert!(
        repo.playlist_programme(&other, station, C::Start, &[])
            .await
            .is_err()
    );
    let first = resolve(C::Start).await;
    assert!(
        first.personal_queue && !first.shared && first.next && first.previous
    );
    assert_eq!(first.target, a);
    assert!(
        repo.playlist_programme(
            &owner,
            station,
            C::Next(first.occurrence),
            std::slice::from_ref(&other)
        )
        .await
        .is_err()
    );
    let page = repo
        .playlist_order_page(&owner, station, first.occurrence, 0, 3)
        .await
        .unwrap();
    assert_eq!(page.2[2].0, first.entry);
    assert_ne!(page.2[0].0, first.entry);
    let join = async |p: &PlaylistProgramme,
                      checkpoint: bool,
                      position: u64,
                      elapsed: u64| {
        let seat = Seat {
            order: None,
            station,
            login: Uuid::new_v4(),
            occurrence: p.occurrence,
            checkpoint,
        };
        let ticket = ticket(station, p);
        assert!(repo.open_playlist(&other, &ticket, seat).await.is_err());
        let playing = repo.open_playlist(&owner, &ticket, seat).await.unwrap();
        let (sample, evidence) = receipt(&playing, position, elapsed, 0);
        repo.save_screen(&owner, &sample, Some(&evidence), Some(seat))
            .await
            .unwrap();
    };
    join(&first, true, 22_000, 7_000).await;
    join(&first, false, 33_000, 11_000).await;
    assert!(
        repo.play_queue(&owner, lib, &remember(3, QueueRepeat::Off))
            .await
            .is_err()
    );
    assert!(
        repo.playlist_programme(&owner, station, C::Start, &[])
            .await
            .is_err()
    );
    let saved = async || {
        let QueueResponse::Window(q) = repo
            .play_queue(&owner, lib, &QueueAction::Latest)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(q.synchronized);
        assert_eq!(q.original, order.original);
        assert_eq!(q.repeat, QueueRepeat::All);
        (q.at, q.position_ms)
    };
    assert_eq!(saved().await, (2, Some(22_000)));
    let plays = async || {
        sqlx::query_scalar::<_,i64>("SELECT plays FROM catalog_viewers WHERE account_id=$1 AND item_id=$2")
        .bind(owner.account_id()).bind(a.item.0).fetch_one(&pool).await.unwrap()
    };
    assert_eq!(plays().await, 1);
    let next = resolve(C::Finished(first.occurrence)).await;
    assert_eq!((next.target, next.entry), (a, page.2[0].0));
    assert_ne!(next.occurrence, first.occurrence);
    assert_eq!(saved().await, (0, Some(0)));
    join(&next, true, 24_000, 24_000).await;
    assert_eq!(plays().await, 2);
    assert_eq!(saved().await, (0, Some(24_000)));
    let back = resolve(C::Previous(next.occurrence)).await;
    assert_eq!(back.entry, first.entry);
    assert_eq!(saved().await, (2, Some(0)));
    assert!(
        repo.playlists(&owner, lib, &A::Index { after: None })
            .await
            .unwrap()
            .lists
            .is_empty()
    );

    // Repeat one applies at natural end, but never swallows a manual skip.
    let own = repo
        .open(&owner, &open(b, Presentation::Audio))
        .await
        .unwrap();
    let key = Uuid::new_v4();
    let source = own.lease.unwrap().id;
    let one = QueueAction::Remember {
        id: key,
        lease: source,
        content: Uuid::new_v4(),
        sequence: 1,
        at: 1,
        repeat: QueueRepeat::One,
        order: Some(order.clone()),
    };
    repo.play_queue(&owner, lib, &one).await.unwrap();
    let personal = listening_station(key, source, 1);
    let repeat = async |change| {
        repo.playlist_programme(&owner, personal, change, &[])
            .await
            .unwrap()
            .unwrap()
    };
    let begin = repeat(C::Start).await;
    repo.open_playlist(
        &owner,
        &ticket(personal, &begin),
        Seat {
            order: None,
            station: personal,
            login: Uuid::new_v4(),
            occurrence: begin.occurrence,
            checkpoint: true,
        },
    )
    .await
    .unwrap();
    let again = repeat(C::Finished(begin.occurrence)).await;
    assert_eq!((again.entry, again.target), (begin.entry, b));
    assert_ne!(again.occurrence, begin.occurrence);
    let manual = repeat(C::Next(again.occurrence)).await;
    assert_eq!(manual.target, a);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_leases_are_exact_and_count_once_per_account(pool: PgPool) {
    use ferrex_core::database::repositories::catalog::OrderDelivery;
    let lib = library(&pool, LibraryFamily::Music).await;
    let a = account(&pool, "first").await;
    let b = account(&pool, "second").await;
    let target = item(&pool, lib, ItemKind::Recording, "Track").await;
    let cut = edition(&pool, target).await;
    let rendition =
        rendition(&pool, target, cut, Content::Audio, &[PartId::generate()])
            .await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let mut request = open(target, Presentation::Audio);
    request.rendition = Some(rendition);
    let plan = repo.open(&a, &request).await.unwrap();
    let file = playlist_file(&plan.manifest).unwrap();
    let station = Uuid::new_v4();
    for record_history in [false, true] {
        let occurrence = Uuid::new_v4();
        let ticket = PlaylistOpen {
            station,
            occurrence,
            file,
            request: request.clone(),
        };
        for who in [&a, &b, &a] {
            let seat = Seat {
                station,
                occurrence,
                login: Uuid::new_v4(),
                checkpoint: false,
                order: Some(OrderDelivery {
                    prior_session: None,
                    target,
                    rendition,
                    file,
                    record_history,
                }),
            };
            let mut wrong = ticket.clone();
            wrong.file = Uuid::new_v4();
            assert!(repo.open_playlist(who, &wrong, seat).await.is_err());
            let opened = repo.open_playlist(who, &ticket, seat).await.unwrap();
            let (save, evidence) = receipt(&opened, 24000, 24000, 0);
            assert!(
                repo.save_screen(who, &save, Some(&evidence), None)
                    .await
                    .is_err()
            );
            assert!(
                repo.save_screen(
                    who,
                    &save,
                    Some(&evidence),
                    Some(Seat {
                        login: Uuid::new_v4(),
                        ..seat
                    })
                )
                .await
                .is_err()
            );
            repo.save_screen(who, &save, Some(&evidence), Some(seat))
                .await
                .unwrap();
            repo.save_screen(who, &save, Some(&evidence), Some(seat))
                .await
                .unwrap();
        }
        let n:i64=sqlx::query_scalar("SELECT count(*) FROM catalog_history WHERE session_id=$1 AND counted_at IS NOT NULL")
            .bind(occurrence).fetch_one(&pool).await.unwrap();
        assert_eq!(n, if record_history { 2 } else { 0 });
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_positions WHERE item_id=$1",
    )
    .bind(target.item.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_adopts_only_its_owners_authorized_listen(pool: PgPool) {
    use ferrex_core::database::repositories::catalog::OrderDelivery;
    let library = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "owner").await;
    let guest = account(&pool, "guest").await;
    let target = item(&pool, library, ItemKind::Recording, "Opening").await;
    let edition = edition(&pool, target).await;
    let rendition = rendition(
        &pool,
        target,
        edition,
        Content::Audio,
        &[PartId::generate()],
    )
    .await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let mut request = open(target, Presentation::Audio);
    request.rendition = Some(rendition);
    let plan = repo.open(&owner, &request).await.unwrap();
    let (save, proof) = receipt(&plan, 22000, 22000, 0);
    repo.save_playback(&owner, &save, Some(&proof))
        .await
        .unwrap();
    let op = save.operation_id;
    assert!(
        repo.group_credit(&guest, target, rendition.0, op)
            .await
            .is_err()
    );
    assert!(
        repo.group_credit(&owner, target, Uuid::new_v4(), op)
            .await
            .is_err()
    );
    let session = repo
        .group_credit(&owner, target, rendition.0, op)
        .await
        .unwrap();
    assert_eq!(session, proof.lease);
    let file = playlist_file(&plan.manifest).unwrap();
    let station = Uuid::new_v4();
    let occurrence = Uuid::new_v4();
    let ticket = PlaylistOpen {
        station,
        occurrence,
        file,
        request,
    };
    let seat = Seat {
        station,
        occurrence,
        login: Uuid::new_v4(),
        checkpoint: false,
        order: Some(OrderDelivery {
            target,
            rendition,
            file,
            record_history: true,
            prior_session: Some(session),
        }),
    };
    let plan = repo.open_playlist(&owner, &ticket, seat).await.unwrap();
    let (save, proof) = receipt(&plan, 24000, 2000, 0);
    repo.save_screen(&owner, &save, Some(&proof), Some(seat))
        .await
        .unwrap();
    let samples:Vec<i64>=sqlx::query_scalar("SELECT played_ms FROM catalog_history WHERE account_id=$1 AND counted_at IS NOT NULL")
        .bind(owner.account_id()).fetch_all(&pool).await.unwrap();
    assert_eq!(samples, [24000]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_invitation_requires_the_owners_exact_paged_play(
    pool: PgPool,
) {
    let music = library(&pool, LibraryFamily::Music).await;
    let movies = library(&pool, LibraryFamily::Movies).await;
    let song = item(&pool, music, ItemKind::Recording, "Audio").await;
    let film = item(&pool, movies, ItemKind::Movie, "Film").await;
    let owner = account(&pool, "owner").await;
    let guest = account(&pool, "guest").await;
    let repo = PostgresCatalogRepository::new(pool);
    let entries: Vec<_> = (0..=ORDER_WINDOW)
        .map(|i| PlayEntry {
            occurrence: Uuid::new_v4(),
            target: if i == ORDER_WINDOW {
                PlayTarget {
                    reference: film,
                    kind: QueueMedia::Movie,
                    version: None,
                }
            } else {
                PlayTarget::catalog(song)
            },
            start: EntryStart::Beginning,
            block: None,
            source_entry: None,
            priority: false,
        })
        .collect();
    let play = Uuid::new_v4();
    let id = Uuid::new_v4();
    let order = WorkingOrder {
        id,
        original: entries.iter().rev().map(|e| e.occurrence).collect(),
        cursor: Some(PlayCursor {
            occurrence: entries[ORDER_WINDOW].occurrence,
            play,
            position_ms: 1200,
            finished: false,
        }),
        entries,
        source: None,
        repeat: QueueRepeat::All,
        blocks: Vec::new(),
    };
    let store = OrderAction::Store {
        change: Uuid::new_v4(),
        output: Uuid::new_v4(),
        expected: 0,
        order: order.clone(),
        active: true,
    };
    assert_eq!(
        repo.working_order(&owner, store).await.unwrap(),
        OrderReply::Stored { revision: 1 }
    );
    assert!(repo.group_order(&guest, id, 1, play).await.is_err());
    assert!(repo.group_order(&owner, id, 2, play).await.is_err());
    assert!(
        repo.group_order(&owner, id, 1, Uuid::new_v4())
            .await
            .is_err()
    );
    assert_eq!(repo.group_order(&owner, id, 1, play).await.unwrap(), order);
    let disabled = repo.with_features(Default::default());
    assert!(disabled.group_order(&owner, id, 1, play).await.is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_listing_rechecks_native_readership_and_revision(
    pool: PgPool,
) {
    use ferrex_core::api::types::collections::CollectionId;
    let a = account(&pool, "collection-owner").await;
    let b = account(&pool, "collection-reader").await;
    let id = CollectionId::new();
    let repo = PostgresCatalogRepository::new(pool.clone())
        .with_features(Default::default());
    let rev: i64 = sqlx::query_scalar("INSERT INTO ferrex.collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility,presentation) VALUES($1,$2,'Group','user',$3,'manual','manual','private','grid') RETURNING revision")
        .bind(id.0).bind(id.stable_key()).bind(a.account_id()).fetch_one(&pool).await.unwrap();
    assert!(
        repo.group_listing(&a, a.account_id(), id.0, Some(rev))
            .await
            .is_err()
    );
    let rev: i64 = sqlx::query_scalar("UPDATE ferrex.collection_definitions SET visibility='shared' WHERE id=$1 RETURNING revision")
        .bind(id.0).fetch_one(&pool).await.unwrap();
    assert!(
        repo.group_listing(&b, a.account_id(), id.0, Some(rev))
            .await
            .is_err()
    );
    sqlx::query("INSERT INTO ferrex.collection_recipients(collection_id,user_id) VALUES ($1,$2)")
        .bind(id.0).bind(b.account_id()).execute(&pool).await.unwrap();
    assert!(
        repo.group_listing(&b, a.account_id(), id.0, Some(rev))
            .await
            .is_ok()
    );
    assert!(
        repo.group_listing(&b, b.account_id(), id.0, Some(rev))
            .await
            .is_ok()
    );
    assert!(
        repo.group_listing(&b, a.account_id(), id.0, Some(rev + 1))
            .await
            .is_err()
    );
    sqlx::query(
        "DELETE FROM ferrex.collection_recipients WHERE collection_id=$1",
    )
    .bind(id.0)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        repo.group_listing(&b, a.account_id(), id.0, Some(rev))
            .await
            .is_err()
    );
    assert!(
        repo.group_listing(&a, b.account_id(), id.0, Some(rev))
            .await
            .is_err()
    );
}
