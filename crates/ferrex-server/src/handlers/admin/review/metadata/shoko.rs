//! Shoko v3. Resolve a path inside a configured managed folder and
//! cross-check byte length, local IDs and AniDB identities. Never use a
//! suffix alone, infer a single episode from a range or trust a stream URL.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    endpoint: String,
    key: String,
    roots: HashMap<Uuid, HashMap<String, u32>>,
}

impl Profile {
    pub(super) fn enabled(&self, library: Uuid) -> bool {
        let Ok(url) = url::Url::parse(&self.endpoint) else {
            return false;
        };
        let local = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        (url.scheme() == "https" || local && url.scheme() == "http")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
            && url.path() == "/"
            && (16..=4096).contains(&self.key.len())
            && self.key.bytes().all(|c| c.is_ascii_graphic())
            && self.roots.get(&library).is_some_and(|items| {
                !items.is_empty()
                    && items.len() <= 128
                    && items.values().all(|v| *v > 0)
            })
    }

    fn get(&self, client: &Client, path: &str) -> Option<RequestBuilder> {
        let mut key = reqwest::header::HeaderValue::from_str(&self.key).ok()?;
        key.set_sensitive(true);
        let mut url = url::Url::parse(&self.endpoint).ok()?;
        url.set_path(&format!("/api/v3/{path}"));
        Some(client.get(url).header("apikey", key))
    }

    async fn evidence(
        &self,
        client: &Client,
        name: &str,
        cache: &mut HashMap<String, Value>,
    ) -> Option<Value> {
        if let Some(item) = cache.get(name) {
            return Some(item.clone());
        }
        let data = json(
            self.get(client, name)?
                .query(&[("includeDataFrom", "AniDB")]),
            512 * 1024,
        )
        .await?;
        if cache.len() < 24 {
            cache.insert(name.into(), data.clone());
        }
        Some(data)
    }

    pub(super) async fn lookup(
        &self,
        client: &Client,
        library: Uuid,
        item: &ReviewInput,
        cache: &mut HashMap<String, Value>,
    ) -> Option<LocalCorrection> {
        let release = item.release.as_ref()?;
        let mut candidate = self
            .lookup_release(
                client,
                library,
                &item.root,
                &item.relative,
                item.bytes,
                cache,
            )
            .await?;
        // A match can supply missing IDs. Never overwrite a known cut,
        // another provider's identity or an operator's grouping key.
        if !preserves_identity(release, &mut candidate) {
            return None;
        }
        Some(candidate)
    }

    pub(super) async fn lookup_release(
        &self,
        client: &Client,
        library: Uuid,
        root: &str,
        relative: &str,
        bytes: u64,
        cache: &mut HashMap<String, Value>,
    ) -> Option<LocalCorrection> {
        if !self.enabled(library)
            || relative.len() > 2048
            || relative.contains('\\')
            || relative.split('/').any(|p| matches!(p, "." | ".." | ""))
        {
            return None;
        }
        let root = self.roots.get(&library)?.get(root)?;
        let search = self.get(client, "File/PathEndsWith")?.query(&[
            ("path", relative),
            ("include", "XRefs"),
            ("limit", "20"),
        ]);
        let reply = json(search, 1024 * 1024).await?;
        let reference = resolve(&reply, *root, relative, bytes)?;
        let series = self
            .evidence(client, &format!("Series/{}", reference.series), cache)
            .await?;
        let episode = self
            .evidence(client, &format!("Episode/{}", reference.episode), cache)
            .await?;
        correction(&reference, &series, &episode)
    }
}

struct Reference {
    series: u32,
    episode: u32,
    anime: u32,
    part: u32,
}

fn id(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?).ok().filter(|n| *n > 0)
}

