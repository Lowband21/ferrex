//! Poster Demand Engine (Planner)
//!
//! This module defines types and a minimal launcher for the demand planner.
//! Coalesces UI snapshots, computes desired requests, and pushes them to the
//! image service with appropriate priorities.

use ferrex_core::player_prelude::{
    BackdropSize, EpisodeSize, ImageRequest, ImageSize, PosterSize, Priority,
    ProfileSize,
};
use uuid::Uuid;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

use super::image_service::UnifiedImageService;

/// Optional context for non-grid imagery (e.g., hero/backdrop/cast).
#[derive(Debug, Clone, Default)]
pub struct DemandContext {
    overrides: HashMap<Uuid, DemandRequestKind>,
}

impl DemandContext {
    /// Record an explicit image request mapping for a given media id.
    pub fn override_request(&mut self, id: Uuid, kind: DemandRequestKind) {
        self.overrides.insert(id, kind);
    }

    /// Look up an explicit request override.
    pub fn request_kind(&self, id: &Uuid) -> Option<&DemandRequestKind> {
        self.overrides.get(id)
    }
}

/// Specific image request instructions used to override the default poster mapping.
#[derive(Debug, Clone)]
pub enum DemandRequestKind {
    Poster { size: PosterSize },
    Backdrop { size: BackdropSize },
    EpisodeStill { size: EpisodeSize },
    Profile { size: ProfileSize },
}

/// Snapshot of current demand produced by UI layer.
#[derive(Debug, Clone)]
pub struct DemandSnapshot {
    pub visible_ids: Vec<Uuid>,
    pub prefetch_ids: Vec<Uuid>,
    pub background_ids: Vec<Uuid>,
    pub timestamp: std::time::Instant,
    pub context: Option<DemandContext>,
    pub poster_size: PosterSize,
}

/// Handle to send snapshots to the planner.
#[derive(Debug, Clone)]
pub struct PlannerHandle {
    tx: mpsc::UnboundedSender<DemandSnapshot>,
}

impl PlannerHandle {
    pub fn send(&self, snapshot: DemandSnapshot) {
        let _ = self.tx.send(snapshot);
    }
}

/// Start the planner task.
pub fn start_planner(
    image_service: Arc<UnifiedImageService>,
) -> (PlannerHandle, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<DemandSnapshot>();
    let handle = PlannerHandle { tx };

    let join = tokio::spawn(async move {
        loop {
            // Drain all pending snapshots and process them as a single union
            let first = rx.recv().await;
            let Some(first_snap) = first else { break };
            let mut snapshots = Vec::with_capacity(4);
            snapshots.push(first_snap);
            while let Ok(next) = rx.try_recv() {
                snapshots.push(next);
            }

            // Build a union of desired requests across all drained snapshots,
            // preserving insertion order and upgrading priorities when repeated.
            let mut union_desired: Vec<(ImageRequest, Priority)> = Vec::new();
            let mut positions: HashMap<ImageRequest, usize> = HashMap::new();
            let mut total_visible = 0usize;
            let mut total_prefetch = 0usize;
            let mut total_background = 0usize;

            // Helper to insert/upgrade priority while preserving order
            let push_or_update =
                |req: ImageRequest,
                 prio: Priority,
                 out: &mut Vec<(ImageRequest, Priority)>,
                 pos: &mut HashMap<ImageRequest, usize>| {
                    if let Some(i) = pos.get(&req) {
                        if prio.weight() > out[*i].1.weight() {
                            out[*i].1 = prio;
                        }
                    } else {
                        pos.insert(req.clone(), out.len());
                        out.push((req, prio));
                    }
                };

            for snap in snapshots.iter() {
                total_visible += snap.visible_ids.len();
                total_prefetch += snap.prefetch_ids.len();
                total_background += snap.background_ids.len();

                let desired = build_desired_set(
                    snap.visible_ids.iter().copied(),
                    snap.prefetch_ids.iter().copied(),
                    snap.background_ids.iter().copied(),
                    snap.poster_size,
                    snap.context.as_ref(),
                );

                for (req, prio) in desired.into_iter() {
                    push_or_update(
                        req,
                        prio,
                        &mut union_desired,
                        &mut positions,
                    );
                }
            }

            // Proceed with existing planner logic against the union of desired requests
            let desired_requests =
                apply_desired(&image_service, &union_desired);

            log::trace!(
                "Planner snapshots processed (union) (visible_total={}, prefetch_total={}, background_total={}, desired_unique={})",
                total_visible,
                total_prefetch,
                total_background,
                desired_requests.len()
            );
        }
    });

    (handle, join)
}

