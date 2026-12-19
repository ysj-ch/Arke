//! Native Windows distribution services. No UI, web renderer or command listener.
pub mod term;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
pub use vt100;
pub const KEYS: [&str; 13] = [
    "search",
    "files",
    "preview",
    "projects",
    "disk",
    "sync",
    "workspaces",
    "commands",
    "external",
    "ssh",
    "remote",
    "serial",
    "resource",
];
pub const MODES: [&str; 3] = ["offline", "intranet", "manual"];
pub const DEFAULTS: &str = "search,files,preview,projects,disk,sync,workspaces,commands";
pub fn base() -> PathBuf {
    std::env::current_exe()
        .expect("application path")
        .parent()
        .unwrap()
        .to_owned()
}
pub fn state() -> PathBuf {
    let root = base();
    if root.join("data").is_dir() {
        root.join("data/tools")
    } else {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Arke-YSJ/Tools")
    }
}
pub fn atomic(p: &Path, data: &[u8]) -> io::Result<()> {
    let folder = p.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let tmp = p.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut f = fs::File::create_new(&tmp)?;
    use std::io::Write;
    let result = f.write_all(data).and_then(|_| f.sync_all());
    drop(f);
    let result = result.and_then(|_| fs::rename(&tmp, p));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
pub fn get<'a>(cfg: &'a str, name: &str) -> &'a str {
    let mut keys = cfg
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(n, _)| *n == name);
    match (keys.next(), keys.next()) {
        (Some((_, v)), None) => v.trim(),
        _ => "",
    }
}
pub fn allowed(cfg: &str, key: &str, external: bool) -> bool {
    let mode = get(cfg, "mode");
    MODES.contains(&mode)
        && (!external || (mode == "manual" && option_env!("ARKE_NETWORK_MAX") == Some("manual")))
        && KEYS.contains(&key)
        && get(cfg, "tools").split(',').any(|k| k == key)
}
fn component_present(name: &str, expected: &[u8]) -> bool {
    use std::sync::OnceLock;
    static REMOTE_OK: OnceLock<bool> = OnceLock::new();
    static SERIAL_OK: OnceLock<bool> = OnceLock::new();
    let check = || fs::read(base().join(name)).ok().as_deref() == Some(expected);
    match name {
        "Remote/native.json" => *REMOTE_OK.get_or_init(check),
        "Serial/native.json" => *SERIAL_OK.get_or_init(check),
        _ => check(),
    }
}
pub fn enabled(key: &str, external: bool) -> bool {
    #[cfg(windows)]
    if key == "serial" && !component_present("Serial/native.json", install::SERIAL.as_bytes()) {
        return false;
    }
    if key == "remote" && !component_present("Remote/native.json", REMOTE.as_bytes()) {
        return false;
    }
    if let Some(policy) = arke_core::network_policy::active() {
        return KEYS.contains(&key) && policy.tool_enabled(key, external);
    }
    let cfg = fs::read_to_string(base().join("network.ini")).unwrap_or_default();
    allowed(&cfg, key, external)
}
pub const REMOTE: &str = include_str!("../resources/remote.json");
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Layout {
    pub mode: String,
    pub bottom: i32,
    pub right: i32,
    pub width: i32,
    pub height: i32,
    pub font: i32,
    pub follow: u8,
    pub escape: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            mode: "bottom".into(),
            bottom: 326,
            right: 526,
            width: 960,
            height: 580,
            font: 14,
            follow: 1,
            escape: false,
        }
    }
}
impl Layout {
    pub fn decode(input: &[u8]) -> Self {
        let mut l: Self = serde_json::from_slice(input).unwrap_or_default();
        if !matches!(l.mode.as_str(), "bottom" | "right" | "float") {
            l.mode = "bottom".into()
        }
        l.bottom = l.bottom.clamp(180, 1600);
        l.right = l.right.clamp(300, 1900);
        l.font = l.font.clamp(10, 26);
        l.follow = l.follow.min(2);
        l.width = l.width.clamp(420, 3000);
        l.height = l.height.clamp(210, 2000);
        l
    }
    pub fn load() -> Self {
        Self::decode(&fs::read(state().join("Panel/layout.json")).unwrap_or_default())
    }
    pub fn save(&self) -> io::Result<()> {
        atomic(
            &state().join("Panel/layout.json"),
            &serde_json::to_vec(self)?,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts() {
        assert_eq!(Layout::decode(b"!!").mode, "bottom");
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("Panel/layout.json");
        assert_eq!(Layout::decode(br#"{"mode":"other"}"#).mode, "bottom");
        for m in ["float", "bottom", "right"] {
            let a = Layout {
                mode: m.into(),
                right: 420,
                ..Default::default()
            };
            atomic(&file, &serde_json::to_vec(&a).unwrap()).unwrap();
            let l = Layout::decode(&fs::read(&file).unwrap());
            assert_eq!(l.mode, m);
            assert_eq!(l.right, 420)
        }
    }
    #[test]
    fn policy() {
        for cfg in [
            "",
            "mode=intranet\ntools=remote",
            "mode=manual\ntools=commands",
            "mode=manual\nmode=manual\ntools=remote",
            "mode=offline\ntools=remote",
            "mode=manual\ntools=remote\ntools=remote",
        ] {
            assert!(!allowed(cfg, "remote", true));
        }
    }
}

pub mod everything;
pub mod history;
#[cfg(windows)]
pub mod install;
pub mod ssh_config;
pub mod tools;
