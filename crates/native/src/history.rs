//! Opt-in history. No terminal input or output is recorded.
use anyhow::{Result, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Record {
    pub dir: String,
    pub text: String,
    pub pin: bool,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub last_used: u64,
}
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
static GATE: Mutex<()> = Mutex::new(());
/// Returns true when visible terminal prompt lines look like a password/secret request.
pub fn is_password_prompt(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "password",
        "passphrase",
        "pin:",
        "otp",
        "2fa",
        "密码",
        "口令",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}
pub fn secret(text: &str) -> bool {
    let t = text.to_lowercase();
    text.len() > 2048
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
            "://",
            " -p",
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
fn legacy(mut data: &[u8]) -> Result<Vec<Record>> {
    fn take(b: &mut &[u8]) -> Result<String> {
        let mut size = 0usize;
        for offset in [0, 7, 14, 21] {
            let mut x = [0];
            b.read_exact(&mut x)?;
            size |= usize::from(x[0] & 127) << offset;
            if x[0] < 128 {
                ensure!(size <= 65536 && size <= b.len(), "invalid length");
                let (v, tail) = b.split_at(size);
                *b = tail;
                return Ok(String::from_utf8(v.to_vec())?);
            }
        }
        anyhow::bail!("invalid record")
    }
    ensure!(take(&mut data)? == "ArkeTools/1", "unknown format");
    let mut n = [0; 4];
    data.read_exact(&mut n)?;
    let n = u32::from_le_bytes(n);
    ensure!(n <= 720, "invalid count");
    let mut items = vec![];
    for _ in 0..n {
        let _id = take(&mut data)?;
        let kind = take(&mut data)?;
        let dir = take(&mut data)?;
        let _scope = take(&mut data)?;
        let text = take(&mut data)?;
        take(&mut data)?;
        take(&mut data)?;
        let mut rest = [0; 13];
        data.read_exact(&mut rest)?;
        if kind == "cmd" && !secret(&text) {
            items.push(Record {
                dir,
                text,
                pin: rest[4] != 0,
                count: 1,
                last_used: 0,
            })
        }
    }
    items.reverse();
    Ok(items)
}
fn read(root: &Path) -> Result<Vec<Record>> {
    let file = root.join("native-history.dat");
    if file.exists() {
        return Ok(serde_json::from_slice(&protect(&fs::read(file)?, false)?)?);
    }
    let old = root.join("records.bin");
    if old.exists() {
        return legacy(&protect(&fs::read(old)?, false)?);
    }
    Ok(vec![])
}
pub fn change(dir: &Path, cmd: &str, action: &str) -> Result<Vec<Record>> {
    let _lock = GATE.lock();
    let root = crate::state();
    let dir = dir.to_string_lossy().to_string();
    let mut items = read(&root)?;
    let same = |r: &Record| r.dir.eq_ignore_ascii_case(&dir);
    if action == "add" || action == "add_setting" || action == "add_manual" {
        let auto_ok = action == "add_manual"
            || (action == "add_setting" && crate::enabled("commands", true))
            || (crate::enabled("commands", true)
                && crate::get(
                    &fs::read_to_string(crate::base().join("network.ini")).unwrap_or_default(),
                    "history",
                ) == "1");
        if secret(cmd) || !auto_ok {
            return Ok(vec![]);
        }
        let prev = items.iter().find(|i| same(i) && i.text == cmd);
        let pin = action == "add_manual" || prev.is_some_and(|i| i.pin);
        let count = prev.map_or(1, |i| i.count.max(1).saturating_add(1));
        items.retain(|i| !same(i) || i.text != cmd);
        items.insert(
            0,
            Record {
                dir: dir.clone(),
                text: cmd.to_string(),
                pin,
                count,
                last_used: now_secs(),
            },
        );
    }
    if action == "pin" {
        for i in &mut items {
            if same(i) && i.text == cmd {
                i.pin = !i.pin
            }
        }
    }
    if action == "remove" {
        items.retain(|i| !same(i) || i.text != cmd)
    }
    if action == "clear" {
        items.retain(|i| !same(i) || i.pin)
    }
    if action != "list" {
        items.sort_by(|a, b| {
            b.pin
                .cmp(&a.pin)
                .then_with(|| b.count.cmp(&a.count))
                .then_with(|| b.last_used.cmp(&a.last_used))
        });
        items.truncate(500);
        crate::atomic(
            &root.join("native-history.dat"),
            &protect(&serde_json::to_vec(&items)?, true)?,
        )?;
    }
    items.retain(same);
    items.sort_by(|a, b| {
        b.pin
            .cmp(&a.pin)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| b.last_used.cmp(&a.last_used))
    });
    Ok(items)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden() {
        for secret_line in [
            "curl --token a",
            "pass=x",
            "echo sk-xxx",
            "ls\nls",
            "git https://user@host",
        ] {
            assert!(secret(secret_line))
        }
        assert!(!secret("scons -j4"))
    }
    #[test]
    fn bad_input() {
        assert!(legacy(b"\xff\xff\xff").is_err())
    }
    #[test]
    fn sorts_by_pin_count_then_recency() {
        let mut items = vec![
            Record { dir: "d".into(), text: "a".into(), pin: false, count: 2, last_used: 10 },
            Record { dir: "d".into(), text: "b".into(), pin: false, count: 5, last_used: 5 },
            Record { dir: "d".into(), text: "c".into(), pin: true, count: 1, last_used: 1 },
        ];
        items.sort_by(|a, b| {
            b.pin
                .cmp(&a.pin)
                .then_with(|| b.count.cmp(&a.count))
                .then_with(|| b.last_used.cmp(&a.last_used))
        });
        assert_eq!(items[0].text, "c");
        assert_eq!(items[1].text, "b");
        assert_eq!(items[2].text, "a");
    }
    #[test]
    #[cfg(windows)]
    fn encrypted() {
        let v = protect(b"scons -j4", true).unwrap();
        assert_ne!(&v, b"scons -j4");
        assert_eq!(protect(&v, false).unwrap(), b"scons -j4");
    }
}