/// Apply one coalesced desired set to the image service: request everything
/// not yet loaded, cancel stale in-flight work when saturated, and trim stale
/// queued work. Returns the desired request set.
///
/// "Already loaded" is answered by a point lookup per desired request (at most
/// ~96 per tick) instead of cloning every loaded entry of the whole cache into
/// a set each tick. Requests, cancellations and trims are decided exactly as
/// before; the lookup simply happens per request rather than at snapshot time.
fn apply_desired(
    image_service: &UnifiedImageService,
    union_desired: &[(ImageRequest, Priority)],
) -> HashSet<ImageRequest> {
    let state = image_service.snapshot_state();
    let mut desired_requests: HashSet<ImageRequest> =
        HashSet::with_capacity(union_desired.len());
    let mut window = Vec::new();
    for (req, prio) in union_desired.iter() {
        desired_requests.insert(req.clone());
        if !image_service.is_loaded(req) {
            window.push(req.clone().with_priority(*prio));
        }
    }
    image_service.request_images(window);

    const CANCELLATION_GRACE_MS: u64 = 150;
    const MAX_CANCEL_PER_TICK: usize = 6;

    if state.in_flight >= image_service.max_concurrent() {
        let mut cancelled = 0usize;
        for req in &state.loading {
            if desired_requests.contains(req) {
                continue;
            }
            if let Some(started) = image_service.loading_started_at(req)
                && started.elapsed()
                    >= Duration::from_millis(CANCELLATION_GRACE_MS)
                && image_service.cancel_inflight(req)
            {
                cancelled += 1;
                log::warn!("Planner cancelled in-flight request {:?}", req.iid);
                if cancelled >= MAX_CANCEL_PER_TICK {
                    log::warn!(
                        "Hit max cancel per tick bound {}",
                        MAX_CANCEL_PER_TICK
                    );
                    break;
                }
            }
        }
    }

    let mut trimmed = 0usize;
    for req in &state.queued {
        if desired_requests.contains(req) {
            continue;
        }
        if image_service.remove_from_queue(req) {
            trimmed += 1;
        }
    }
    if trimmed > 0 {
        log::trace!("Planner trimmed {} queued requests", trimmed);
    }

    desired_requests
}

