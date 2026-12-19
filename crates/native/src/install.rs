//! Per-user native distribution. The wizard and the installed app use the same
//! binary. Only a setup copy carries a checksummed trailer.
use crate::{KEYS, MODES, atomic, get};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, System::Threading::*, UI::WindowsAndMessaging::*};
pub const VERSION: &str = "0.13.2-ysj.6";
pub const CIDR: &str = "10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,fc00::/7";
const REG: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Arke-YSJ";
const TRAILER: &[u8] = b"ARKEN5!\n";
pub const LINKS: [&str; 3] = [
    "Arke (YSJ).lnk",
    "Arke 网络与隐私.lnk",
    "Arke 恢复资源管理器.lnk",
];
const FILES: &[&str] = &[
    "arke.exe",
    "ArkeSettings.exe",
    "ArkeShell.exe",
    "LICENSE",
    "NOTICE",
    "README.zh-CN.md",
    "network.ini",
    "Remote/native.json",
    "Serial/native.json",
    "integration.once",
];
const LEGACY: &[&str] = &[
    "ArkeTools.exe",
    "ArkePanel.exe",
    "ArkePanel.exe.config",
    "Panel-NOTICES.txt",
    "WebView2Loader.dll",
    "Microsoft.Web.WebView2.Core.dll",
    "Microsoft.Web.WebView2.WinForms.dll",
    "Remote.pkg",
    "Serial.pkg",
    "Remote/ArkeRemote.exe",
    "Serial/ArkeSerial.exe",
    "Remote/ArkeRemote.exe.config",
    "Remote/Microsoft.Web.WebView2.Core.dll",
    "Remote/Microsoft.Web.WebView2.WinForms.dll",
    "Remote/WebView2Loader.dll",
    "Remote/Renci.SshNet.dll",
    "Remote/BouncyCastle.Cryptography.dll",
    "Remote/Microsoft.Bcl.AsyncInterfaces.dll",
    "Remote/Microsoft.Bcl.Cryptography.dll",
    "Remote/Microsoft.Extensions.DependencyInjection.Abstractions.dll",
    "Remote/Microsoft.Extensions.Logging.Abstractions.dll",
    "Remote/System.Buffers.dll",
    "Remote/System.Formats.Asn1.dll",
    "Remote/System.Memory.dll",
    "Remote/System.Numerics.Vectors.dll",
    "Remote/System.Runtime.CompilerServices.Unsafe.dll",
    "Remote/System.Threading.Tasks.Extensions.dll",
    "Remote/System.ValueTuple.dll",
    "Remote/NOTICES.txt",
    "Firewall.ps1",
];
pub const SERIAL: &str = "Arke Rust serial 5\n";
pub fn level(s: &str) -> usize {
    MODES.iter().position(|&v| v == s).unwrap_or(0)
}
pub fn max() -> usize {
    level(option_env!("ARKE_NETWORK_MAX").unwrap_or("offline"))
}
pub fn programs() -> Result<PathBuf> {
    let p =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?).join("Programs");
    ensure!(p.is_absolute(), "invalid install path");
    Ok(p)
}
pub fn app() -> Result<PathBuf> {
    Ok(programs()?.join("Arke-YSJ"))
}
pub fn trailer(path: &Path) -> Option<usize> {
    let mut f = fs::File::open(path).ok()?;
    f.seek(SeekFrom::End(-41)).ok()?;
    let mut bytes = [0; 9];
    f.read_exact(&mut bytes).ok()?;
    (&bytes[..8] == TRAILER).then_some(usize::from(bytes[8]).min(max()))
}
pub fn unpack(path: &Path) -> Result<Vec<u8>> {
    let mut b = fs::read(path)?;
    let n = b.len().checked_sub(41).context("missing payload")?;
    ensure!(
        &b[n..n + 8] == TRAILER
            && b[n + 8] as usize <= max()
            && b[n + 9..] == Sha256::digest(&b[..n + 9])[..],
        "package verification failed"
    );
    b.truncate(n);
    Ok(b)
}
#[derive(Clone, Debug)]
pub struct Options {
    pub mode: usize,
    pub trusted: String,
    pub flags: [bool; 5],
    pub tools: Vec<String>,
    pub folders: usize,
    pub upgrade: bool,
}
impl Options {
    pub fn load(text: Option<&str>, default: usize) -> Self {
        let raw = text.unwrap_or_default();
        let mut flags = ["api", "warm", "admin", "history", "desktop"].map(|k| get(raw, k) == "1");
        if text.is_none() {
            flags[0] = true
        }
        let tools = if text.is_none() {
            crate::DEFAULTS
        } else {
            get(raw, "tools")
        }
        .split(',')
        .filter(|k| KEYS.contains(k) && !matches!(*k, "ssh" | "external"))
        .map(str::to_owned)
        .collect();
        Self {
            mode: if text.is_none() {
                default
            } else {
                level(get(raw, "mode"))
            }
            .min(max()),
            trusted: if get(raw, "trusted").is_empty() {
                CIDR.into()
            } else {
                get(raw, "trusted").into()
            },
            flags,
            tools,
            folders: if text.is_some() { 3 } else { 0 },
            upgrade: text.is_some(),
        }
    }
    pub fn config(&self) -> Result<String> {
        ensure!(
            self.mode <= max()
                && self.trusted.len() <= 1024
                && !self.trusted.chars().any(char::is_control),
            "invalid policy"
        );
        for item in self.trusted.split(',') {
            let (addr, bits) = item.trim().split_once('/').context("CIDR")?;
            let ip = addr.parse::<std::net::IpAddr>()?;
            let n = bits.parse::<u8>()?;
            ensure!(n > 0 && n <= if ip.is_ipv4() { 32 } else { 128 }, "CIDR")
        }
        let list = KEYS
            .iter()
            .copied()
            .filter(|&k| self.has(k) && (k != "remote" || max() == 2))
            .collect::<Vec<_>>();
        Ok(format!(
            "mode={}\ntrusted={}\napi={}\nwarm={}\nadmin={}\nhistory={}\ndesktop={}\ntools={}\n",
            MODES[self.mode],
            self.trusted,
            self.flags[0] as u8,
            (self.flags[1] && self.mode == 2) as u8,
            self.flags[2] as u8,
            (self.flags[3] && self.has("commands")) as u8,
            self.flags[4] as u8,
            list.join(",")
        ))
    }
    pub fn has(&self, k: &str) -> bool {
        self.tools.iter().any(|s| s == k)
    }
    pub fn toggle(&mut self, k: &str) {
        if self.has(k) {
            self.tools.retain(|s| s != k)
        } else if KEYS.contains(&k) {
            self.tools.push(k.into())
        }
    }
}
struct Tx {
    old: Vec<(PathBuf, Option<PathBuf>)>,
    backup: PathBuf,
    commit: bool,
}
impl Tx {
    fn new(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let backup = dir.join(format!(
            "backup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&backup)?;
        Ok(Self {
            old: vec![],
            backup,
            commit: false,
        })
    }
    fn replace(&mut self, p: PathBuf, contents: Option<&[u8]>) -> Result<()> {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
            crate::term::safe_local(parent)?;
        }
        let prev = if p.try_exists()? {
            crate::term::safe_local(&p)?;
            ensure!(p.is_file(), "unexpected directory {}", p.display());
            let old = self.backup.join(self.old.len().to_string());
            fs::rename(&p, &old)
                .with_context(|| format!("close Arke before updating {}", p.display()))?;
            Some(old)
        } else {
            None
        };
        self.old.push((p.clone(), prev));
        if let Some(data) = contents {
            atomic(&p, data)?;
            ensure!(fs::read(&p)? == data, "installed file mismatch")
        }
        Ok(())
    }
    fn replace_link(&mut self, p: PathBuf, target: &Path, fallback: &[u8]) -> Result<()> {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
            crate::term::safe_local(parent)?;
        }
        let prev = if p.try_exists()? {
            crate::term::safe_local(&p)?;
            ensure!(p.is_file(), "unexpected directory {}", p.display());
            let old = self.backup.join(self.old.len().to_string());
            fs::rename(&p, &old)
                .with_context(|| format!("close Arke before updating {}", p.display()))?;
            Some(old)
        } else {
            None
        };
        self.old.push((p.clone(), prev));
        if fs::hard_link(target, &p).is_err() {
            atomic(&p, fallback)?;
        }
        ensure!(
            fs::metadata(&p)?.len() == fallback.len() as u64,
            "installed file mismatch"
        );
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        let log = self
            .old
            .iter()
            .map(|(p, _)| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(self.backup.join("destinations.txt"), log)?;
        self.commit = true;
        Ok(())
    }
}
impl Drop for Tx {
    fn drop(&mut self) {
        if !self.commit {
            for (p, old) in self.old.iter().rev() {
                let _ = fs::remove_file(p);
                if let Some(old) = old {
                    let _ = fs::rename(old, p);
                }
            }
        }
    }
}
fn configure(tx: &mut Tx, root: &Path, o: &Options) -> Result<()> {
    let settings = o.config()?;
    tx.replace(
        root.join("Remote/native.json"),
        (o.mode == 2 && o.has("remote")).then_some(crate::REMOTE.as_bytes()),
    )?;
    tx.replace(
        root.join("Serial/native.json"),
        o.has("serial").then_some(SERIAL.as_bytes()),
    )?;
    tx.replace(root.join("network.ini"), Some(settings.as_bytes()))?;
    if o.folders < 3 {
        tx.replace(
            root.join("integration.once"),
            Some(["off", "folders", "win-e"][o.folders].as_bytes()),
        )?;
    }
    Ok(())
}
pub fn change(o: &Options) -> Result<()> {
    let root = app()?;
    let mut tx = Tx::new(&programs()?.join("Arke-YSJ-Recovery"))?;
    configure(&mut tx, &root, o)?;
    tx.finish()
}
pub fn install(
    root: &Path,
    exe: &[u8],
    o: &Options,
    register: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let dir = root.join("Arke-YSJ");
    let guard = root.join("Arke-YSJ-Recovery");
    fs::create_dir_all(root)?;
    crate::term::safe_local(root)?;
    let mut tx = Tx::new(&guard)?;
    for name in LEGACY {
        let path = dir.join(name);
        if path.try_exists()? {
            tx.replace(path, None)?;
        }
    }
    let main_exe = dir.join("arke.exe");
    tx.replace(main_exe.clone(), Some(exe))?;
    for file in ["ArkeSettings.exe", "ArkeShell.exe"] {
        tx.replace_link(dir.join(file), &main_exe, exe)?;
    }
    let guard_exe = guard.join("arke.exe");
    tx.replace(guard_exe.clone(), Some(exe))?;
    for file in ["Recovery.exe", "Restore.exe"] {
        tx.replace_link(guard.join(file), &guard_exe, exe)?;
    }
    for (name, data) in [
        ("LICENSE", include_bytes!("../../../LICENSE").as_slice()),
        ("NOTICE", include_bytes!("../../../NOTICE").as_slice()),
        (
            "README.zh-CN.md",
            include_bytes!("../../../distribution/NATIVE.zh-CN.md").as_slice(),
        ),
    ] {
        tx.replace(dir.join(name), Some(data))?
    }
    configure(&mut tx, &dir, o)?;
    register()?;
    tx.finish()
}
pub fn uninstall(root: &Path) -> Result<()> {
    let dir = root.join("Arke-YSJ");
    let guard = root.join("Arke-YSJ-Recovery");
    let mut tx = Tx::new(&guard)?;
    for name in FILES.iter().chain(LEGACY) {
        let path = dir.join(name);
        if path.try_exists()? {
            tx.replace(path, None)?;
        }
    }
    tx.replace(guard.join("arke.exe"), None)?;
    tx.finish()?;
    // Do not retain extra copies of optional components after uninstall.
    for (_, file) in &tx.old {
        if let Some(file) = file {
            let _ = fs::remove_file(file);
        }
    }
    Ok(())
}
pub fn registry(remove: bool) -> Result<()> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    if remove {
        let _ = hk.delete_subkey(REG);
        return Ok(());
    }
    let app = app()?;
    let recovery = programs()?.join("Arke-YSJ-Recovery/Recovery.exe");
    let (key, _) = hk.create_subkey(REG)?;
    key.set_value("DisplayName", &"Arke (YSJ)")?;
    key.set_value("DisplayVersion", &VERSION)?;
    key.set_value("DisplayIcon", &app.join("arke.exe").display().to_string())?;
    key.set_value("InstallLocation", &app.display().to_string())?;
    key.set_value(
        "UninstallString",
        &format!("\"{}\" --uninstall", recovery.display()),
    )?;
    Ok(())
}
fn instance(pid: u32, path: &Path) -> bool {
    // SAFETY: Opening a process with limited query rights is safe for any PID.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return false;
    }
    let mut b = vec![0u16; 32768];
    let mut n = b.len() as u32;
    // SAFETY: `h` is a valid non-null process handle and `b` has capacity `n` UTF-16 code units.
    let ok = unsafe { QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut n) };
    // SAFETY: `h` is a valid open handle owned by this function and closed once.
    unsafe {
        CloseHandle(h);
    }
    ok != 0
        && String::from_utf16_lossy(&b[..n as usize]).eq_ignore_ascii_case(&path.to_string_lossy())
}
fn ready(path: &Path) -> bool {
    unsafe extern "system" fn check(h: HWND, arg: isize) -> i32 {
        // SAFETY: `h` is supplied by `EnumWindows`.
        let visible = unsafe { IsWindowVisible(h) };
        // SAFETY: `h` is supplied by `EnumWindows`.
        let owner = unsafe { GetWindow(h, GW_OWNER) };
        if visible == 0 || !owner.is_null() {
            return 1;
        }
        // SAFETY: `arg` points to the caller's stack `(PathBuf, bool)` for the synchronous `EnumWindows` call.
        let (path, found) = unsafe { &mut *(arg as *mut (PathBuf, bool)) };
        let mut pid = 0;
        // SAFETY: `h` is valid and `pid` is a writable stack `u32`.
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
        }
        // SAFETY: `SendMessageTimeoutW` probes window responsiveness without dereferencing pointers.
        if !instance(pid, path) {
            return 1;
        }
        // SAFETY: WM_NULL has no pointer payload and the target is an Arke window.
        let responsive =
            unsafe { SendMessageTimeoutW(h, 0, 0, 0, SMTO_ABORTIFHUNG, 250, std::ptr::null_mut()) };
        if responsive != 0 {
            *found = true;
            return 0;
        }
        1
    }
    let mut state = (path.to_owned(), false);
    // SAFETY: `state` stays alive on the stack for the entire synchronous `EnumWindows` call.
    unsafe {
        EnumWindows(Some(check), &mut state as *mut _ as isize);
    }
    state.1
}
pub fn stop() -> Result<()> {
    let exe = app()?.join("arke.exe");
    if !exe.is_file() {
        return Ok(());
    }
    let mut child = Command::new(&exe).arg("--quit").spawn()?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(24) {
        if child.try_wait()?.is_some() && !ready(&exe) {
            std::thread::sleep(Duration::from_millis(350));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150))
    }
    anyhow::bail!("请先完成文件操作并退出 Arke")
}
pub fn restore() -> Result<()> {
    let exe = programs()?.join("Arke-YSJ-Recovery/Restore.exe");
    let p = app()?;
    if p.exists() {
        atomic(&p.join("integration.once"), b"off")?
    }
    ensure!(
        Command::new(exe)
            .arg("--restore-explorer")
            .status()?
            .success(),
        "恢复失败"
    );
    Ok(())
}
fn failures(dir: &Path, now: u64) -> Result<bool> {
    let file = dir.join("failures-native.txt");
    let mut times = fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .filter_map(|s| s.parse::<u64>().ok())
        .filter(|&s| s <= now && now - s <= 60)
        .take(4)
        .collect::<Vec<_>>();
    times.push(now);
    atomic(
        &file,
        times
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            .as_bytes(),
    )?;
    Ok(times.len() >= 3)
}
pub fn launch(args: &[String]) -> Result<()> {
    ensure!(args.len() <= 2, "unexpected launch arguments");
    let a = args.get(1).map_or("--home", String::as_str);
    let exe = app()?.join("arke.exe");
    let missing = !exe.is_file();
    if a.eq_ignore_ascii_case("-Embedding") || a.eq_ignore_ascii_case("/Embedding") {
        if missing {
            return restore();
        }
        Command::new(exe).arg("-Embedding").spawn()?;
        return Ok(());
    }
    ensure!(
        a == "--home"
            || Path::new(a).is_absolute()
            || a.starts_with("::{")
            || a.starts_with("shell:"),
        "invalid folder"
    );
    let gate = crate::base().join("fallback.lock");
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&gate)?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    drop(lock);
    let timeout = Duration::from_secs(if ready(&exe) { 2 } else { 5 });
    if !missing && let Ok(mut child) = Command::new(&exe).arg(a).spawn() {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if child.try_wait()?.is_some_and(|s| !s.success()) {
                break;
            }
            if ready(&exe) {
                std::thread::sleep(Duration::from_millis(320));
                if ready(&exe) {
                    return Ok(());
                }
            }
            std::thread::sleep(Duration::from_millis(90))
        }
    }
    let lock = fs::OpenOptions::new().write(true).open(&gate)?;
    lock.try_lock()?;
    if missing
        || failures(
            &crate::base(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs(),
        )
        .unwrap_or(true)
    {
        let _ = restore();
    }
    let explorer = crate::term::system_exe("")
        .parent()
        .context("windows")?
        .join("explorer.exe");
    let mut cmd = Command::new(explorer);
    if a != "--home" {
        cmd.arg(a);
    }
    cmd.spawn()?;
    std::thread::sleep(Duration::from_millis(1500));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_threshold() {
        let root = tempfile::tempdir().unwrap();
        for (now, ok) in [(100, false), (101, false), (155, true), (230, false)] {
            assert_eq!(failures(root.path(), now).unwrap(), ok)
        }
    }
    #[test]
    fn package_integrity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup");
        let mut b = b"sample".to_vec();
        b.extend(TRAILER);
        b.push(0);
        b.extend(Sha256::digest(&b));
        fs::write(&path, &b).unwrap();
        assert_eq!(unpack(&path).unwrap(), b"sample");
        b[0] = 9;
        fs::write(&path, b).unwrap();
        assert!(unpack(&path).is_err())
    }
    #[test]
    fn change_modes_and_rollback() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("Arke-YSJ");
        let mut o = Options::load(None, 2);
        assert!(!o.has("remote") && !o.has("serial"));
        install(root.path(), b"before", &o, || Ok(())).unwrap();
        fs::write(target.join("personal"), b"mine").unwrap();
        o.toggle("remote");
        o.toggle("serial");
        assert!(
            install(root.path(), b"after", &o, || anyhow::bail!(
                "simulate failure"
            ))
            .is_err()
        );
        assert_eq!(fs::read(target.join("arke.exe")).unwrap(), b"before");
        assert!(!target.join("Remote/native.json").exists());
        for mode in 0..=max() {
            o.mode = mode;
            install(root.path(), b"new", &o, || Ok(())).unwrap();
            assert_eq!(target.join("Remote/native.json").is_file(), mode == 2);
            assert!(target.join("Serial/native.json").exists());
        }
        o.trusted = "127.0.0.1/32\nmode=manual".into();
        assert!(o.config().is_err());
        uninstall(root.path()).unwrap();
        assert!(!target.join("arke.exe").exists());
        assert!(target.join("personal").is_file());
    }
}
