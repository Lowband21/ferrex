//! Finding graphics devices, and what keeps the server from using one.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A graphics device, by what opens it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    /// Intel or AMD on Linux, by its render node.
    Vaapi(PathBuf),
    /// NVIDIA, by its number.
    Nvidia(u32),
    /// The media engine of a Mac.
    Apple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Maker {
    Intel,
    Amd,
    Nvidia,
    Apple,
}

/// A device this machine has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub device: Device,
    pub maker: Maker,
    /// Where it sits and which model it is, to notice when it was replaced.
    pub identity: String,
    /// What people call it, where the system knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Someone may be looking at a screen that this device draws.
    #[serde(default)]
    pub screen: bool,
    /// Why it cannot be used as things are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
}

/// Something the person who runs the server can put right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// The machine has the device, but this container was not given it.
    NotPassedOn { path: PathBuf },
    /// The server's account may not open it. Members of `group` may.
    NoAccess { path: PathBuf, group: u32 },
}

/// The devices of the machine whose file system starts at `root`.
pub fn find(root: &Path) -> Vec<Found> {
    if cfg!(target_os = "macos") {
        return vec![Found {
            device: Device::Apple,
            maker: Maker::Apple,
            identity: std::env::consts::ARCH.into(),
            name: None,
            screen: false,
            problem: None,
        }];
    }
    let mut found = render_nodes(root);
    found.extend(nvidia(root));
    found
}

/// Intel and AMD graphics.
fn render_nodes(root: &Path) -> Vec<Found> {
    let mut nodes = names(&root.join("sys/class/drm"));
    nodes.retain(|name| name.starts_with("renderD"));
    let nodes = nodes.into_iter().filter_map(|node| {
        let about = root.join("sys/class/drm").join(&node).join("device");
        let read = |name: &str| {
            let text = fs::read_to_string(about.join(name)).ok()?;
            Some(text.trim().trim_start_matches("0x").to_owned())
        };
        let vendor = read("vendor")?;
        let maker = match vendor.as_str() {
            "8086" => Maker::Intel,
            "1002" => Maker::Amd,
            // NVIDIA has its own way in, and virtual graphics encode nothing.
            _ => return None,
        };
        let place = fs::canonicalize(&about).ok()?;
        let place = place.file_name()?.to_string_lossy().into_owned();
        let path = Path::new("/dev/dri").join(&node);
        Some(Found {
            maker,
            identity: format!(
                "{node} {place} {vendor}:{}",
                read("device").unwrap_or_default()
            ),
            name: None,
            screen: has_screen(&about),
            problem: problem(root, &path),
            device: Device::Vaapi(path),
        })
    });
    nodes.collect()
}

/// NVIDIA graphics, in the order of their place in the machine, which is how
/// they are numbered (see `CUDA_DEVICE_ORDER` in the tools).
fn nvidia(root: &Path) -> Vec<Found> {
    let all = root.join("proc/driver/nvidia/gpus");
    let gpus = names(&all).into_iter().enumerate();
    let gpus = gpus.map(|(number, place)| {
        let about = fs::read_to_string(all.join(&place).join("information"));
        let about = about.unwrap_or_default();
        let value = |key: &str| {
            let line = about.lines().find(|line| line.starts_with(key))?;
            Some(line.split_once(':')?.1.trim().to_owned())
        };
        let minor = value("Device Minor").unwrap_or(number.to_string());
        let nodes = [
            PathBuf::from("/dev/nvidiactl"),
            PathBuf::from("/dev/nvidia-uvm"),
            PathBuf::from(format!("/dev/nvidia{minor}")),
        ];
        let name = value("Model");
        Found {
            device: Device::Nvidia(number as u32),
            maker: Maker::Nvidia,
            identity: format!(
                "{place} {}",
                name.as_deref().unwrap_or_default()
            ),
            name,
            screen: has_screen(&root.join("sys/bus/pci/devices").join(&place)),
            problem: nodes.iter().find_map(|path| problem(root, path)),
        }
    });
    gpus.collect()
}

