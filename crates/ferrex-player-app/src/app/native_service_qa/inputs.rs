//! Existing normal-service inputs, bounded before normal runtime bootstrap.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use ferrex_core::player_prelude::{LibraryId, MediaID};
use serde::Deserialize;
use serde_json::{Value, json};

use ferrex_player_auth::DeviceIdentity;

const INPUT_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
pub(crate) struct Credentials {
    pub username: String,
    pub password: String,
    pub device_id: uuid::Uuid,
}

#[derive(Clone, Copy)]
pub(crate) struct HomeCase {
    pub library: LibraryId,
    pub cold_media: MediaID,
    pub continue_media: MediaID,
}

pub(crate) struct Inputs {
    pub manifest: Value,
    pub origin: String,
    pub output: PathBuf,
    pub home: Option<HomeCase>,
    pub credentials: Option<Credentials>,
    config: PathBuf,
    profile_dirs: Vec<PathBuf>,
}

fn environment_path(key: &str) -> Result<PathBuf, String> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .ok_or_else(|| format!("missing {key}"))
}

fn bounded_json(path: &Path, private: bool) -> Result<Value, String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| "missing QA input")?;
    if !metadata.is_file() || metadata.len() > INPUT_BYTES {
        return Err("QA input must be a bounded regular file".into());
    }
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o777 != 0o600 {
            return Err("QA credentials require mode 0600".into());
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| "open QA input")?
        .take(INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "read QA input")?;
    if bytes.len() as u64 > INPUT_BYTES {
        return Err("QA input grew".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid QA JSON".into())
}

/// Refuse symlink traversal and paths outside this immutable run root.
fn owned_path(path: &Path, root: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path == root
        || !path.starts_with(root)
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("QA path escapes run root".into());
    }
    let mut cursor = root.to_path_buf();
    for component in path
        .strip_prefix(root)
        .map_err(|_| "QA path root")?
        .components()
    {
        cursor.push(component);
        if let Ok(metadata) = fs::symlink_metadata(&cursor)
            && metadata.file_type().is_symlink()
        {
            return Err("QA owned path traverses symlink".into());
        }
    }
    Ok(())
}