/// Helper to map media IDs to ImageRequests with the desired priority.
/// Note: This does not interact with services; it only computes the set.
pub fn build_desired_set(
    visible_ids: impl IntoIterator<Item = Uuid>,
    prefetch_ids: impl IntoIterator<Item = Uuid>,
    background_ids: impl IntoIterator<Item = Uuid>,
    poster_size: PosterSize,
    context: Option<&DemandContext>,
) -> Vec<(ImageRequest, Priority)> {
    let mut out: Vec<(ImageRequest, Priority)> = Vec::new();
    let mut positions: HashMap<ImageRequest, usize> = HashMap::new();

    // Helper closure to insert or upgrade priority while preserving order.
    let push_or_update =
        |req: ImageRequest,
         prio: Priority,
         out: &mut Vec<(ImageRequest, Priority)>,
         positions: &mut HashMap<ImageRequest, usize>| {
            if let Some(existing) = positions.get(&req) {
                if prio.weight() > out[*existing].1.weight() {
                    out[*existing].1 = prio;
                }
            } else {
                positions.insert(req.clone(), out.len());
                out.push((req, prio));
            }
        };

    // Visible → Visible priority
    let visible_list: Vec<Uuid> = visible_ids.into_iter().collect();
    if !visible_list.is_empty() {
        let center = visible_list.len() / 2;
        let mut indexed: Vec<(usize, Uuid)> =
            visible_list.into_iter().enumerate().collect();
        indexed.sort_by_key(|(idx, _)| idx.abs_diff(center));
        for (_idx, id) in indexed {
            let req = resolve_image_request(id, poster_size, context);
            push_or_update(req, Priority::Visible, &mut out, &mut positions);
        }
    }

    // Prefetch → Preload priority (do not override Visible if already set)
    for id in prefetch_ids {
        let req = resolve_image_request(id, poster_size, context);
        push_or_update(req, Priority::Preload, &mut out, &mut positions);
    }

    // Background → Background priority (lowest tier)
    for id in background_ids {
        let req = resolve_image_request(id, poster_size, context);
        push_or_update(req, Priority::Background, &mut out, &mut positions);
    }

    out
}