/// Whether a screen is plugged into the device at this place in `sys`.
fn has_screen(device: &Path) -> bool {
    let drm = device.join("drm");
    let cards = names(&drm).into_iter().map(|card| drm.join(card));
    let mut sockets = cards.flat_map(|card| {
        names(&card)
            .into_iter()
            .map(move |socket| card.join(socket))
    });
    sockets.any(|socket| {
        fs::read_to_string(socket.join("status"))
            .is_ok_and(|status| status.trim() == "connected")
    })
}

/// The entries of a directory in order, or none if it cannot be read.
fn names(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    let mut names = entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn problem(root: &Path, path: &Path) -> Option<Problem> {
    let here = root.join(path.strip_prefix("/").unwrap_or(path));
    let path = path.to_owned();
    let Ok(about) = fs::metadata(&here) else {
        return Some(Problem::NotPassedOn { path });
    };
    if may_open(&here) {
        return None;
    }
    #[cfg(unix)]
    let group = std::os::unix::fs::MetadataExt::gid(&about);
    #[cfg(not(unix))]
    let group = {
        let _ = about;
        0
    };
    Some(Problem::NoAccess { path, group })
}

/// Asks without opening, which could wake a sleeping device.
#[cfg(unix)]
fn may_open(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the path ends in a zero byte and outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn may_open(path: &Path) -> bool {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .is_ok()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn card(root: &Path, node: &str, place: &str, vendor: &str, model: &str) {
        let device = format!("sys/devices/pci0000:00/{place}");
        write(root, &format!("{device}/vendor"), &format!("{vendor}\n"));
        write(root, &format!("{device}/device"), &format!("{model}\n"));
        let class = root.join("sys/class/drm").join(node);
        fs::create_dir_all(&class).unwrap();
        symlink(root.join(device), class.join("device")).unwrap();
    }

    #[test]
    fn devices_are_found_with_what_keeps_them_from_working() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert_eq!(find(root), []);
        card(root, "renderD128", "0000:00:02.0", "0x8086", "0x3e92");
        card(root, "renderD129", "0000:01:00.0", "0x10de", "0x2782");
        card(root, "renderD130", "0000:05:00.0", "0x1002", "0x73bf");
        card(root, "renderD131", "0000:06:00.0", "0x1af4", "0x1050");
        write(root, "dev/dri/renderD128", "");
        let sockets = "sys/devices/pci0000:00/0000:05:00.0/drm/card1";
        write(
            root,
            &format!("{sockets}/card1-DP-1/status"),
            "disconnected\n",
        );
        write(root, &format!("{sockets}/card1-DP-2/status"), "connected\n");
        write(
            root,
            "proc/driver/nvidia/gpus/0000:01:00.0/information",
            "Model: \t\t NVIDIA GeForce RTX 4070 Ti\nDevice Minor: \t 3\n",
        );
        for node in ["nvidiactl", "nvidia-uvm", "nvidia3"] {
            write(root, &format!("dev/{node}"), "");
        }

        let found = find(root);
        let [intel, amd, nvidia] = &found[..] else {
            panic!("{found:?}")
        };
        assert_eq!(intel.device, Device::Vaapi("/dev/dri/renderD128".into()));
        assert_eq!(intel.identity, "renderD128 0000:00:02.0 8086:3e92");
        assert_eq!((intel.maker, &intel.problem), (Maker::Intel, &None));
        assert_eq!((amd.maker, amd.screen), (Maker::Amd, true));
        assert!(!intel.screen && !nvidia.screen);
        let path = PathBuf::from("/dev/dri/renderD130");
        assert_eq!(amd.problem, Some(Problem::NotPassedOn { path }));
        assert_eq!(nvidia.device, Device::Nvidia(0));
        assert_eq!(nvidia.name.as_deref(), Some("NVIDIA GeForce RTX 4070 Ti"));
        assert_eq!(nvidia.problem, None);

        // The superuser may open anything.
        // SAFETY: only reads who runs this test.
        if unsafe { libc::geteuid() } != 0 {
            let node = root.join("dev/dri/renderD128");
            fs::set_permissions(&node, fs::Permissions::from_mode(0o000))
                .unwrap();
            let problem = find(root).remove(0).problem.unwrap();
            assert!(matches!(problem, Problem::NoAccess { .. }));
        }
    }
}
