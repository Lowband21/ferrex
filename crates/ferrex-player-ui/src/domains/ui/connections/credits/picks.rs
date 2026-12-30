use super::*;

/// In a person’s work, only an unscoped credit for that person
/// establishes a job. Older replies carry just a line of text.
fn role(
    card: &ConnectionCard,
    group: &ConnectionGroup,
    person: &str,
) -> Option<String> {
    if card.evidence.is_empty() && group.shared.is_empty() {
        return card.reasons.first().filter(|job| !job.is_empty()).cloned();
    }
    card.evidence
        .iter()
        .filter(|e| e.scope.is_empty())
        .flat_map(|e| &e.facts)
        .find(|fact| fact.value == person && !fact.label.is_empty())
        .map(|fact| fact.label.clone())
}

const PREVIEW: usize = 8;

impl Batch {
    pub fn new(
        group: &ConnectionGroup,
        origin: MediaID,
        person: Option<i64>,
        title: &str,
        page: u16,
    ) -> Self {
        let mut films = Vec::<Film>::new();
        for card in &group.items {
            let Some(link) = card.open.as_ref() else {
                continue;
            };
            if link.media_id == origin
                || link.media_id.as_uuid().is_nil()
                || matches!(link.media_id, MediaID::Season(_))
                || (matches!(link.media_id, MediaID::Episode(_))
                    && (link.series_id.is_none() || link.season_id.is_none()))
                || card.title.trim().is_empty()
                || films.iter().any(|item| item.link.media_id == link.media_id)
            {
                continue;
            }
            let mut link = link.clone();
            link.poster_iid = link.poster_iid.filter(|iid| !iid.is_nil());
            films.push(Film {
                link,
                title: card.title.clone(),
                timing: card
                    .subtitle
                    .strip_prefix("Film · ")
                    .unwrap_or(&card.subtitle)
                    .to_owned(),
                job: person.and_then(|_| role(card, group, title)),
            });
        }
        // Only the next unfiltered page of this same person is admissible.
        // Never parse a count or forward the action's credentials.
        let next = person.and_then(|id| {
            let number = page.checked_add(1)?;
            let mut expected =
                ConnectionRequest::new(ConnectionNode::Person(id));
            expected.page = number;
            group
                .actions
                .iter()
                .any(|a| {
                    expected.expected = a.request.expected.clone();
                    a.request == expected
                })
                .then_some(number)
        });
        Self { films, next }
    }
}

/// Preserve the server's ranking within a type of evidence. No facets,
/// interests, filters or relationships are inferred from a poster or a name.
impl Row {
    pub(super) fn fill(
        &mut self,
        page: &ConnectionResponse,
        origin: MediaID,
    ) -> bool {
        let person = self.person();
        let groups = &page.groups;
        let credits =
            groups.iter().filter(|g| g.kind == ConnectionKind::Credits);
        let ordered =
            credits
                .clone()
                .filter(|g| person.is_some() || g.detail == "Shared credit")
                .chain(credits.filter(|g| {
                    person.is_none() && g.detail != "Shared credit"
                }))
                .chain(groups.iter().filter(|g| {
                    person.is_none() && g.kind == ConnectionKind::Similarity
                }));
        for group in ordered {
            let (lead, title) = if person.is_some() {
                ("More credits for", page.title.as_str())
            } else {
                page::credit_heading(group.kind, &group.detail, &group.title)
                    .unwrap_or((
                        match (group.kind, group.detail.as_str()) {
                            (ConnectionKind::Credits, "Shared credit") => {
                                "Shared credit"
                            }
                            (ConnectionKind::Credits, _) => "Shared credits",
                            (
                                _,
                                "A theme suggested by keywords or the synopsis",
                            ) => "Possible theme",
                            _ => "In common",
                        },
                        &group.title,
                    ))
            };
            if title.trim().is_empty() {
                continue;
            }
            let batch = Batch::new(group, origin, person, &page.title, 0);
            let mut films: Vec<_> =
                batch.films.iter().take(PREVIEW).cloned().collect();
            if films.is_empty() {
                continue;
            }
            self.all = (person.is_some()
                && (batch.next.is_some() || batch.films.len() > PREVIEW))
                .then(|| std::sync::Arc::new(batch));
            self.lead =
                if films.iter().all(|film| film.job.as_deref() == Some("Cast"))
                {
                    for film in &mut films {
                        film.job = None;
                    }
                    "Also featuring"
                } else {
                    lead
                };
            if person.is_none()
                && let Some(shared) =
                    group.shared.first().filter(|s| s.facts.len() > 1)
            {
                self.team = shared.facts.clone();
                self.lead = "In common";
            }
            self.title = title.to_owned();
            self.films = films;
            return true;
        }
        false
    }
}