fn preserves_identity(
    release: &ferrex_core::api::types::catalog::AnimeTags,
    candidate: &mut LocalCorrection,
) -> bool {
    if let Some(previous) = &release.series_key {
        // tvshow.nfo names the entity implicitly.
        let equivalent = candidate
            .series_key
            .as_deref()
            .and_then(|v| v.strip_prefix("anidb:anime:"))
            .is_some_and(|number| {
                previous.strip_prefix("anidb:") == Some(number)
            });
        if !equivalent && candidate.series_key.as_ref() != Some(previous) {
            return false;
        }
        candidate.series_key = Some(previous.clone());
    }
    let proposed = candidate.catalog_match.map(|m| m.reference());
    release
        .episode_key
        .as_ref()
        .is_none_or(|old| proposed.as_ref() == Some(old))
        && release
            .catalog_match
            .is_none_or(|old| candidate.catalog_match == Some(old))
}

fn resolve(
    files: &Value,
    root: u32,
    relative: &str,
    bytes: u64,
) -> Option<Reference> {
    let choices = files.as_array()?;
    if choices.len() >= 20 || bytes == 0 {
        return None;
    }
    let mut hits = choices.iter().filter(|f| {
        f["Size"].as_u64() == Some(bytes)
            && f["IsIgnored"].as_bool() != Some(true)
            && f["Locations"].as_array().is_some_and(|locations| {
                locations.iter().any(|l| {
                    let folder = id(&l["ManagedFolderID"])
                        .or_else(|| id(&l["ImportFolderID"]));
                    folder == Some(root)
                        && l["IsAccessible"].as_bool() != Some(false)
                        && l["RelativePath"].as_str().is_some_and(|path| {
                            path.replace('\\', "/").trim_start_matches('/')
                                == relative
                        })
                })
            })
    });
    let file = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    let [series] = file["SeriesIDs"].as_array()?.as_slice() else {
        return None;
    };
    let [episode] = series["EpisodeIDs"].as_array()?.as_slice() else {
        return None;
    };
    // A single cross-reference may be just one part of an episode.
    // Check both the computed interval and the unrounded percentage.
    let coverage = &episode["Percentage"];
    if coverage["Start"].as_u64() != Some(0)
        || coverage["End"].as_u64() != Some(100)
        || coverage["Size"].as_u64() != Some(100)
        || coverage["Group"].as_u64() != Some(1)
    {
        return None;
    }
    if episode["FileSize"]
        .as_u64()
        .is_some_and(|n| n != 0 && n != bytes)
    {
        return None;
    }
    Some(Reference {
        series: id(&series["SeriesID"]["ID"])?,
        episode: id(&episode["ID"])?,
        anime: id(&series["SeriesID"]["AniDB"])?,
        part: id(&episode["AniDB"])?,
    })
}

