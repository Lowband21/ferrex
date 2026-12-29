use super::*;
use crate::api::types::search::fold_search_accents;

pub(super) fn fold(s: &str) -> String {
    fold_search_accents(s.trim()).to_lowercase()
}

pub(super) type CreditInput = (i64, String, String, Option<i32>);

/// A source is consumed during indexing. Long descriptions and duplicate
/// person names are discarded before a catalog can enter the cache.
pub(super) struct Source {
    pub link: Link,
    pub identity: Option<String>,
    pub title: String,
    pub year: Option<i32>,
    pub minutes: Option<u16>,
    pub keywords: Vec<String>,
    pub genres: Vec<String>,
    pub overview: String,
    pub franchise: Option<String>,
    pub credits: Vec<CreditInput>,
}

#[derive(Debug)]
pub(super) struct Credit {
    pub person: i64,
    pub job: String,
    pub order: Option<i32>,
}

impl Credit {
    pub fn role(&self) -> &str {
        if self.job == "Guest cast" {
            "Cast"
        } else {
            &self.job
        }
    }

    pub fn matches(&self, role: Option<&str>) -> bool {
        role.is_none_or(|job| job == self.role())
    }

    fn priority(&self) -> u32 {
        match self.role() {
            "Director" => 100,
            "Director of Photography" | "Cinematography" => 94,
            "Writer" | "Screenplay" | "Creator" => 92,
            "Original Music Composer" | "Composer" | "Editor" => 82,
            "Cast" => match self.order {
                Some(0..=2) => 92,
                Some(3..=9) => 78,
                Some(10..=23) | None => 56,
                _ => 0,
            },
            "Production Design" | "Costume Design" | "Story"
            | "Animation Director" => 64,
            _ => 0,
        }
    }
}

pub(super) struct Work {
    pub link: Link,
    pub title: String,
    pub search: String,
    pub year: Option<i32>,
    pub minutes: Option<u16>,
    pub features: Vec<usize>,
    pub credits: Vec<Credit>,
    pub editions: Vec<MediaID>,
    pub franchise: Option<String>,
}

impl Work {
    pub fn id(&self) -> MediaID {
        self.link.media_id
    }
    pub fn node(&self) -> Node {
        Node::Work(self.id())
    }
    pub fn series(&self) -> bool {
        matches!(self.id(), MediaID::Series(_))
    }
    pub fn episode(&self) -> bool {
        matches!(self.id(), MediaID::Episode(_))
    }

    pub fn subtitle(&self) -> String {
        let kind = match self.id() {
            MediaID::Movie(_) => "Film",
            MediaID::Series(_) => "Series",
            _ => "Episode",
        };
        let mut fields = vec![kind.to_owned()];
        if let Some(y) = self.year {
            fields.push(y.to_string());
        }
        if let Some(m) = self.minutes {
            fields.push(format!("{m} min"));
        }
        fields.join(" · ")
    }