impl Inputs {
    pub fn home(&self) -> Result<HomeCase, String> {
        self.home.ok_or_else(|| "Home fixture required".to_string())
    }
    pub fn load() -> Result<Self, String> {
        let path = environment_path("FERREX_NATIVE_SERVICE_MANIFEST")?;
        let manifest = bounded_json(&path, false)?;
        let root = path
            .parent()
            .ok_or("manifest parent")?
            .canonicalize()
            .map_err(|_| "manifest root")?;
        let source = std::env::var("FERREX_NATIVE_SOURCE_REVISION")
            .map_err(|_| "missing frozen client revision")?;
        let listening = manifest["schema_version"] == 2
            && manifest["scenario"] == "library-playback-v1";
        if source.len() != 40
            || !source.bytes().all(|c| c.is_ascii_hexdigit())
            || manifest["source_revision"] != source
            || (!listening && manifest["schema_version"] != 1)
        {
            return Err("QA source/schema binding mismatch".into());
        }
        let origin = manifest["origin"].as_str().ok_or("QA origin")?.to_owned();
        if origin
            .strip_prefix("http://127.0.0.1:")
            .and_then(|p| p.parse::<u16>().ok())
            .is_none_or(|p| p == 0)
        {
            return Err("QA requires an explicit loopback origin".into());
        }
        for key in ["run_id", "account_id", "server_id"] {
            let value = manifest[key].as_str().ok_or("missing QA identity")?;
            if value.is_empty() || value.len() > 128 {
                return Err("QA identity bound".into());
            }
        }
        for key in ["account_id", "server_id"] {
            if manifest[key]
                .as_str()
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .is_none_or(|id| id.is_nil())
            {
                return Err("invalid QA account/server identity".into());
            }
        }
        if !listening {
            for (key, expected) in [
                ("expected_total", 3210),
                ("expected_movies", 2796),
                ("expected_series", 414),
                ("expected_filtered", 1605),
            ] {
                if manifest[key].as_u64() != Some(expected) {
                    return Err(
                        "normal038 fixed fixture count binding mismatch".into(),
                    );
                }
            }
        }
        let mut profile_dirs = Vec::new();
        for key in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            let dir = environment_path(key)?;
            owned_path(&dir, &root)?;
            if dir.exists()
                && fs::read_dir(&dir)
                    .map_err(|_| "read QA profile")?
                    .next()
                    .is_some()
            {
                return Err("preserve previous QA profile".into());
            }
            profile_dirs.push(dir);
        }
        let output = environment_path("FERREX_DESIGN_CAPTURE_DIR")?;
        owned_path(&output, &root)?;
        if output.exists()
            && fs::read_dir(&output)
                .map_err(|_| "read QA output")?
                .next()
                .is_some()
        {
            return Err("preserve previous QA output".into());
        }
        let owned = profile_dirs
            .iter()
            .chain(std::iter::once(&output))
            .collect::<Vec<_>>();
        for (index, left) in owned.iter().enumerate() {
            if owned
                .iter()
                .skip(index + 1)
                .any(|right| left.starts_with(right) || right.starts_with(left))
            {
                return Err(
                    "QA output/profile directories must be disjoint".into()
                );
            }
        }
        let credentials_path =
            environment_path("FERREX_NATIVE_SERVICE_CREDENTIALS")?;
        owned_path(&credentials_path, &root)?;
        let credentials: Credentials =
            serde_json::from_value(bounded_json(&credentials_path, true)?)
                .map_err(|_| "invalid private QA credentials")?;
        if credentials.username.is_empty()
            || credentials.username.len() > 512
            || credentials.password.is_empty()
            || credentials.password.len() > 4096
            || credentials.device_id.is_nil()
        {
            return Err("QA credential bounds".into());
        }
        let home = if listening {
            if credentials.username != "anna"
                || manifest["fixture"] != "generated-music-anime"
            {
                return Err("listening fixture binding mismatch".into());
            }
            None
        } else {
            let parse = |key: &str| {
                serde_json::from_value(manifest[key].clone())
                    .map_err(|_| format!("invalid QA {key}"))
            };
            let cold_media: MediaID = parse("cold_media")?;
            let continue_media: MediaID = parse("continue_media")?;
            if !matches!(continue_media, MediaID::Movie(_))
                || continue_media == cold_media
            {
                return Err("QA Continue requires a distinct real Movie".into());
            }
            let library =
                serde_json::from_value(manifest["library_id"].clone())
                    .map_err(|_| "invalid QA library")?;
            Some(HomeCase {
                library,
                cold_media,
                continue_media,
            })
        };
        Ok(Self {
            manifest,
            origin,
            output,
            home,
            credentials: Some(credentials),
            config: profile_dirs[0].clone(),
            profile_dirs,
        })
    }

    pub async fn prepare_profile(&self) -> Result<(), String> {
        for dir in self
            .profile_dirs
            .iter()
            .chain(std::iter::once(&self.output))
        {
            fs::create_dir_all(dir).map_err(|_| "create owned QA directory")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
                    .map_err(|_| "private QA directory mode")?;
            }
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let mut owner = options
            .open(self.output.join("desktop038-owner.json"))
            .map_err(|_| "QA output already owned")?;
        owner.write_all(serde_json::to_string(&json!({"run_id":self.manifest["run_id"],
            "source_revision":self.manifest["source_revision"],"pid":std::process::id()}))
            .map_err(|_| "QA owner encoding")?.as_bytes()).map_err(|_| "QA owner write")?;
        owner.sync_all().map_err(|_| "QA owner flush")?;
        let credentials =
            self.credentials.as_ref().ok_or("QA credentials consumed")?;
        // A second process could have populated the freshly validated
        // profile before this one acquired ownership.
        if self
            .config
            .join("ferrex-player/device.json")
            .try_exists()
            .map_err(|_| "read QA identity")?
        {
            return Err("preserve previous QA identity".into());
        }
        DeviceIdentity {
            id: credentials.device_id,
            fingerprint: format!(
                "catalog-integration-{}",
                self.manifest["run_id"].as_str().unwrap()
            ),
            created_at: chrono::Utc::now(),
            name: "Isolated catalog integration".into(),
        }
        .save()
        .await
        .map_err(|_| "save normal QA device identity")?;
        let preference_dir = self.config.join("ferrex-player");
        fs::create_dir_all(&preference_dir)
            .map_err(|_| "create QA preferences")?;
        let mut preferences = options
            .open(preference_dir.join("library-views-v1.json"))
            .map_err(|_| "preserve QA preferences")?;
        preferences.write_all(br#"{"version":1,"preferences":{"browse":"Wide","collections":"Wide","channels":"Wide"}}"#)
            .map_err(|_| "write normal QA preferences")?;
        preferences
            .sync_all()
            .map_err(|_| "flush QA preferences".to_owned())
    }
}
