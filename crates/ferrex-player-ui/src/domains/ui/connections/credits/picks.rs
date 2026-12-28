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

/// Preserve the server's ranking within a type of evidence. No facets,
/// interests, filters or relationships are inferred from a poster or a name.
impl Row {
    pub(super) fn fill(
        &mut self,
        page: &ConnectionResponse,
        origin: MediaID,
    ) -> bool {
        let groups = &page.groups;
        let credits =
            groups.iter().filter(|g| g.kind == ConnectionKind::Credits);
        let ordered = credits
            .clone()
            .filter(|g| self.person().is_some() || g.detail == "Shared credit")
            .chain(credits.filter(|g| {
                self.person().is_none() && g.detail != "Shared credit"
            }))
            .chain(groups.iter().filter(|g| {
                self.person().is_none() && g.kind == ConnectionKind::Similarity
            }));
        for group in ordered {
            let (lead, title) = if self.person().is_some() {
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
            let mut films = Vec::<Film>::new();
            for card in &group.items {
                let Some(link) = card.open.as_ref() else {
                    continue;
                };
                if link.media_id == origin
                    || link.media_id.as_uuid().is_nil()
                    || matches!(link.media_id, MediaID::Season(_))
                    || (matches!(link.media_id, MediaID::Episode(_))
                        && (link.series_id.is_none()
                            || link.season_id.is_none()))
                    || card.title.trim().is_empty()
                    || films
                        .iter()
                        .any(|item| item.link.media_id == link.media_id)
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
                    job: self
                        .person()
                        .and_then(|_| role(card, group, &page.title)),
                });
                if films.len() == 8 {
                    break;
                }
            }
            if films.is_empty() {
                continue;
            }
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
            if self.person().is_none()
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
