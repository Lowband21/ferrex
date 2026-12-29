//! Compare one proposed release with the operator's managed files.
//! Only a relative path from a configured, visible library may leave the server.
use super::*;
use crate::infra::review::Comparison;
use ferrex_core::database::repositories::reviews::Reviews;
use std::path::Path;

pub(in super::super) fn configured(state: &AppState, library: Uuid) -> bool {
    matches!(
        Service::configured(state, library).0,
        Some(Service::Shoko(_))
    )
}

pub(in super::super) async fn check(
    state: &AppState,
    account: Uuid,
    release: &Comparison,
) -> Option<String> {
    let Service::Shoko(profile) =
        Service::configured(state, release.library).0?
    else {
        return None;
    };
    let roots = Reviews::new(state.postgres().pool().clone())
        .anime_paths(account, release.library)
        .await
        .ok()?;
    tokio::time::timeout(
        Duration::from_secs(10),
        ask(&profile, release, &roots),
    )
    .await
    .ok()?
}

async fn ask(
    profile: &shoko::Profile,
    release: &Comparison,
    roots: &[String],
) -> Option<String> {
    let path = Path::new(&release.path);
    let mut candidates = roots.iter().filter_map(|base| {
        Some((base, path.strip_prefix(base).ok()?.to_str()?))
    });
    let (base, relative) = candidates.next()?;
    if candidates.next().is_some() || !path.is_absolute() {
        return None;
    }
    let file = tokio::fs::symlink_metadata(path).await.ok()?;
    if !file.is_file() || file.len() == 0 {
        return None;
    }
    let root = tokio::fs::canonicalize(base).await.ok()?;
    if tokio::fs::canonicalize(path)
        .await
        .ok()?
        .strip_prefix(&root)
        .ok()?
        != Path::new(relative)
    {
        return None;
    }
    let result = profile
        .lookup_release(
            &client().ok()?,
            release.library,
            base,
            relative,
            file.len(),
            &mut HashMap::new(),
        )
        .await?;
    explain(release.film, &result)
}

fn explain(film: bool, result: &LocalCorrection) -> Option<String> {
    let same = result.film? == film;
    let mut subject = result.collection.clone()?;
    if let Some(alias) = result.alias.as_deref() {
        subject.push_str(&format!(" ({alias})"))
    }
    if result.film? {
        subject.push_str(" · Film");
    } else {
        let label = if result.volume == Some(0) {
            "Special"
        } else {
            "Episode"
        };
        subject.push_str(&format!(" · {label} {}", result.number.as_deref()?));
        if let Some(name) = result.title.as_deref() {
            subject.push_str(&format!(" · {name}"))
        }
    }
    let series = result.series_key.as_deref()?.strip_prefix("anidb:anime:")?;
    let part = result
        .episode_key
        .as_deref()?
        .strip_prefix("anidb:episode:")?;
    let advice = if same {
        "Compare the local title and order. Approval keeps the local proposal."
    } else {
        "The file type conflicts with this proposal. Check the library and correct the match before publishing."
    };
    Some(format!(
        "Shoko found {subject} (AniDB anime {series}, episode {part}). {advice}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        http::{HeaderMap, Uri},
    };
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn catalog_shoko_comparison_sends_only_the_relative_location() {
        let files = tempfile::tempdir().unwrap();
        let base = files.path().join("Managed");
        std::fs::create_dir_all(base.join("Harbor")).unwrap();
        let path = base.join("Harbor/01.mkv");
        std::fs::write(&path, [0u8; 480]).unwrap();
        let roots = [base.to_string_lossy().into_owned()];
        let library = Uuid::new_v4();
        let mut release = Comparison {
            library,
            version: 11,
            path: path.to_string_lossy().into_owned(),
            film: false,
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let routes=Router::new().fallback(move |address:Uri,headers:HeaderMap|{
            let log=seen.clone();
            async move{
                assert_eq!(headers["apikey"],"test-shoko-fixture");
                log.lock().unwrap().push(address.to_string());
                Json(match address.path(){
                    "/api/v3/File/PathEndsWith"=>json!([{
                        "Size":480,"Locations":[{"ManagedFolderID":3,"RelativePath":"Harbor/01.mkv"}],
                        "SeriesIDs":[{"SeriesID":{"ID":2,"AniDB":4},"EpisodeIDs":[{"ID":9,"AniDB":8,
                "FileSize":480,"Percentage":{"Start":0,"End":100,"Size":100,"Group":1}}]}]
                    }]),
                    "/api/v3/Series/2"=>json!({"IDs":{"ID":2},"Name":"Harbor",
                        "AniDB":{"ID":4,"Type":"TVSeries","Titles":[{"Name":"港"}]}}),
                    "/api/v3/Episode/9"=>json!({"IDs":{"ID":9},"Name":"The Quay",
                        "AniDB":{"ID":8,"AnimeID":4,"Type":"Special","EpisodeNumber":1}}),
                    _=>json!({})
                })
            }
        });
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let profile = serde_json::from_value::<shoko::Profile>(json!({
            "key":"test-shoko-fixture",
            "endpoint":format!("http://{}",listener.local_addr().unwrap()),
            "roots":{(library.to_string()):{(roots[0].clone()):3}}
        }))
        .unwrap();
        let listening =
            tokio::spawn(async move { axum::serve(listener, routes).await });
        assert!(
            ask(&profile, &release, &[roots[0].clone(), roots[0].clone()])
                .await
                .is_none()
        );
        assert!(
            ask(&profile, &release, &["/different".into()])
                .await
                .is_none()
        );
        assert!(calls.lock().unwrap().is_empty());
        let note = ask(&profile, &release, &roots).await.unwrap();
        assert!(
            note.contains("港")
                && note.contains("Special 1")
                && note.contains("The Quay")
        );
        assert!(note.contains("anime 4, episode 8"));
        release.film = true;
        assert!(
            ask(&profile, &release, &roots)
                .await
                .unwrap()
                .contains("conflicts")
        );
        std::fs::write(&path, [0u8; 481]).unwrap();
        assert!(ask(&profile, &release, &roots).await.is_none());
        let requests = calls.lock().unwrap();
        assert_eq!(requests.len(), 7);
        assert!(requests[0].contains("path=Harbor%2F01.mkv"));
        assert!(
            requests
                .iter()
                .all(|u| !u.contains("Managed") && !u.contains("fixture"))
        );
        listening.abort();
    }
}
