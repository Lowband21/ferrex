//! Some Xtream panels offer only a short schedule per station. Ask for
//! stations with recording rules before visible guide rows. Avoid walking a
//! whole provider catalogue in the background or blocking tuning on the EPG.
use super::{
    Directory, Problem, Service, catalogue,
    lineup::Transport,
    schedule::Ledger,
    wire::{Programme, Schedule},
};
use chrono::Utc;
use parking_lot::Mutex;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

// An idle provider wakes as soon as a viewer turns to a new page. More
// clients looking at the same row share both its request and its cooldown.
const REVISIT: Duration = Duration::from_secs(15 * 60);
const RETRY: Duration = Duration::from_secs(60);
const QUICK_REFRESH: Duration = Duration::from_secs(45);

#[derive(Default)]
struct Stations {
    waiting: VecDeque<(Uuid, Instant)>,
    loading: Option<(Uuid, Instant)>,
    checked_until: HashMap<Uuid, Instant>,
    wake: Arc<tokio::sync::Notify>,
}

#[derive(Default)]
pub(super) struct Requests(Mutex<HashMap<Uuid, Stations>>);

impl Requests {
    fn wake(&self, source: Uuid) -> Arc<tokio::sync::Notify> {
        self.0.lock().entry(source).or_default().wake.clone()
    }

    /// Ask the client for a faster poll only while a visible row is pending.
    /// Panel failures and stations without listings fall back to normal polling.
    pub fn visible(&self, source: Uuid, channel: Uuid) -> bool {
        let mut requests = self.0.lock();
        let stations = requests.entry(source).or_default();
        if let Some((_, since)) = stations
            .loading
            .iter()
            .chain(&stations.waiting)
            .find(|(id, _)| *id == channel)
        {
            return since.elapsed() < QUICK_REFRESH;
        }
        let now = Instant::now();
        if stations
            .checked_until
            .get(&channel)
            .is_some_and(|t| *t > now)
            || stations.waiting.len() >= 256
        {
            return false;
        }
        stations.waiting.push_back((channel, now));
        stations.wake.notify_one();
        true
    }

    fn next(&self, source: Uuid, ledger: &Ledger) -> Option<Uuid> {
        let mut requests = self.0.lock();
        let stations = requests.entry(source).or_default();
        if stations.loading.is_some() {
            return None;
        }
        let now = Instant::now();
        stations.checked_until.retain(|_, until| *until > now);
        let needed = ledger
            .rules
            .values()
            .filter(|saved| {
                saved.source == source
                    && matches!(
                        saved.rule.schedule,
                        Schedule::Series { .. } | Schedule::Programme { .. }
                    )
            })
            .map(|saved| saved.rule.channel)
            .find(|id| !stations.checked_until.contains_key(id));
        let request = match needed {
            Some(id) => {
                stations.waiting.retain(|(key, _)| *key != id);
                (id, now)
            }
            None => stations.waiting.pop_front()?,
        };
        stations.loading = Some(request);
        Some(request.0)
    }

    fn finish(&self, source: Uuid, keep: Duration) {
        let mut requests = self.0.lock();
        if let Some(stations) = requests.get_mut(&source)
            && let Some((channel, _)) = stations.loading.take()
            && !keep.is_zero()
        {
            stations
                .checked_until
                .insert(channel, Instant::now() + keep);
        }
    }
}