fn correction(
    reference: &Reference,
    series: &Value,
    episode: &Value,
) -> Option<LocalCorrection> {
    let show = &series["AniDB"];
    let ep = &episode["AniDB"];
    if id(&series["IDs"]["ID"])? != reference.series
        || id(&episode["IDs"]["ID"])? != reference.episode
        || id(&show["ID"])? != reference.anime
        || id(&ep["ID"])? != reference.part
        || id(&ep["AnimeID"])? != reference.anime
        || episode["IsHidden"].as_bool() == Some(true)
    {
        return None;
    }
    let name = label(&series["Name"]).or_else(|| label(&show["Title"]))?;
    let alias = show["Titles"]
        .as_array()
        .and_then(|titles| {
            titles
                .iter()
                .filter_map(|t| label(&t["Name"]))
                .find(|s| s != &name)
        })
        .or_else(|| label(&show["Title"]).filter(|s| s != &name));
    let regular = match ep["Type"].as_str()?.to_ascii_lowercase().as_str() {
        "episode" | "normal" => true,
        "special" => false,
        _ => return None,
    };
    let film = regular && show["Type"].as_str()?.eq_ignore_ascii_case("movie");
    let number = id(&ep["EpisodeNumber"])?;
    if number > u16::MAX as u32 {
        return None;
    }
    let title = if film {
        Some(name.clone())
    } else {
        label(&episode["Name"]).or_else(|| label(&ep["Title"]))
    };
    Some(LocalCorrection {
        title,
        alias,
        film: Some(film),
        collection: Some(name),
        series_key: Some(format!("anidb:anime:{}", reference.anime)),
        catalog_match: Some(
            ferrex_core::api::types::catalog::ReleaseMatch::AniDb {
                anime: reference.anime,
                episode: reference.part,
            },
        ),
        number: (!film).then(|| number.to_string()),
        volume: (!regular).then_some(0),
        absolute: (regular && !film).then(|| number.to_string()),
        optional: (!regular).then_some(true),
        released: ep["AirDate"].as_str().and_then(|day| day.parse().ok()),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_shoko_rejects_a_suffix_collision_wrong_folder_and_multi_episode_file()
     {
        let mut row = json!({
            "Size":480,"Locations":[{"ManagedFolderID":3,"RelativePath":"/Series/01.mkv"}],
            "SeriesIDs":[{"SeriesID":{"ID":2,"AniDB":4},"EpisodeIDs":[{"ID":9,"AniDB":8,
                "FileSize":480,"Percentage":{"Start":0,"End":100,"Size":100,"Group":1}}]}]
        });
        let matches = |v: &Value| resolve(v, 3, "Series/01.mkv", 480);
        let hit = matches(&json!([row])).unwrap();
        assert!(matches(&json!([row, row])).is_none());
        for coverage in [
            Value::Null,
            json!({"Start":0,"End":50,"Size":50,"Group":2}),
            json!({"Start":50,"End":100,"Size":50,"Group":2}),
            json!({"Start":0,"End":100,"Size":95,"Group":1}),
            json!({"Start":0,"End":100,"Size":100,"Group":2}),
        ] {
            let mut split = row.clone();
            split["SeriesIDs"][0]["EpisodeIDs"][0]["Percentage"] = coverage;
            assert!(matches(&json!([split])).is_none());
        }
        assert!(resolve(&json!([row]), 3, "01.mkv", 480).is_none());
        assert!(resolve(&json!([row]), 1, "Series/01.mkv", 480).is_none());
        assert!(resolve(&json!([row]), 3, "Series/01.mkv", 481).is_none());
        row["SeriesIDs"][0]["EpisodeIDs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"ID":6,"AniDB":7}));
        assert!(matches(&json!([row])).is_none());
        let series = json!({"IDs":{"ID":2},"Name":"The Voyage",
            "AniDB":{"ID":4,"Type":"TVSeries","Titles":[{"Name":"航海"}]}});
        let mut ep = json!({"IDs":{"ID":9},"Name":"On shore",
            "AniDB":{"ID":8,"AnimeID":4,"Type":"Special","EpisodeNumber":1}});
        let result = correction(&hit, &series, &ep).unwrap();
        assert_eq!(result.alias.as_deref(), Some("航海"));
        use ferrex_core::api::types::catalog::AnimeTags;
        let mut known = AnimeTags {
            series_key: Some("anidb:4".into()),
            ..Default::default()
        };
        let mut checked = result.clone();
        assert!(preserves_identity(&known, &mut checked));
        assert_eq!(known.series_key, checked.series_key);
        known.episode_key = Some("manual:9".into());
        assert!(!preserves_identity(&known, &mut result.clone()));
        known.episode_key = None;
        for key in ["tmdb:4", "anidb:5", "anidb:anime:77"] {
            known.series_key = Some(key.into());
            assert!(!preserves_identity(&known, &mut result.clone()));
        }
        assert_eq!((result.volume, result.optional), (Some(0), Some(true)));
        ep["AniDB"]["AnimeID"] = json!(31);
        assert!(correction(&hit, &series, &ep).is_none());
    }
}
