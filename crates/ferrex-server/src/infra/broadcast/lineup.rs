use super::{
    Accounts, Problem, Result, Source,
    config::Input,
    guide::{Listings, label, normalized},
    network::{DIRECTORY_LIMIT, Document, Endpoint, GUIDE_LIMIT},
    wire::{Programme, Station},
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub(super) const MAX_CHANNELS: usize = 20_000;

#[derive(Debug, Clone)]
pub(super) enum Transport {
    Stream(Endpoint),
    LocalManifest,
    Provider(u64),
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub station: Station,
    pub order: i32,
    pub(super) transport: Transport,
    pub(super) keys: HashMap<Uuid, String>,
}

impl Channel {
    pub fn episode_key(&self, programme: Uuid) -> Option<&str> {
        self.keys.get(&programme).map(String::as_str)
    }
    pub fn programmes(
        &self,
        start: i64,
        end: i64,
    ) -> impl Iterator<Item = &Programme> {
        self.station
            .programmes
            .iter()
            .take_while(move |p| p.start < end)
            .filter(move |p| p.end > start)
    }
}

#[derive(Debug, Clone)]
pub struct Directory {
    pub source: Uuid,
    pub channels: Vec<Channel>,
    pub streams: u16,
    pub guide_problem: Option<Problem>,
    pub skipped: usize,
}

#[derive(Clone)]
struct Raw {
    key: String,
    guide_id: Option<String>,
    number: String,
    name: String,
    group: Option<String>,
    transport: Transport,
}

#[derive(Clone)]
pub(super) struct List {
    rows: Vec<Raw>,
    guide: Option<Document>,
    streams: u16,
    skipped: usize,
}

impl Source {
    pub async fn refresh(&self, accounts: &Accounts) -> Result<Directory> {
        self.with_listings(self.stations(accounts).await?, accounts, None)
            .await
    }

    pub(super) async fn stations(&self, accounts: &Accounts) -> Result<List> {
        let list = match &self.input {
            Input::Playlist(location) => {
                let (base, body) =
                    self.net.read(location, DIRECTORY_LIMIT).await?;
                self.playlist(&body, base.as_ref())?
            }
            Input::Tuner(base) => self.lineup(base).await?,
            Input::Account(origin) => {
                let (streams, _) = accounts.capacity(*origin).await?;
                let rows = accounts
                    .directory(*origin)
                    .await?
                    .into_iter()
                    .map(|s| Raw {
                        key: s.stream.to_string(),
                        guide_id: s.guide_id,
                        name: s.name,
                        number: s.number,
                        group: s.group,
                        transport: Transport::Provider(s.stream),
                    })
                    .collect();
                List {
                    rows,
                    streams: streams.unwrap_or(u16::MAX),
                    guide: None,
                    skipped: 0,
                }
            }
        };
        if list.rows.is_empty() {
            return Err(if list.skipped > 0 {
                Problem::Origin
            } else {
                Problem::Empty
            });
        }
        if list.rows.len() > MAX_CHANNELS {
            return Err(Problem::Large);
        }
        Ok(list)
    }

    pub(super) fn expects_guide(&self, list: &List) -> bool {
        self.guide.is_some() || list.guide.is_some() || self.origin().is_some()
    }

    pub(super) async fn without_listings(
        &self,
        list: List,
    ) -> Result<Directory> {
        let source = self.clone();
        tokio::task::spawn_blocking(move || {
            source.combine(
                list,
                Listings::default(),
                Some(Problem::LoadingGuide),
            )
        })
        .await
        .map_err(|_| Problem::Format)?
    }

    pub(super) async fn with_listings(
        &self,
        list: List,
        accounts: &Accounts,
        permit: Option<tokio::sync::OwnedSemaphorePermit>,
    ) -> Result<Directory> {
        let guide = self.guide.as_ref().or(list.guide.as_ref());
        let xml = if let Some(guide) = guide {
            self.net
                .read(guide, GUIDE_LIMIT)
                .await
                .map(|(_, s)| Some(s))
        } else if let Input::Account(id) = self.input {
            accounts.guide(id).await.map(Some)
        } else {
            Ok(None)
        };
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            // Keep the import permit until CPU work and large allocations
            // finish, even if the caller times out while parsing the XML.
            let _import = permit;
            let (guide, guide_problem) = match xml.and_then(|body| match body {
                Some(s) if s.len() <= GUIDE_LIMIT => Listings::parse(&s),
                Some(_) => Err(Problem::Large),
                None => Ok(Listings::default()),
            }) {
                Ok(data) => (data, None),
                Err(problem) => (Listings::default(), Some(problem)),
            };
            this.combine(list, guide, guide_problem)
        })
        .await
        .map_err(|_| Problem::Format)?
    }

    fn combine(
        &self,
        list: List,
        guide: Listings,
        guide_problem: Option<Problem>,
    ) -> Result<Directory> {
        // The first row must not inherit the identity of whichever sibling
        // came first on the previous refresh. Count raw guide identifiers
        // before filtering hidden channels or applying local corrections.
        let mut counts = HashMap::new();
        let ids = list
            .rows
            .iter()
            .map(|row| {
                let base = Uuid::new_v5(&self.id, row.key.as_bytes());
                *counts.entry(base).or_insert(0usize) += 1;
                base
            })
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let mut channels = Vec::with_capacity(list.rows.len());
        let mut total = 0;
        let mut skipped = list.skipped;
        for (i, (row, base)) in list.rows.into_iter().zip(ids).enumerate() {
            // Many playlists put both HD and SD on the same XMLTV schedule.
            // Stream URLs can change on every import and may contain logins.
            let id = if counts[&base] > 1
                && matches!(&self.input, Input::Playlist(_))
            {
                let variant = format!(
                    "{}\0{}",
                    normalized(&row.number),
                    normalized(&row.name)
                );
                Uuid::new_v5(&base, variant.as_bytes())
            } else {
                base
            };
            if !seen.insert(id) {
                skipped += 1;
                continue;
            }
            let change = self
                .changes
                .get(&format!("@{id}"))
                .or_else(|| self.changes.get(&row.key));
            if change.is_some_and(|c| c.hidden) {
                continue;
            }
            let name = label(
                change.and_then(|c| c.name.as_ref()).unwrap_or(&row.name),
                160,
            );
            let number = label(
                change
                    .and_then(|c| c.number.as_ref())
                    .unwrap_or(&row.number),
                24,
            );
            if name.is_empty() {
                skipped += 1;
                continue;
            }
            let (programmes, keys) = guide.match_channel(
                row.guide_id.as_deref(),
                &row.name,
                change.and_then(|c| c.guide_id.as_deref()),
                id,
            );
            total += programmes.len();
            if total > 500_000 {
                return Err(Problem::Large);
            }
            channels.push(Channel {
                station: Station {
                    id,
                    source: self.id,
                    name,
                    number,
                    group: row.group.map(|s| label(&s, 120)),
                    favourite: false,
                    hidden: false,
                    order: None,
                    programmes,
                },
                order: change.and_then(|c| c.order).unwrap_or(i as i32),
                keys,
                transport: row.transport,
            });
        }
        channels.sort_by_key(|c| c.order);
        let guide_problem = if self.origin().is_some()
            && self.guide.is_none()
            && total == 0
            && matches!(
                guide_problem,
                None | Some(Problem::Gone | Problem::Format)
            ) {
            Some(Problem::StationGuide)
        } else {
            guide_problem
        };
        Ok(Directory {
            source: self.id,
            channels,
            streams: list.streams,
            guide_problem,
            skipped,
        })
    }

    fn playlist(&self, input: &str, base: Option<&Endpoint>) -> Result<List> {
        let mut list = List {
            rows: Vec::new(),
            guide: None,
            streams: self.limits.unwrap_or(1),
            skipped: 0,
        };
        let resolve = |s: &str| Endpoint::parse(s).or_else(|| base?.join(s));
        let mut ext = None;
        let mut encrypted = false;
        let mut is_hls = false;
        for line in input
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if line.len() > 16_384 {
                return Err(Problem::Large);
            }
            if let Some(header) = line.strip_prefix("#EXTM3U") {
                let fields = attrs(header);
                let hint = fields.get("x-tvg-url").or(fields.get("url-tvg"));
                list.guide = hint
                    .and_then(|s| s.split(',').next())
                    .and_then(resolve)
                    .map(Document::Http);
            } else if let Some(info) = line.strip_prefix("#EXTINF:") {
                ext = Some(split_info(info));
                encrypted = false;
            } else if line.starts_with("#EXT-X-") {
                is_hls = true;
            } else if line.starts_with("#KODIPROP:") && line.contains("license")
            {
                encrypted = true;
            } else if !line.starts_with('#') {
                if is_hls {
                    list.rows = vec![Raw {
                        key: "stream".into(),
                        guide_id: None,
                        name: self.name.clone(),
                        number: "1".into(),
                        group: None,
                        transport: base.cloned().map_or(
                            Transport::LocalManifest,
                            Transport::Stream,
                        ),
                    }];
                    return Ok(list);
                }
                let info = ext.take();
                let Some(url) = resolve(line)
                    .and_then(|url| self.net.check(url).ok())
                    .filter(|_| !encrypted)
                else {
                    list.skipped += 1;
                    continue;
                };
                let (meta, title) = info.unwrap_or(("", ""));
                let mut fields = attrs(meta);
                let name = if title.is_empty() {
                    fields.remove("tvg-name").unwrap_or_else(|| {
                        format!("Channel {}", list.rows.len() + 1)
                    })
                } else {
                    title.to_owned()
                };
                let guide_id =
                    fields.remove("tvg-id").filter(|s| !s.is_empty());
                let number = fields
                    .remove("tvg-chno")
                    .or_else(|| fields.remove("channel-number"))
                    .unwrap_or_default();
                let key = guide_id.clone().unwrap_or_else(|| {
                    if number.is_empty() {
                        normalized(&name)
                    } else {
                        number.clone()
                    }
                });
                list.rows.push(Raw {
                    key,
                    guide_id,
                    number,
                    name,
                    group: fields.remove("group-title"),
                    transport: Transport::Stream(url),
                });
                if list.rows.len() > MAX_CHANNELS {
                    return Err(Problem::Large);
                }
                if is_hls {
                    break;
                }
            }
        }
        Ok(list)
    }

    async fn lineup(&self, base: &Endpoint) -> Result<List> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum WireNumber {
            Label(String),
            Number(serde_json::Number),
        }
        impl WireNumber {
            fn value(self) -> String {
                match self {
                    Self::Label(s) => s.trim().to_owned(),
                    Self::Number(n) => n.to_string(),
                }
            }
        }
        #[derive(Deserialize)]
        struct Discovery {
            #[serde(rename = "TunerCount", default)]
            tuners: Option<WireNumber>,
            #[serde(rename = "LineupURL", default)]
            lineup: Option<String>,
        }
        #[derive(Deserialize)]
        struct Item {
            #[serde(rename = "GuideNumber")]
            number: WireNumber,
            #[serde(rename = "GuideName")]
            name: String,
            #[serde(rename = "URL")]
            url: String,
            #[serde(rename = "DRM", default)]
            drm: serde_json::Value,
            #[serde(rename = "GuideID", default)]
            guide_id: Option<String>,
        }
        let endpoint = |name: &str| base.join(name).ok_or(Problem::Address);
        let mut discovery = self
            .net
            .read(&Document::Http(endpoint("discover.json")?), 256 * 1024)
            .await
            .ok()
            .and_then(|(_, s)| serde_json::from_str::<Discovery>(&s).ok());
        let count = discovery
            .as_mut()
            .and_then(|d| d.tuners.take())
            .and_then(|n| n.value().parse::<u16>().ok())
            .filter(|s| *s > 0);
        let streams = match (count, self.limits) {
            (Some(n), Some(limit)) => n.min(limit),
            _ => count.or(self.limits).unwrap_or(1),
        }
        .min(256);
        let lineup = discovery
            .and_then(|d| d.lineup)
            .and_then(|url| base.join(&url))
            .and_then(|url| self.net.check(url).ok())
            .unwrap_or(endpoint("lineup.json")?);
        let (_, body) = self
            .net
            .read(&Document::Http(lineup), DIRECTORY_LIMIT)
            .await?;
        let entries: Vec<serde_json::Value> =
            serde_json::from_str(&body).map_err(|_| Problem::Format)?;
        let mut list = List {
            rows: vec![],
            streams,
            guide: None,
            skipped: 0,
        };
        if entries.len() > MAX_CHANNELS {
            return Err(Problem::Large);
        }
        for row in entries {
            // Receivers can advertise inactive stations without a stream.
            // One bad row should not discard the rest of the lineup.
            let Ok(item) = serde_json::from_value::<Item>(row) else {
                list.skipped += 1;
                continue;
            };
            let number = item.number.value();
            if number.is_empty() || item.url.trim().is_empty() {
                list.skipped += 1;
                continue;
            }
            let clear = item.drm.is_null()
                || item.drm == 0
                || item.drm == false
                || item.drm == "0";
            let Some(url) = base
                .join(&item.url)
                .and_then(|url| self.net.check(url).ok())
            else {
                list.skipped += 1;
                continue;
            };
            if !clear {
                continue;
            }
            list.rows.push(Raw {
                key: number.clone(),
                guide_id: item.guide_id.or_else(|| Some(number.clone())),
                number,
                name: item.name,
                group: None,
                transport: Transport::Stream(url),
            });
        }
        Ok(list)
    }
}

fn split_info(info: &str) -> (&str, &str) {
    let mut quote = None;
    for (i, ch) in info.char_indices() {
        match (quote, ch) {
            (Some(open), c) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(ch),
            (None, ',') => return (&info[..i], info[i + 1..].trim()),
            _ => {}
        }
    }
    (info, "")
}

/// Parse EXTINF attributes without splitting commas or spaces in quoted values.
pub(super) fn attrs(mut s: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    while let Some(start) = s.find('=') {
        let key = s[..start]
            .trim_end()
            .rsplit(|c: char| c.is_whitespace() || c == ',')
            .next()
            .unwrap_or("");
        s = s[start + 1..].trim_start();
        let (value, rest) = if s.starts_with(['"', '\'']) {
            let Some(pair) = s[1..].split_once(s.as_bytes()[0] as char) else {
                break;
            };
            pair
        } else {
            s.split_once(|c: char| c.is_whitespace() || c == ',')
                .unwrap_or((s, ""))
        };
        if !key.is_empty() {
            fields.insert(key.to_ascii_lowercase(), value.to_owned());
        }
        s = rest;
    }
    fields
}