fn resolve_image_request(
    id: Uuid,
    poster_size: PosterSize,
    context: Option<&DemandContext>,
) -> ImageRequest {
    if let Some(ctx) = context
        && let Some(kind) = ctx.request_kind(&id)
    {
        return match kind {
            DemandRequestKind::Poster { size } => {
                ImageRequest::new(id, ImageSize::Poster(*size))
            }
            DemandRequestKind::Backdrop { size } => {
                ImageRequest::new(id, ImageSize::Backdrop(*size))
            }
            DemandRequestKind::EpisodeStill { size } => {
                ImageRequest::new(id, ImageSize::Thumbnail(*size))
            }
            DemandRequestKind::Profile { size } => {
                ImageRequest::new(id, ImageSize::Profile(*size))
            }
        };
    }

    ImageRequest::new(id, ImageSize::Poster(poster_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uuid(idx: u128) -> Uuid {
        Uuid::from_u128(idx)
    }

    fn poster(idx: u128) -> ImageRequest {
        ImageRequest::new(uuid(idx), ImageSize::Poster(PosterSize::W185))
    }

    /// The pre-change planner tick, verbatim except that the cloned loaded set
    /// comes from `loaded_requests_for_tests` (the former snapshot loop).
    fn apply_desired_reference(
        image_service: &UnifiedImageService,
        union_desired: &[(ImageRequest, Priority)],
    ) -> HashSet<ImageRequest> {
        let state = image_service.snapshot_state();
        let loaded = image_service.loaded_requests_for_tests();
        let mut desired_requests: HashSet<ImageRequest> =
            HashSet::with_capacity(union_desired.len());
        for (req, prio) in union_desired.iter() {
            desired_requests.insert(req.clone());
            if loaded.contains(req) {
                continue;
            }
            image_service.request_image(req.clone().with_priority(*prio));
        }

        const CANCELLATION_GRACE_MS: u64 = 150;
        const MAX_CANCEL_PER_TICK: usize = 6;

        if state.in_flight >= image_service.max_concurrent() {
            let mut cancelled = 0usize;
            for req in &state.loading {
                if desired_requests.contains(req) {
                    continue;
                }
                if let Some(started) = image_service.loading_started_at(req)
                    && started.elapsed()
                        >= Duration::from_millis(CANCELLATION_GRACE_MS)
                    && image_service.cancel_inflight(req)
                {
                    cancelled += 1;
                    if cancelled >= MAX_CANCEL_PER_TICK {
                        break;
                    }
                }
            }
        }

        for req in &state.queued {
            if desired_requests.contains(req) {
                continue;
            }
            image_service.remove_from_queue(req);
        }

        desired_requests
    }

    type CancelReceivers = Vec<(u128, tokio::sync::oneshot::Receiver<()>)>;

    /// 5k loaded entries, 4 saturating in-flight loads (7000-7003) with
    /// cancel receivers, plus 9 in-flight loads beyond the per-tick cancel
    /// bound when `extra_inflight` is set.
    fn seeded_service(
        extra_inflight: bool,
    ) -> (
        UnifiedImageService,
        CancelReceivers,
        tokio::sync::mpsc::UnboundedReceiver<()>,
    ) {
        let (svc, wake) = UnifiedImageService::new(4);
        svc.set_ram_max_bytes(
            ferrex_player_foundation::units::ByteSize::from_bytes(u64::MAX / 2),
        );
        let handle =
            iced::widget::image::Handle::from_rgba(1, 1, vec![0, 0, 0, 0]);
        for i in 0..5_000 {
            svc.mark_loaded(&poster(i), handle.clone(), 4);
        }
        let inflight_end = if extra_inflight { 7_013 } else { 7_004 };
        let mut cancel_rx = Vec::new();
        for i in 7_000..inflight_end {
            svc.mark_loading(&poster(i));
            let (tx, rx) = tokio::sync::oneshot::channel();
            svc.register_inflight_cancel(&poster(i), tx);
            cancel_rx.push((i, rx));
        }
        (svc, cancel_rx, wake)
    }

    fn mixed_desired() -> Vec<(ImageRequest, Priority)> {
        let visible: Vec<Uuid> = (0..24)
            .chain(5_000..5_024)
            .chain(std::iter::once(7_000))
            .map(uuid)
            .collect();
        let prefetch: Vec<Uuid> =
            (24..48).chain(5_024..5_048).map(uuid).collect();
        build_desired_set(
            visible,
            prefetch,
            Vec::<Uuid>::new(),
            PosterSize::W185,
            None,
        )
    }

    fn sorted(set: HashSet<ImageRequest>) -> Vec<(Uuid, String)> {
        let mut v: Vec<_> = set
            .into_iter()
            .map(|r| (r.iid, format!("{:?}", r.size)))
            .collect();
        v.sort();
        v
    }

    /// Takes the receivers whose load was cancelled since the last call.
    fn drain_cancelled(rx: &mut CancelReceivers) -> Vec<u128> {
        let mut out = Vec::new();
        rx.retain_mut(|(i, r)| {
            if r.try_recv().is_ok() {
                out.push(*i);
                false
            } else {
                true
            }
        });
        out
    }

    #[test]
    fn planner_tick_matches_pre_change_reference_on_large_loaded_cache() {
        for extra_inflight in [false, true] {
            let (new_svc, mut new_rx, _new_wake) =
                seeded_service(extra_inflight);
            let (ref_svc, mut ref_rx, _ref_wake) =
                seeded_service(extra_inflight);
            // One sleep past the cancellation grace window for both.
            std::thread::sleep(Duration::from_millis(160));
            for svc in [&new_svc, &ref_svc] {
                for i in 9_000..9_010 {
                    svc.request_image(poster(i));
                }
            }
            let desired = mixed_desired();

            for tick in 0..2 {
                let new_desired = apply_desired(&new_svc, &desired);
                let ref_desired = apply_desired_reference(&ref_svc, &desired);
                assert_eq!(sorted(new_desired), sorted(ref_desired));

                let new_state = new_svc.snapshot_state();
                let ref_state = ref_svc.snapshot_state();
                assert_eq!(
                    sorted(new_state.queued),
                    sorted(ref_state.queued),
                    "queued differs (tick {tick}, extra={extra_inflight})"
                );
                assert_eq!(
                    sorted(new_state.loading),
                    sorted(ref_state.loading),
                    "loading differs (tick {tick}, extra={extra_inflight})"
                );
                assert_eq!(new_state.in_flight, ref_state.in_flight);
                assert_eq!(new_state.queue_depth, ref_state.queue_depth);
                assert_eq!(new_svc.queue_len(), ref_svc.queue_len());
                assert_eq!(
                    sorted(new_svc.loaded_requests_for_tests()),
                    sorted(ref_svc.loaded_requests_for_tests())
                );

                let new_cancelled = drain_cancelled(&mut new_rx);
                let ref_cancelled = drain_cancelled(&mut ref_rx);
                if extra_inflight {
                    // Over the per-tick bound, which stale loads get cancelled
                    // follows HashSet iteration order (random per set, before
                    // and after); the bound and never-cancel-desired hold.
                    assert_eq!(new_cancelled.len(), 6, "tick {tick}");
                    assert_eq!(ref_cancelled.len(), 6, "tick {tick}");
                    assert!(!new_cancelled.contains(&7_000));
                } else {
                    assert_eq!(new_cancelled, ref_cancelled, "tick {tick}");
                    let expected: Vec<u128> = if tick == 0 {
                        vec![7_001, 7_002, 7_003]
                    } else {
                        vec![]
                    };
                    assert_eq!(new_cancelled, expected);
                }
            }
        }
    }

    #[test]
    fn planner_tick_with_large_loaded_cache_requests_cancels_and_trims_as_before()
     {
        let (svc, _wake) = UnifiedImageService::new(4);
        svc.set_ram_max_bytes(
            ferrex_player_foundation::units::ByteSize::from_bytes(u64::MAX / 2),
        );
        let handle =
            iced::widget::image::Handle::from_rgba(1, 1, vec![0, 0, 0, 0]);
        for i in 0..5_000 {
            svc.mark_loaded(&poster(i), handle.clone(), 4);
        }
        // Saturated in-flight work: three stale, one still desired.
        let mut cancel_rx = Vec::new();
        for i in 7_000..7_004 {
            svc.mark_loading(&poster(i));
            let (tx, rx) = tokio::sync::oneshot::channel();
            svc.register_inflight_cancel(&poster(i), tx);
            cancel_rx.push((i, rx));
        }
        std::thread::sleep(Duration::from_millis(160));
        // Stale queued work outside the desired window.
        for i in 9_000..9_010 {
            svc.request_image(poster(i));
        }

        let visible: Vec<Uuid> = (0..24)
            .chain(5_000..5_024)
            .chain(std::iter::once(7_000))
            .map(uuid)
            .collect();
        let prefetch: Vec<Uuid> =
            (24..48).chain(5_024..5_048).map(uuid).collect();
        let desired = build_desired_set(
            visible,
            prefetch,
            Vec::<Uuid>::new(),
            PosterSize::W185,
            None,
        );
        let desired_set = apply_desired(&svc, &desired);
        assert_eq!(desired_set.len(), 97);

        // Exactly the unloaded desired requests are queued; loaded entries are
        // never re-requested and stale queued work is trimmed.
        for i in 0..5_000 {
            assert!(!svc.is_queued(&poster(i)), "loaded {i} re-requested");
            assert!(svc.is_loaded(&poster(i)));
        }
        for i in 5_000..5_048 {
            assert!(svc.is_queued(&poster(i)), "unloaded desired {i} missing");
        }
        for i in 9_000..9_010 {
            assert!(!svc.is_queued(&poster(i)), "stale queued {i} kept");
        }
        assert_eq!(svc.queue_len(), 48);

        // Only stale in-flight requests past the grace window are cancelled.
        let cancelled: Vec<u128> = cancel_rx
            .into_iter()
            .filter_map(|(i, mut rx)| rx.try_recv().is_ok().then_some(i))
            .collect();
        assert_eq!(cancelled, vec![7_001, 7_002, 7_003]);

        // A repeated tick is idempotent.
        apply_desired(&svc, &desired);
        assert_eq!(svc.queue_len(), 48);
    }

    #[test]
    fn build_desired_set_prioritizes_center_first() {
        let visible = vec![uuid(1), uuid(2), uuid(3), uuid(4)];
        let desired = build_desired_set(
            visible.clone(),
            Vec::<Uuid>::new(),
            Vec::<Uuid>::new(),
            PosterSize::W185,
            None,
        );
        let order: Vec<Uuid> = desired.iter().map(|(req, _)| req.iid).collect();
        assert_eq!(order, vec![uuid(3), uuid(2), uuid(4), uuid(1)]);
        assert!(
            desired
                .iter()
                .all(|(_req, prio)| matches!(prio, Priority::Visible))
        );
    }

    #[test]
    fn prefetch_duplicate_does_not_downgrade_visible() {
        let id = uuid(10);
        let desired = build_desired_set(
            vec![id],
            vec![id],
            Vec::<Uuid>::new(),
            PosterSize::W185,
            None,
        );
        assert_eq!(desired.len(), 1);
        assert_eq!(desired[0].1, Priority::Visible);
    }

    #[test]
    fn context_override_supports_poster_sizes() {
        let poster_id = uuid(41);
        let mut context = DemandContext::default();
        context.override_request(
            poster_id,
            DemandRequestKind::Poster {
                size: PosterSize::W342,
            },
        );

        let desired = build_desired_set(
            vec![poster_id],
            Vec::<Uuid>::new(),
            Vec::<Uuid>::new(),
            PosterSize::W185,
            Some(&context),
        );

        assert_eq!(desired.len(), 1);
        let request = &desired[0].0;
        assert_eq!(request.iid, poster_id);
        assert_eq!(request.size, ImageSize::Poster(PosterSize::W342));
        assert_eq!(desired[0].1, Priority::Visible);
    }

    #[test]
    fn context_override_supports_episode_stills() {
        let episode_id = uuid(42);
        let mut context = DemandContext::default();
        context.override_request(
            episode_id,
            DemandRequestKind::EpisodeStill {
                size: EpisodeSize::W512,
            },
        );

        let desired = build_desired_set(
            Vec::<Uuid>::new(),
            vec![episode_id],
            Vec::<Uuid>::new(),
            PosterSize::W185,
            Some(&context),
        );

        assert_eq!(desired.len(), 1);
        let request = &desired[0].0;
        assert_eq!(request.iid, episode_id);
        assert!(matches!(request.size, ImageSize::Thumbnail(_)));
        assert_eq!(desired[0].1, Priority::Preload);
    }

    #[test]
    fn context_override_supports_profile_images() {
        let profile_id = uuid(43);
        let mut context = DemandContext::default();
        context.override_request(
            profile_id,
            DemandRequestKind::Profile {
                size: ProfileSize::W185,
            },
        );

        let desired = build_desired_set(
            Vec::<Uuid>::new(),
            Vec::<Uuid>::new(),
            vec![profile_id],
            PosterSize::W185,
            Some(&context),
        );

        assert_eq!(desired.len(), 1);
        let request = &desired[0].0;
        assert_eq!(request.iid, profile_id);
        assert_eq!(request.size, ImageSize::Profile(ProfileSize::W185));
        assert_eq!(desired[0].1, Priority::Background);
    }

    #[test]
    fn background_ids_are_included_with_lowest_priority() {
        let visible = vec![uuid(1)];
        let prefetch = vec![uuid(2)];
        let background = vec![uuid(3), uuid(4)];

        let desired = build_desired_set(
            visible,
            prefetch,
            background.clone(),
            PosterSize::W185,
            None,
        );

        let background_entries: Vec<(ImageRequest, Priority)> = desired
            .into_iter()
            .filter(|(req, _)| background.contains(&req.iid))
            .collect();

        assert_eq!(background_entries.len(), 2);
        assert!(
            background_entries
                .iter()
                .all(|(_, prio)| matches!(prio, Priority::Background))
        );
    }
}
