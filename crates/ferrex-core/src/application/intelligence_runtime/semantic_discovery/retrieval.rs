//! Bounded, order-independent retrieval followed by exact envelope packing.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};

const PER_STRATUM: usize = 8;
type Ranked = (usize, [u8; 32], CorpusWindowItem);

#[derive(Default)]
pub(super) struct CandidatePool {
    ranked: Vec<Ranked>,
    // Known years are clamped into 1800..2200 decades, plus unknown, per kind.
    // This bounds retained rows even for malformed catalog dates.
    strata: BTreeMap<(bool, i32), Vec<Ranked>>,
}
fn order(a: &Ranked, b: &Ranked) -> std::cmp::Ordering {
    b.0.cmp(&a.0)
        .then(a.1.cmp(&b.1))
        .then(a.2.key.cmp(&b.2.key))
}
impl CandidatePool {
    pub(super) fn insert(&mut self, rank: usize, item: CorpusWindowItem) {
        let mut hash = Sha256::new();
        hash.update(item.evidence.metadata.title.as_bytes());
        hash.update(item.key.1.as_bytes());
        let tie = hash.finalize().into();
        let key = (
            matches!(item.evidence.metadata.media_id, MediaID::Series(_)),
            item.evidence
                .metadata
                .year
                .map_or(9999, |y| y.clamp(1800, 2200).div_euclid(10)),
        );
        let ranked = (rank, tie, item);
        self.ranked.push(ranked.clone());
        self.ranked.sort_by(order);
        self.ranked.truncate(DISCOVERY_CANDIDATE_LIMIT);
        let stratum = self.strata.entry(key).or_default();
        stratum.push(ranked);
        stratum.sort_by(order);
        stratum.truncate(PER_STRATUM);
    }

    pub(super) fn finish(self) -> Vec<CorpusWindowItem> {
        let mut output = Vec::new();
        let mut used = HashSet::new();
        let mut ranked: VecDeque<_> = self.ranked.into();
        // Pins must survive byte packing. They occupy the beginning and cannot
        // be displaced by a diversification sample or a ranking tie.
        while ranked.front().is_some_and(|item| item.0 == usize::MAX) {
            let (_, _, item) = ranked.pop_front().unwrap();
            used.insert(item.evidence.metadata.media_id);
            output.push(item);
        }
        let mut diverse = VecDeque::new();
        for index in 0..PER_STRATUM {
            for rows in self.strata.values() {
                if let Some(row) = rows.get(index) {
                    diverse.push_back(row.clone());
                }
            }
        }
        let mut diversity_turn = false;
        while output.len() < DISCOVERY_CANDIDATE_LIMIT {
            let preferred = if diversity_turn {
                &mut diverse
            } else {
                &mut ranked
            };
            let mut next = None;
            while let Some((_, _, item)) = preferred.pop_front() {
                if !used.contains(&item.evidence.metadata.media_id) {
                    next = Some(item);
                    break;
                }
            }
            diversity_turn = !diversity_turn;
            if let Some(item) = next {
                used.insert(item.evidence.metadata.media_id);
                output.push(item);
            } else if ranked.is_empty() && diverse.is_empty() {
                break;
            }
        }
        output
    }
}

pub(super) fn fit_packet(
    manager: &IntelligenceRunManager,
    run: &PreparedDiscoveryRun,
    evidence: &mut Vec<DiscoveryEvidence>,
    references: &[DiscoveryEvidence],
    coverage: &mut DiscoveryCoverage,
) -> Result<usize> {
    let request = run.selection_request();
    fit_evidence(
        &request,
        evidence,
        references,
        coverage,
        run.eligibility.is_some(),
        |messages, schema| {
            let input = manager.discovery_model_request(run, messages, schema);
            Ok(crate::infra::intelligence::bounded_chat_request_bytes(
                &input,
                run.comparison.is_some(),
            )?)
        },
    )
}

fn fit_evidence(
    request: &DiscoveryRequest,
    evidence: &mut Vec<DiscoveryEvidence>,
    references: &[DiscoveryEvidence],
    coverage: &mut DiscoveryCoverage,
    compact: bool,
    envelope_size: impl Fn(
        Vec<IntelligenceChatMessage>,
        IntelligenceJsonSchema,
    ) -> Result<usize>,
) -> Result<usize> {
    loop {
        coverage.candidate_works = evidence.len();
        let (schema, messages) = selection::selection_input(
            request, evidence, references, coverage, compact,
        )?;
        let bytes = envelope_size(messages, schema)?;
        if bytes + selection::CORRECTION_MESSAGE_BYTES + 1 <= 64 * 1024 {
            return Ok(bytes);
        }
        if evidence.last().is_none_or(|item| {
            request.pinned_media_ids.contains(&item.metadata.media_id)
        }) {
            return Err(invalid(
                "Required Keeps/pins and reference context exceed the bounded candidate packet; prior results are unchanged",
            ));
        }
        evidence.pop();
    }
}

#[cfg(test)]
mod tests;
