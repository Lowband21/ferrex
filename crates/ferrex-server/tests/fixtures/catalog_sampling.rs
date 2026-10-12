//! Frozen independent 60-second debug gate; preserve phases and thresholds.
use anyhow::Result;
use axum_test::TestServer;
use ferrex_core::api::routes::v1;
use ferrex_model::{LibraryId, MediaID, MovieID};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{task::JoinSet, time::Instant};
use uuid::Uuid;

pub fn latency(values: &mut [f64]) -> Value {
    if values.is_empty() {
        return json!({"count":0,"p50_ms":null,"p95_ms":null,"max_ms":null});
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    json!({"count":n,"p50_ms":values[((n-1) as f64*0.5).round() as usize],"p95_ms":values[((n-1) as f64*0.95).round() as usize],"max_ms":values[n-1]})
}
pub async fn independent(
    pool: PgPool,
    server: Arc<TestServer>,
    auth: String,
    library: Uuid,
    committed: Arc<AtomicU64>,
    start: Instant,
) -> Result<Value> {
    // Each endpoint is scheduled independently. All:250ms+3s*i+jitter;
    // cards:600ms+1s*i+jitter. These80 offsets all lie in[0,60s).
    const ALL_JITTER: [i64; 5] = [-60, 40, 0, -30, 70];
    const CARD_JITTER: [i64; 5] = [0, 30, -20, 10, -10];
    let counter_start = committed.load(Ordering::Acquire);
    let utc_start = chrono::Utc::now().timestamp_micros() as f64 / 1_000_000.0
        - start.elapsed().as_secs_f64();
    let mut tasks = JoinSet::new();
    for (endpoint, count, base, period, jitter) in [
        ("all", 20, 250, 3000, &ALL_JITTER),
        ("cards", 60, 600, 1000, &CARD_JITTER),
    ] {
        for i in 0..count {
            let offset = base + period * i as i64 + jitter[i % 5];
            let server = server.clone();
            let auth = auth.clone();
            let pool = pool.clone();
            let committed = committed.clone();
            tasks.spawn(async move {
                tokio::time::sleep_until(start+Duration::from_millis(offset as u64)).await;
                let before=committed.load(Ordering::Acquire);let began=Instant::now();
                let response=tokio::time::timeout(Duration::from_secs(7),async {
                    if endpoint=="all" {server.post(v1::libraries::ALL_INDICES).add_header("authorization",&auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"library_id":LibraryId(library),"filters":{"genres":[]},"expected":null})).await}
                    else {server.post(v1::media::RESOLVE_CARDS).add_header("authorization",&auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Movie(MovieID(Uuid::from_u128(1)))],"expected":null})).await}
                }).await;
                let elapsed=began.elapsed().as_secs_f64()*1000.0;
                let (status,valid,revision,observed)=if let Ok(response)=response {
                    let status=response.status_code().as_u16();
                    if status==200 {
                        let body=response.json::<Value>();let sequence=body["data"]["stamp"]["catalog_sequence"].as_i64();
                        let revision=if let Some(sequence)=sequence {sqlx::query_scalar::<_,i64>("SELECT generation FROM fixture_publications WHERE catalog_sequence=$1 ORDER BY at DESC LIMIT 1").bind(sequence).fetch_optional(&pool).await?} else {None};
                        let observed=body["data"]["items"][0]["summary"]["title"].as_str().and_then(|v|v.strip_prefix("Committed ")).and_then(|v|v.parse::<u64>().ok());
                        let valid=start.elapsed()<=Duration::from_secs(60)&&revision.is_some()&&if endpoint=="all" {body["data"]["items"].as_array().is_some_and(|v|v.len()>=50000+before as usize)} else {observed.is_some_and(|n|n>=before&&body["data"]["items"][0]["summary"]["synopsis"]==format!("Overview {n}"))};
                        (status,valid,revision,observed)
                    } else {(status,false,None,None)}
                } else {(0,false,None,None)};
                Ok::<_,anyhow::Error>(json!({"endpoint":endpoint,"sample":i,"scheduled_offset_ms":offset,"start_lateness_ms":began.duration_since(start+Duration::from_millis(offset as u64)).as_secs_f64()*1000.0,"response_offset_seconds":start.elapsed().as_secs_f64(),"status":status,"valid":valid,"applied_revision":revision,"observed_commit":observed,"commits_before":before,"commits_after":committed.load(Ordering::Acquire),"latency_ms":elapsed}))
            });
        }
    }
    let finish = async {
        tokio::time::sleep_until(start + Duration::from_secs(60)).await;
        committed.load(Ordering::Acquire)
    };
    let collect = async {
        let mut rows = Vec::new();
        while let Some(result) = tasks.join_next().await {
            rows.push(result??)
        }
        Ok::<_, anyhow::Error>(rows)
    };
    let (counter_end, rows) = tokio::join!(finish, collect);
    let rows = rows?;
    let writer_rate = (counter_end - counter_start) as f64 / 60.0;
    let mut summaries = serde_json::Map::new();
    let mut passed = writer_rate >= 7.0;
    for (endpoint, required, max_gap) in [("all", 20, 10.0), ("cards", 60, 5.0)]
    {
        let mut samples = rows
            .iter()
            .filter(|v| v["endpoint"] == endpoint)
            .cloned()
            .collect::<Vec<_>>();
        samples.sort_by_key(|v| v["sample"].as_u64().unwrap());
        let completed = samples
            .iter()
            .filter(|v| {
                v["status"] != 0
                    && v["response_offset_seconds"].as_f64().unwrap() <= 60.0
            })
            .count();
        let successes = samples
            .iter()
            .filter(|v| v["valid"] == true)
            .collect::<Vec<_>>();
        let mut gaps = successes
            .iter()
            .map(|v| v["response_offset_seconds"].as_f64().unwrap().min(60.0))
            .collect::<Vec<_>>();
        gaps.sort_by(f64::total_cmp);
        gaps.insert(0, 0.0);
        gaps.push(60.0);
        let longest_gap =
            gaps.windows(2).map(|v| v[1] - v[0]).fold(0.0, f64::max);
        let mut success_ms = successes
            .iter()
            .map(|v| v["latency_ms"].as_f64().unwrap())
            .collect::<Vec<_>>();
        let mut preparing_ms = samples
            .iter()
            .filter(|v| v["status"] == 409)
            .map(|v| v["latency_ms"].as_f64().unwrap())
            .collect::<Vec<_>>();
        let revisions = successes
            .iter()
            .filter_map(|v| v["applied_revision"].as_i64())
            .collect::<std::collections::BTreeSet<_>>();
        let fraction = successes.len() as f64 / required as f64;
        let endpoint_passed = completed >= required
            && fraction >= 0.8
            && longest_gap <= max_gap
            && revisions.len() >= 3;
        passed &= endpoint_passed;
        summaries.insert(endpoint.into(),json!({"completed":completed,"required_completed":required,"successes":successes.len(),"success_fraction":fraction,"minimum_success_fraction":0.8,"longest_useful_gap_seconds":longest_gap,"maximum_useful_gap_seconds":max_gap,"distinct_applied_revisions":revisions,"successful_latency":latency(&mut success_ms),"preparing_latency":latency(&mut preparing_ms),"passed":endpoint_passed,"samples":samples}));
    }
    let events:Vec<(bool,f64)>=sqlx::query_as("SELECT dirty,extract(epoch FROM at)::double precision FROM fixture_readiness WHERE library_id=$1 ORDER BY at").bind(library).fetch_all(&pool).await?;
    let end = utc_start + 60.0;
    let mut previous = utc_start;
    let mut dirty = true;
    let (mut dirty_ms, mut ready_ms) = (Vec::new(), Vec::new());
    for (state, at) in events {
        if at <= utc_start {
            dirty = state;
            continue;
        }
        if at > end {
            break;
        }
        if dirty {
            dirty_ms.push((at - previous) * 1000.0)
        } else {
            ready_ms.push((at - previous) * 1000.0)
        }
        previous = at;
        dirty = state;
    }
    if dirty {
        dirty_ms.push((end - previous) * 1000.0)
    } else {
        ready_ms.push((end - previous) * 1000.0)
    }
    Ok(
        json!({"duration_seconds":60,"completion_boundary":"Only HTTP responses completed within the 60-second phase count toward the fixed gate. Late responses remain diagnostic receipts.","all_phase_ms":250,"all_period_ms":3000,"all_jitter_ms":ALL_JITTER,"cards_phase_ms":600,"cards_period_ms":1000,"cards_jitter_ms":CARD_JITTER,"writer_commits_start":counter_start,"writer_commits_at60s":counter_end,"writer_actual_commits_per_second":writer_rate,"writer_minimum_commits_per_second":7,"gate_passed":passed,"endpoints":summaries,"dirty_total_ms":dirty_ms.iter().sum::<f64>(),"ready_total_ms":ready_ms.iter().sum::<f64>(),"dirty_durations":latency(&mut dirty_ms),"ready_durations":latency(&mut ready_ms),"duration_boundary":"Transactional dirty insert/delete trigger timestamps approximate visibility just before commit; no claim of exact lock-release nanoseconds."}),
    )
}
