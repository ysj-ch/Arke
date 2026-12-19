//! Opt-in command records. No keystroke stream or terminal transcript is stored.
use anyhow::{Result, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct Record {
    pub dir: String,
    pub text: String,
    pub pin: bool,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub last_used: u64,
    pub project: Option<String>,
    pub success: Option<bool>,
    pub millis: u64,
}
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
static GATE: Mutex<()> = Mutex::new(());
pub fn secret(text: &str) -> bool {
    let t = text.to_lowercase();
    let risky_p = t.split_whitespace().any(|s| {
        s.starts_with("-p")
            && !matches!(
                s,
                "-path" | "-literalpath" | "-parallel" | "-pretty" | "-profile"
            )
    }) && !matches!(
        t.split_whitespace().next(),
        Some("cargo" | "git" | "rustup" | "npm")
    );
    risky_p
        || text.len() > 2048
        || text.chars().count() > 512
        || text
            .chars()
            .any(|c| matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || text.trim().is_empty()
        || text.chars().any(char::is_control)
        || [
            "pass",
            "token",
            "secret",
            "credential",
            "bearer",
            "authorization",
            "apikey",
            "api_key",
            "api-key",
            "privatekey",
            "private-key",
            "access_key",
            "cookie",
            "private_key",
            "client_secret",
            "ssh-rsa",
            "ssh-ed25519",
            "--header",
            " -h ",
            "otp=",
            "pwd=",
            "口令",
            "令牌",
            "read-host",
            "arkepreviousdir",
            "://",
            " -u",
            " /p",
            " /user:",
            "--auth",
            "ghp_",
            "gho_",
            "sk-",
            "akia",
            "密码",
            "密钥",
        ]
        .iter()
        .any(|x| t.contains(x))
}
#[cfg(windows)]
fn protect(data: &[u8], save: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    ensure!(data.len() <= 8388608, "history too large");
    let blob = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    let ok = if save {
        // SAFETY: `blob` points to `data` which stays alive during `CryptProtectData`, and `out` is initialized.
        unsafe {
            CryptProtectData(
                &blob,
                null(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    } else {
        // SAFETY: `blob` points to `data` which stays alive during `CryptUnprotectData`, and `out` is initialized.
        unsafe {
            CryptUnprotectData(
                &blob,
                null_mut(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    ensure!(ok != 0 && !out.pbData.is_null(), "DPAPI failed");
    // SAFETY: DPAPI returned success with a non-null buffer of `out.cbData` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    // SAFETY: `out.pbData` was allocated by DPAPI and must be released once with `LocalFree`.
    unsafe {
        LocalFree(out.pbData.cast());
    }
    Ok(bytes)
}
#[cfg(not(windows))]
fn protect(_: &[u8], _: bool) -> Result<Vec<u8>> {
    anyhow::bail!("DPAPI unavailable")
}
const FILE: &str = "native-commands-v2.dat";
const TTL: u64 = 180 * 24 * 60 * 60;

fn project(dir: &Path) -> Option<String> {
    dir.ancestors()
        .filter(|p| p.parent().is_some())
        .find(|p| {
            [
                ".git",
                ".svn",
                "SConstruct",
                "CMakeLists.txt",
                "Cargo.toml",
                "pyproject.toml",
            ]
            .iter()
            .any(|marker| crate::term::safe_entry(&p.join(marker)))
        })
        .and_then(Path::to_str)
        .map(str::to_owned)
}
fn prune(items: &mut Vec<Record>, now: u64) {
    items.retain(|r| !secret(&r.text) && (r.pin || now.saturating_sub(r.last_used) <= TTL));
    items.sort_by_key(|r| std::cmp::Reverse((r.pin, r.last_used, r.count)));
    items.truncate(500);
}
fn read(root: &Path) -> Result<Vec<Record>> {
    let file = root.join(FILE);
    let meta = match fs::symlink_metadata(&file) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.len() <= 8388608 && crate::term::safe_entry(&file),
        "invalid history file"
    );
    Ok(serde_json::from_slice(&protect(&fs::read(file)?, false)?)?)
}
fn save(root: &Path, items: &[Record]) -> Result<()> {
    Ok(crate::atomic(
        &root.join(FILE),
        &protect(&serde_json::to_vec(items)?, true)?,
    )?)
}
fn apply(
    items: &mut Vec<Record>,
    dir: &str,
    cmd: &str,
    action: &str,
    status: Option<(bool, u64)>,
) -> Result<()> {
    let same = |r: &Record| r.dir.eq_ignore_ascii_case(dir);
    let matches = |r: &Record| same(r) && r.text == cmd;
    match action {
        "capture" | "add_manual" => {
            ensure!(!secret(cmd), "invalid command");
            let manual = action == "add_manual";
            let prev = items
                .iter()
                .position(matches)
                .map(|i| items.remove(i))
                .unwrap_or_default();
            let mut item = Record {
                dir: dir.to_owned(),
                text: cmd.to_owned(),
                pin: manual || prev.pin,
                project: project(Path::new(dir)),
                last_used: now_secs(),
                ..prev
            };
            if !manual {
                item.count = item.count.saturating_add(1);
                item.success = status.map(|v| v.0);
                item.millis = status.map_or(0, |v| v.1);
            }
            items.insert(0, item);
        }
        "pin" => {
            if let Some(r) = items.iter_mut().find(|r| matches(r)) {
                r.pin = !r.pin
            }
        }
        "clear" => items.retain(|r| !same(r) || r.pin),
        "remove" => items.retain(|r| !matches(r)),
        "list" => (),
        _ => anyhow::bail!("invalid history operation"),
    }
    Ok(())
}

fn access(dir: &Path, cmd: &str, action: &str, status: Option<(bool, u64)>) -> Result<Vec<Record>> {
    crate::term::safe_local(dir)?;
    ensure!(dir.is_dir(), "invalid folder");
    let dir = dir
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("invalid folder"))?;
    let _guard = GATE.lock();
    let root = crate::state();
    // Validate every existing ancestor before creating or reading the store.
    for (index, parent) in root
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .enumerate()
    {
        if index == 0 {
            crate::term::safe_local(parent)?;
            continue;
        }
        match fs::symlink_metadata(parent) {
            Ok(_) => crate::term::safe_local(parent)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    let mut items = read(&root)?;
    let old = items.len();
    prune(&mut items, now_secs());
    apply(&mut items, dir, cmd, action, status)?;
    if action != "list" || old != items.len() {
        prune(&mut items, now_secs());
        save(&root, &items)?;
    }
    Ok(items)
}
pub fn record(dir: &Path, cmd: &str, status: Option<(bool, u64)>) -> Result<()> {
    if !crate::enabled("commands", true) || secret(cmd) || cmd.starts_with(char::is_whitespace) {
        return Ok(());
    }
    access(dir, cmd, "capture", status).map(|_| ())
}
pub fn change(dir: &Path, cmd: &str, action: &str) -> Result<Vec<Record>> {
    ensure!(action != "capture", "invalid history operation");
    let mut items = access(dir, cmd, action, None)?;
    items.retain(|r| r.dir.eq_ignore_ascii_case(&dir.to_string_lossy()));
    Ok(items)
}
fn ranked(
    mut items: Vec<Record>,
    dir: &str,
    root: Option<&str>,
    query: &str,
    global: bool,
) -> Vec<Record> {
    let scope = |r: &Record| {
        if r.dir.eq_ignore_ascii_case(dir) {
            0
        } else if root
            .zip(r.project.as_deref())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            1
        } else {
            2
        }
    };
    let query = query.trim().to_lowercase();
    items.retain(|r| (global || scope(r) < 2) && r.text.to_lowercase().contains(&query));
    items.sort_by_key(|r| {
        (
            scope(r),
            !r.pin,
            !r.text.to_lowercase().starts_with(&query),
            r.success == Some(false),
            std::cmp::Reverse((r.last_used / 86400, r.count, r.last_used)),
        )
    });
    let mut seen = std::collections::HashSet::new();
    items.retain(|r| seen.insert(r.text.clone()));
    items.truncate(8);
    items
}
pub fn suggest(dir: &Path, query: &str, same_project: bool, global: bool) -> Result<Vec<Record>> {
    let items = access(dir, "", "list", None)?;
    let root = if same_project { project(dir) } else { None };
    Ok(ranked(
        items,
        &dir.to_string_lossy(),
        root.as_deref(),
        query,
        global,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden() {
        for line in [
            "curl --token a",
            "pass=x",
            "echo sk-xxx",
            "ls\nls",
            "git https://user@host",
            "echo \u{202e}a",
            "Read-Host -AsSecureString",
            "aws_secret_access_key=x",
            "cookie=X",
            "pwd=123",
            "git -c http.extraheader=Authorization",
        ] {
            assert!(secret(line));
        }
        assert!(!secret("scons -j4"));
        assert!(!secret("cargo test -p arke-native"));
        assert!(secret("mysql -pxxx"));
        assert!(secret("mysql -p xxx"));
    }
    #[test]
    fn directory_scope_pin_count_and_retention() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        let mut items = vec![];
        for ok in [false, true] {
            apply(&mut items, dir, "scons", "capture", Some((ok, 12))).unwrap();
        }
        assert_eq!(
            (
                items.len(),
                items[0].count,
                items[0].success,
                items[0].millis
            ),
            (1, 2, Some(true), 12)
        );
        apply(&mut items, dir, "scons", "pin", None).unwrap();
        apply(&mut items, dir, "other", "capture", None).unwrap();
        apply(&mut items, dir, "", "clear", None).unwrap();
        assert_eq!(items.len(), 1);
        apply(&mut items, dir, "old", "capture", None).unwrap();
        prune(&mut items, now_secs() + TTL + 1);
        assert_eq!(items.len(), 1);
        assert!(items[0].pin);
        apply(&mut items, dir, "scons", "remove", None).unwrap();
        assert!(items.is_empty());
        assert!(apply(&mut items, dir, "ls", "add", None).is_err());
    }
    #[test]
    fn project_ranking_never_blends_duplicates_or_other_scopes() {
        let items = ["D", "P", "X", "D"]
            .into_iter()
            .map(|name| Record {
                dir: name.into(),
                text: format!("git {name}"),
                pin: name == "X",
                project: Some(if name == "X" { "other" } else { "proj" }.into()),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        assert_eq!(ranked(items.clone(), "d", None, "gi", false).len(), 1);
        let rows = ranked(items.clone(), "d", Some("proj"), "GIT", false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].dir, "D");
        assert_eq!(rows[1].dir, "P");
        assert_eq!(
            ranked(items.clone(), "d", Some("proj"), "git", true).len(),
            3
        );
        assert!(ranked(items, "d", None, "none", true).is_empty());
    }
    #[cfg(windows)]
    #[test]
    fn private_store_ignores_old_files_and_fails_closed_on_damage() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for old in ["native-history.dat", "records.bin"] {
            fs::write(root.join(old), b"untouched").unwrap();
        }
        assert!(read(root).unwrap().is_empty());
        save(
            root,
            &[Record {
                text: "scons".into(),
                ..Default::default()
            }],
        )
        .unwrap();
        assert_eq!(read(root).unwrap()[0].text, "scons");
        fs::write(root.join(FILE), b"corrupt").unwrap();
        assert!(read(root).is_err());
        assert_eq!(fs::read(root.join("records.bin")).unwrap(), b"untouched");
    }
    #[test]
    #[cfg(windows)]
    fn encrypted() {
        let v = protect(b"scons -j4", true).unwrap();
        assert_ne!(&v, b"scons -j4");
        assert_eq!(protect(&v, false).unwrap(), b"scons -j4");
    }
}