    pub(super) fn job_names<'a>(
        &'a self,
        person: i64,
        role: Option<&'a str>,
    ) -> impl Iterator<Item = &'a str> {
        self.credits
            .iter()
            .filter(move |c| c.person == person && c.matches(role))
            .map(|c| c.job.as_str())
    }

    pub fn jobs(&self, person: i64, role: Option<&str>) -> String {
        self.job_names(person, role)
            .take(4)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(super) struct Person {
    pub name: String,
    pub search: String,
    pub works: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FacetKind {
    Credit(i64),
    Topic,
    Motif,
    Genre,
    Period,
}

pub(super) struct Facet {
    pub key: String,
    pub label: String,
    pub kind: FacetKind,
    pub weight: u32,
    /// General subjects can help corroborate a connection. They cannot
    /// establish a link to one of two starting titles on their own.
    pub broad: bool,
    /// Retain the topic for saved links when a motif already covers it.
    pub redundant: bool,
    pub works: Vec<usize>,
}

pub(super) fn subject_name(key: &str) -> &str {
    let subject = key.strip_prefix("keyword:").unwrap_or(key);
    ["a ", "an ", "the "]
        .iter()
        .find_map(|&article| subject.strip_prefix(article))
        .unwrap_or(subject)
}

fn broad_subject(key: &str, count: usize, titles: usize) -> bool {
    // Avoid treating every subject in a tiny library as generic. A keyword
    // on at least five titles and over a quarter of the catalog rarely
    // distinguishes a choice, even if it would elsewhere.
    if count >= 5 && count * 4 > titles {
        return true;
    }
    matches!(
        subject_name(key),
        "investigation"
            | "murder"
            | "revenge"
            | "crime"
            | "criminal underworld"
            | "police"
            | "violence"
            | "death"
            | "war"
            | "love"
            | "romance"
            | "family"
            | "friendship"
            | "relationship"
            | "hero"
            | "villain"
            | "fight"
            | "escape"
            | "rescue"
            | "suspense"
            | "action"
            | "comedy"
            | "drama"
            | "based on true story"
    )
}

impl Facet {
    pub fn subject_or_credit(&self) -> bool {
        !matches!(self.kind, FacetKind::Genre | FacetKind::Period)
    }
    pub fn credit(&self) -> bool {
        matches!(self.kind, FacetKind::Credit(_))
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    pub works: Vec<Work>,
    pub ids: HashMap<MediaID, usize>,
    /// Canonical playable movie and series by namespaced provider ID.
    pub title_ids: HashMap<String, usize>,
    pub people: HashMap<i64, Person>,
    pub facets: Vec<Facet>,
    pub topics: HashMap<String, usize>,
    pub coverage: CreditCoverage,
    pub titles: usize,
}

fn clean(s: &str, max: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

fn sentence(s: &str) -> String {
    let mut tail = s.chars();
    match tail.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), tail.as_str()),
        None => String::new(),
    }
}

impl Catalog {
    /// Prefer the source with more evidence for an edition. Do not turn two
    /// different provider snapshots into an invented union of their credits.
    pub fn build(mut sources: Vec<Source>) -> Self {
        let kind = |id: MediaID| match id {
            MediaID::Movie(_) => 0,
            MediaID::Series(_) => 1,
            MediaID::Episode(_) => 2,
            MediaID::Season(_) => 3,
        };
        sources.sort_by(|a, b| {
            b.credits
                .len()
                .cmp(&a.credits.len())
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| kind(a.link.media_id).cmp(&kind(b.link.media_id)))
                .then_with(|| {
                    a.link.media_id.as_uuid().cmp(b.link.media_id.as_uuid())
                })
        });
        let mut episode_ids = HashMap::new();
        let mut catalog = Self::default();
        for mut source in sources {
            let i = catalog.works.len();
            if let Some(identity) = source.identity.take() {
                let identities =
                    if matches!(source.link.media_id, MediaID::Episode(_)) {
                        &mut episode_ids
                    } else {
                        &mut catalog.title_ids
                    };
                let at = *identities.entry(identity).or_insert(i);
                if at != i {
                    catalog.ids.insert(source.link.media_id, at);
                    catalog.works[at].editions.push(source.link.media_id);
                    continue;
                }
            }
            catalog.insert(source);
        }
        // Stable tie breaks across scans and arbitrary PostgreSQL row order.
        let works = &catalog.works;
        // An exact keyword can also trigger a theme of the same name
        // ("First contact"). Keep both lookup keys so existing interests
        // still work, but only score and suggest its meaning once.
        let themes = catalog
            .facets
            .iter()
            .enumerate()
            .filter(|(_, f)| f.kind == FacetKind::Motif)
            .map(|(id, f)| (f.label.clone(), id))
            .collect::<HashMap<_, _>>();
        for f in &mut catalog.facets {
            if f.kind == FacetKind::Topic
                && let Some(theme) = themes.get(&f.label)
            {
                f.redundant = f
                    .works
                    .iter()
                    .all(|&i| works[i].features.binary_search(theme).is_ok());
            }
            // An episode can seed discovery. Only titles are candidates.
            // Avoid counting a show hundreds of times for one actor.
            f.works.retain(|&i| !works[i].episode());
            if f.kind == FacetKind::Topic
                && broad_subject(&f.key, f.works.len(), catalog.titles)
            {
                f.broad = true;
                f.weight /= 2;
            }
        }
        for person in catalog.people.values_mut() {
            person.works.sort_unstable_by(|&a, &b| {
                works[a].search.cmp(&works[b].search).then(a.cmp(&b))
            });
        }
        catalog
    }

    fn add(
        &mut self,
        key: String,
        label: String,
        kind: FacetKind,
        weight: u32,
    ) -> usize {
        let at = self.facets.len();
        let id = *self.topics.entry(key).or_insert_with_key(|key| {
            self.facets.push(Facet {
                key: key.clone(),
                label,
                kind,
                weight,
                broad: false,
                redundant: false,
                works: vec![],
            });
            at
        });
        let facet = &mut self.facets[id];
        if facet.works.last() != Some(&self.works.len()) {
            facet.works.push(self.works.len());
        }
        id
    }

    fn insert(&mut self, source: Source) {
        let index = self.works.len();
        let id = source.link.media_id;
        self.ids.insert(id, index);
        // Most credits name distinct jobs. Reserve once for ordinary casts,
        // but keep a long list of repeated parts from inflating the cache.
        let capacity = source.credits.len().min(256);
        let mut work = Work {
            link: source.link,
            title: clean(&source.title, 200),
            search: fold(&source.title),
            year: source.year,
            minutes: source
                .minutes
                .filter(|&m| m > 0 && !matches!(id, MediaID::Series(_))),
            features: vec![],
            credits: Vec::with_capacity(capacity),
            editions: vec![id],
            franchise: source.franchise,
        };
        let mut jobs = HashMap::with_capacity(capacity);
        for (person, name, job, order) in &source.credits {
            let (person, order) = (*person, *order);
            let job = job.trim();
            let name = name.trim();
            if person <= 0
                || name.is_empty()
                || job.is_empty()
                || job.len() > 128
            {
                continue;
            }
            let who = self.people.entry(person).or_insert_with(|| Person {
                name: clean(name, 120),
                search: fold(name),
                works: vec![],
            });
            if who.works.last() != Some(&index) {
                who.works.push(index);
            }
            // The same person can play several parts in a title. Keep one
            // credit per job with the best known billing, including when an
            // older snapshot lists a minor part first.
            let slot = *jobs.entry((person, job)).or_insert(work.credits.len());
            if let Some(existing) = work.credits.get_mut(slot) {
                existing.order =
                    [existing.order, order].into_iter().flatten().min();
            } else {
                work.credits.push(Credit {
                    person,
                    job: job.to_owned(),
                    order,
                });
            }
        }
        work.credits.sort_by(|a, b| {
            b.priority()
                .cmp(&a.priority())
                .then_with(|| {
                    a.order
                        .unwrap_or(i32::MAX)
                        .cmp(&b.order.unwrap_or(i32::MAX))
                })
                .then_with(|| a.person.cmp(&b.person))
                .then_with(|| a.job.cmp(&b.job))
        });
        let covered = usize::from(!work.credits.is_empty());
        if work.episode() {
            self.coverage.episodes += 1;
            self.coverage.episodes_with_credits += covered;
            self.coverage.episodes_with_guests +=
                usize::from(work.credits.iter().any(|c| c.job == "Guest cast"));
        } else {
            self.titles += 1;
            if work.series() {
                self.coverage.series += 1;
                self.coverage.series_with_credits += covered;
            } else {
                self.coverage.movies += 1;
                self.coverage.movies_with_credits += covered;
            }
        }
        for c in &work.credits {
            let priority = c.priority();
            if priority == 0 {
                continue;
            }
            let role = c.role();
            let label = format!("{} · {role}", self.people[&c.person].name);
            let key = format!("person:{}:{role}", c.person);
            // Cast order varies between films. Its contribution is weighted
            // per pair when ranking, never by the first film to enter the index.
            let weight = if role == "Cast" { 84 } else { priority };
            work.features.push(self.add(
                key,
                label,
                FacetKind::Credit(c.person),
                weight,
            ));
        }
        let mut tags = vec![];
        for (kind, labels, prefix, weight) in [
            (FacetKind::Topic, source.keywords, "keyword", 80),
            (FacetKind::Genre, source.genres, "genre", 18),
        ] {
            // Facet IDs break ties for a limited number of visible groups.
            // A rescan may return the same labels in another order.
            let mut keys = labels
                .into_iter()
                .take(80)
                .map(|label| fold(&clean(&label, 100)))
                .filter(|key| (2..=210).contains(&key.len()))
                .collect::<Vec<_>>();
            keys.sort_unstable();
            keys.dedup();
            for key in keys {
                if kind == FacetKind::Topic {
                    if matches!(
                        key.as_str(),
                        "aftercreditsstinger"
                            | "duringcreditsstinger"
                            | "based on novel or book"
                            | "woman director"
                            | "sequel"
                            | "independent film"
                    ) {
                        continue;
                    }
                    tags.push(key.clone());
                }
                work.features.push(self.add(
                    format!("{prefix}:{key}"),
                    sentence(&key),
                    kind,
                    weight,
                ));
            }
        }
        if let Some(year) = source.year.filter(|y| (1850..=2199).contains(y)) {
            let decade = year / 10 * 10;
            work.features.push(self.add(
                format!("decade:{decade}"),
                format!("The {decade}s"),
                FacetKind::Period,
                12,
            ));
        }
        for name in motifs(&tags, &source.overview) {
            work.features.push(self.add(
                format!("motif:{}", fold(name)),
                name.into(),
                FacetKind::Motif,
                88,
            ));
        }
        work.features.sort_unstable();
        work.features.dedup();
        self.works.push(work);
    }

    pub fn canonical(&self, id: MediaID) -> Option<MediaID> {
        self.ids.get(&id).map(|&i| self.works[i].id())
    }

    pub fn name(&self, node: Node) -> Option<&str> {
        match node {
            Node::Work(id) => {
                self.ids.get(&id).map(|&i| self.works[i].title.as_str())
            }
            Node::Person(id) => self.people.get(&id).map(|p| p.name.as_str()),
            Node::Collection(_) => None,
        }
    }
}

