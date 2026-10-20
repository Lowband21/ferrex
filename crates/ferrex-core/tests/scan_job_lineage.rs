#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Exact shared-work ownership across late enrollment and worker follow-ups.
use ferrex_core::{
    domain::scan::orchestration::{
        build_root_scan_context,
        job::{
            EnqueueRequest, FolderScanJob, JobId, JobPayload, JobPriority,
            ScanReason,
        },
        persistence::PostgresQueueService,
        queue::QueueService,
    },
    types::{LibraryId, LibraryReference, LibraryType},
};
use sqlx::PgPool;
use std::{collections::HashSet, sync::Arc};
use tokio::sync::Barrier;
use uuid::Uuid;

async fn library(pool: &PgPool) -> LibraryReference {
    let id = LibraryId::new();
    let root = format!("/synthetic/job-lineage/{id}");
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',$3)")
        .bind(id.to_uuid()).bind(format!("lineage-{id}")).bind(vec![root.clone()])
        .execute(pool).await.unwrap();
    LibraryReference {
        id,
        name: "Synthetic lineage".into(),
        library_type: LibraryType::Movies,
        paths: vec![root.into()],
    }
}

fn request(
    lib: &LibraryReference,
    name: &str,
    correlation: Option<Uuid>,
    parent: Option<JobId>,
) -> EnqueueRequest {
    let root = lib.paths[0].to_str().unwrap();
    // The queue graph uses explicit job IDs. Keep each movie context a valid
    // direct library child while giving every graph node a distinct label.
    let name = name.replace('/', "-");
    let mut request = EnqueueRequest::new(
        JobPriority::P1,
        JobPayload::FolderScan(FolderScanJob {
            context: build_root_scan_context(
                lib,
                root,
                format!("{root}/{name}"),
            )
            .unwrap(),
            scan_reason: ScanReason::HotChange,
            enqueue_time: chrono::Utc::now(),
            device_id: None,
        }),
    );
    request.correlation_id = correlation;
    request.parent_job_id = parent;
    request
}

async fn ids(
    queue: &PostgresQueueService,
    correlation: Uuid,
) -> HashSet<JobId> {
    queue
        .durable_job_states(correlation, &[])
        .await
        .unwrap()
        .into_iter()
        .map(|job| job.job_id)
        .collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn late_manual_enrollment_owns_exact_existing_and_future_descendants(
    pool: PgPool,
) {
    let lib = library(&pool).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let old = Uuid::now_v7();
    let manual = Uuid::now_v7();
    let root = queue
        .enqueue(request(&lib, "root", Some(old), None))
        .await
        .unwrap();
    let before = queue
        .enqueue(request(&lib, "root/before", Some(old), Some(root.job_id)))
        .await
        .unwrap();
    let grandchild = queue
        .enqueue(request(
            &lib,
            "root/before/grandchild",
            Some(old),
            Some(before.job_id),
        ))
        .await
        .unwrap();
    let unrelated = queue
        .enqueue(request(&lib, "unrelated", Some(old), None))
        .await
        .unwrap();
    let merged = queue
        .enqueue_many(vec![request(&lib, "root", Some(manual), None)])
        .await
        .unwrap();
    assert_eq!(merged[0].merged_into, Some(root.job_id));
    assert_eq!(
        ids(&queue, manual).await,
        HashSet::from([root.job_id, before.job_id, grandchild.job_id])
    );

    // Simulate a worker retaining its pre-manual lease correlation.
    let after = queue
        .enqueue(request(&lib, "root/after", Some(old), Some(root.job_id)))
        .await
        .unwrap();
    let shared = queue
        .enqueue(request(&lib, "shared", Some(old), None))
        .await
        .unwrap();
    let shared_child = queue
        .enqueue(request(
            &lib,
            "shared/child",
            Some(old),
            Some(shared.job_id),
        ))
        .await
        .unwrap();
    let linked = queue
        .enqueue(request(&lib, "shared", Some(old), Some(root.job_id)))
        .await
        .unwrap();
    assert_eq!(linked.merged_into, Some(shared.job_id));
    let expected = HashSet::from([
        root.job_id,
        before.job_id,
        grandchild.job_id,
        after.job_id,
        shared.job_id,
        shared_child.job_id,
    ]);
    assert_eq!(ids(&queue, manual).await, expected);
    assert!(!ids(&queue, manual).await.contains(&unrelated.job_id));
    let root_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orchestrator_jobs WHERE dedupe_key=$1",
    )
    .bind(&root.dedupe_key)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(root_rows, 1);
    let primary: Option<Uuid> = sqlx::query_scalar(
        "SELECT correlation_id FROM orchestrator_jobs WHERE id=$1",
    )
    .bind(root.job_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(primary, Some(old));
    let later_owner = Uuid::now_v7();
    let single_merge = queue
        .enqueue(request(&lib, "root", Some(later_owner), None))
        .await
        .unwrap();
    assert_eq!(single_merge.merged_into, Some(root.job_id));
    assert_eq!(ids(&queue, later_owner).await, expected);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_followup_publication_and_manual_merge_preserve_enrollment(
    pool: PgPool,
) {
    let lib = library(&pool).await;
    let queue = Arc::new(PostgresQueueService::new(pool).await.unwrap());
    for round in 0..4 {
        let name = format!("root-{round}");
        let root = queue
            .enqueue(request(&lib, &name, None, None))
            .await
            .unwrap();
        let manual = Uuid::now_v7();
        let barrier = Arc::new(Barrier::new(2));
        let child_request =
            request(&lib, &format!("{name}/child"), None, Some(root.job_id));
        let manual_request = request(&lib, &name, Some(manual), None);
        let a = {
            let queue = queue.clone();
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                queue.enqueue(child_request).await.unwrap()
            })
        };
        let b = {
            let queue = queue.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                queue.enqueue_many(vec![manual_request]).await.unwrap()
            })
        };
        let child = a.await.unwrap();
        assert_eq!(b.await.unwrap()[0].merged_into, Some(root.job_id));
        assert_eq!(
            ids(&queue, manual).await,
            HashSet::from([root.job_id, child.job_id])
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn invalid_parent_and_cycle_refuse_without_partial_queue_or_owner_writes(
    pool: PgPool,
) {
    let lib = library(&pool).await;
    let other = library(&pool).await;
    let queue = PostgresQueueService::new(pool.clone()).await.unwrap();
    let root = queue
        .enqueue(request(&lib, "root", None, None))
        .await
        .unwrap();
    assert!(
        queue
            .enqueue(request(&other, "foreign", None, Some(root.job_id)))
            .await
            .is_err()
    );
    assert!(
        queue
            .enqueue(request(&lib, "missing", None, Some(JobId::new())))
            .await
            .is_err()
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orchestrator_jobs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    let child = queue
        .enqueue(request(&lib, "root/child", None, Some(root.job_id)))
        .await
        .unwrap();
    let refused_owner = Uuid::now_v7();
    assert!(
        queue
            .enqueue(request(
                &lib,
                "root",
                Some(refused_owner),
                Some(child.job_id)
            ))
            .await
            .is_err()
    );
    assert!(ids(&queue, refused_owner).await.is_empty());
    let edges: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orchestrator_job_children")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(edges, 1);
}