impl Service {
    pub(super) async fn individual_listings(
        &self,
        source: Uuid,
        wait: Duration,
    ) {
        let until = tokio::time::Instant::now() + wait;
        let stop = &self.engine.stop;
        let accounts = &self.engine.accounts;
        let wake = self.requests.wake(source);
        let pace = Duration::from_millis(500);
        while tokio::time::Instant::now() < until && !stop.is_cancelled() {
            let next = self
                .requests
                .next(source, &self.schedule.lock().await.ledger);
            let Some(channel) = next else {
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep_until(until) => return,
                    _ = wake.notified() => continue,
                    _ = tokio::time::sleep(Duration::from_secs(3)) => continue,
                }
            };
            let stream = self.lineups.read().get(&source).and_then(|d| {
                let ch = d.channels.iter().find(|c| c.station.id == channel)?;
                if let Transport::Provider(key) = ch.transport {
                    Some(key)
                } else {
                    None
                }
            });
            let Some(stream) = stream else {
                self.requests.finish(source, REVISIT);
                continue;
            };
            let answer = tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep_until(until) => {
                    self.requests.finish(source, Duration::ZERO);
                    return;
                }
                result = accounts.short_guide(source, stream, channel) => result,
            };
            let (keep, delay) = match answer {
                Ok(entries) if !entries.is_empty() => {
                    if let Err(e) =
                        self.replace_listings(source, channel, entries).await
                    {
                        tracing::warn!(error = ?e, "Could not apply updated station times");
                        (RETRY, pace)
                    } else {
                        (REVISIT, pace)
                    }
                }
                Err(Problem::Busy | Problem::Login | Problem::Access) => {
                    (RETRY, RETRY)
                }
                _ => (REVISIT, pace),
            };
            self.requests.finish(source, keep);
            // A viewer wakes an idle queue, never the rate limit or backoff.
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep_until(until) => return,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }

    async fn replace_listings(
        &self,
        source: Uuid,
        channel: Uuid,
        entries: Vec<Programme>,
    ) -> anyhow::Result<()> {
        let mut state = self.schedule.lock().await;
        if self.engine.stop.is_cancelled() {
            return Ok(());
        }
        let mut changed = {
            let lineups = self.lineups.read();
            let Some(dir) = lineups
                .get(&source)
                .filter(|d| d.guide_problem == Some(Problem::StationGuide))
            else {
                return Ok(());
            };
            let Some(ch) =
                dir.channels.iter().find(|c| c.station.id == channel)
            else {
                return Ok(());
            };
            if entries == ch.station.programmes {
                return Ok(());
            }
            let count = dir
                .channels
                .iter()
                .map(|c| c.station.programmes.len())
                .sum::<usize>();
            anyhow::ensure!(
                count - ch.station.programmes.len() + entries.len() <= 500_000,
                "Station guide limit exceeded"
            );
            ch.clone()
        };
        changed.station.programmes = entries;
        changed.keys.clear();
        let relevant = state
            .ledger
            .rules
            .values()
            .any(|r| r.rule.channel == channel);
        if relevant {
            let mut next = state.ledger.clone();
            let revised = Directory {
                source,
                channels: vec![changed.clone()],
                guide_problem: None,
                streams: 1,
                skipped: 0,
            };
            next.reconcile(&revised, Utc::now().timestamp());
            catalogue::commit(
                &self.pool,
                &self.engine.disk,
                &mut state,
                next,
                None,
            )
            .await?;
        }
        // Never hold a directory lock across a provider or database request.
        if let Some(dir) = self.lineups.write().get_mut(&source) {
            let dir = Arc::make_mut(dir);
            if let Some(c) =
                dir.channels.iter_mut().find(|c| c.station.id == channel)
            {
                *c = changed;
                if relevant {
                    self.wake.notify_one();
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::broadcast::{
        Settings, schedule::Saved, tests::account, wire::Options,
    };

    #[tokio::test]
    async fn unattended_rules_get_station_guides_before_visible_rows_without_repeating_a_request()
     {
        let source = Uuid::new_v4();
        let setup=Settings::parse(&format!("[storage]\ndirectory='/dvr'\n[[sources]]\nid='{source}'\nkind='xtream'\nname='Fixture'\nall_users=true")).unwrap();
        let guide = setup.sources[0].refresh(&account()).await.unwrap();
        let ch = &guide.channels[0];
        let scheduled = ch.station.id;
        let p = &ch.station.programmes[0];
        let mut ledger = Ledger::default();
        let rule = Saved::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            ch,
            Schedule::Series {
                programme: p.id,
                new_only: false,
            },
            Options::default(),
            p.start,
        )
        .unwrap();
        ledger.add(rule).unwrap();
        let requests = Requests::default();
        let visible = Uuid::new_v4();
        let wake = requests.wake(source);
        assert!(requests.visible(source, visible));
        assert!(requests.visible(source, visible));
        assert!(requests.visible(source, scheduled));
        tokio::time::timeout(Duration::from_millis(100), wake.notified())
            .await
            .unwrap();
        assert!(requests.next(Uuid::new_v4(), &ledger).is_none());
        assert_eq!(requests.next(source, &ledger), Some(scheduled));
        assert!(requests.visible(source, scheduled));
        assert!(requests.next(source, &ledger).is_none());
        requests.finish(source, REVISIT);
        assert!(!requests.visible(source, scheduled));
        assert_eq!(requests.next(source, &ledger), Some(visible));
        assert!(requests.visible(source, visible));
        requests.finish(source, RETRY);
        assert!(!requests.visible(source, visible));
        assert!(requests.next(source, &ledger).is_none());

        // A directory refresh interrupts an in-flight request. The next
        // visit must still be able to enqueue it.
        let other = Uuid::new_v4();
        assert!(requests.visible(source, other));
        assert_eq!(requests.next(source, &ledger), Some(other));
        requests.finish(source, Duration::ZERO);
        assert!(requests.visible(source, other));
        assert_eq!(requests.next(source, &ledger), Some(other));
    }
}