// These are interpretive suggestions. A specific keyword or corroborating
// details in the synopsis can supply a theme. Never use them as graph edges.
fn motifs(tags: &[String], summary: &str) -> Vec<&'static str> {
    // Episode sources usually have neither. With no words to match,
    // avoid building a set and checking every theme for each episode.
    if summary.is_empty() && tags.is_empty() {
        return Vec::new();
    }
    const PATTERNS: &[(&str, &[&str], &[&str], &[&str])] = &[
        (
            "Listening for clues",
            &[
                "audio recording",
                "wiretap",
                "wiretapping",
                "sound recording",
                "audio surveillance",
            ],
            &[
                "recording",
                "radio",
                "transmission",
                "signal",
                "sound",
                "tape",
            ],
            &[
                "secret",
                "mystery",
                "mysterious",
                "murder",
                "intercepted",
                "strange",
                "clue",
            ],
        ),
        (
            "Working through the night",
            &["night shift", "night watchman", "night driver"],
            &["overnight", "night", "nighttime", "midnight"],
            &[
                "shift", "driver", "drives", "operator", "station", "work",
                "job", "patrol",
            ],
        ),
        (
            "First contact",
            &[
                "first contact",
                "alien contact",
                "extraterrestrial communication",
            ],
            &["alien", "extraterrestrial", "aliens"],
            &["message", "communicate", "contact", "language", "signal"],
        ),
        (
            "A race against time",
            &["race against time", "ticking clock", "time limit"],
            &["deadline", "hours", "minutes"],
            &["stop", "prevent", "save", "escape", "race"],
        ),
        (
            "Stuck in a loop",
            &["time loop", "time-loop", "groundhog day syndrome"],
            &["relive", "relives", "repeating", "repeats"],
            &["day", "time", "morning"],
        ),
        (
            "A world in miniature",
            &["miniature world", "shrinking", "tiny people"],
            &["tiny", "miniature"],
            &["world", "society", "kingdom"],
        ),
        (
            "Life undercover",
            &["undercover agent", "undercover cop", "undercover police"],
            &["infiltrate", "infiltrates", "undercover"],
            &["agent", "officer", "gang", "police", "cop"],
        ),
        (
            "Stranded together",
            &["stranded on an island", "shipwrecked", "desert island"],
            &["stranded", "marooned", "shipwrecked"],
            &["crew", "survivors", "group", "friends", "family"],
        ),
        (
            "Putting a team together",
            &["heist", "bank heist", "art heist", "caper"],
            &["heist", "robbery", "steal"],
            &["team", "crew", "band", "group", "gang"],
        ),
        (
            "Road trips",
            &["road trip", "road movie", "cross country trip"],
            &["road", "drive", "journey"],
            &["trip", "cross", "country", "across"],
        ),
    ];
    let summary = fold(summary);
    let words = std::iter::once(summary.as_str())
        .chain(tags.iter().map(String::as_str))
        .flat_map(|s| s.split(|ch: char| !ch.is_alphanumeric()))
        .collect::<HashSet<_>>();
    PATTERNS
        .iter()
        .filter_map(|&(label, keys, a, b)| {
            let has =
                |set: &[&str]| set.iter().any(|word| words.contains(word));
            (tags.iter().any(|t| keys.contains(&t.as_str()))
                || has(a) && has(b))
            .then_some(label)
        })
        .collect()
}
