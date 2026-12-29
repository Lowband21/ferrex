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
        if !self.enabled(library)
            || item.relative.len() > 2048
            || item.relative.contains('\\')
            || item
                .relative
                .split('/')
                .any(|p| matches!(p, "." | ".." | ""))
        {
            return None;
        }
        let root = self.roots.get(&library)?.get(&item.root)?;
        let search = self.get(client, "File/PathEndsWith")?.query(&[
            ("path", item.relative.as_str()),
            ("include", "XRefs"),
            ("limit", "20"),
        ]);
        let reply = json(search, 1024 * 1024).await?;
        let reference = resolve(&reply, *root, &item.relative, item.bytes)?;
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
        episode_key: Some(format!("anidb:episode:{}", reference.part)),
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
            "SeriesIDs":[{"SeriesID":{"ID":2,"AniDB":4},"EpisodeIDs":[{"ID":9,"AniDB":8}]}]
        });
        let matches = |v: &Value| resolve(v, 3, "Series/01.mkv", 480);
        let hit = matches(&json!([row])).unwrap();
        assert!(matches(&json!([row, row])).is_none());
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
        assert_eq!((result.volume, result.optional), (Some(0), Some(true)));
        ep["AniDB"]["AnimeID"] = json!(31);
        assert!(correction(&hit, &series, &ep).is_none());
    }
}
