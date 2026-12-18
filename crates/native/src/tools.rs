//! Bounded, cancellable file operations used by the existing explorer.
use crate::term::safe_local;
use anyhow::{Result, ensure};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
pub fn checksum(p: &Path, stop: &AtomicBool) -> Result<String> {
    use md5::{Digest as D10, Md5};
    use sha2::{Digest, Sha256, Sha512};
    safe_local(p)?;
    let mut f = File::open(p)?;
    ensure!(f.metadata()?.is_file(), "file required");
    let (mut a, mut b, mut c, mut d) = (
        Sha256::new(),
        Sha512::new(),
        Md5::new(),
        crc32fast::Hasher::new(),
    );
    let mut buf = vec![0; 128 * 1024];
    loop {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let v = &buf[..n];
        a.update(v);
        b.update(v);
        c.update(v);
        d.update(v);
    }
    let hex = |s: &[u8]| s.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok(format!(
        "SHA256   {}\nSHA512   {}\nMD5        {:x}\nCRC32     {:08x}",
        hex(&a.finalize()),
        hex(&b.finalize()),
        c.finalize(),
        d.finalize()
    ))
}
pub fn preview(p: &Path) -> Result<String> {
    safe_local(p)?;
    let mut b = Vec::new();
    File::open(p)?.take(65536).read_to_end(&mut b)?;
    let kind = p
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let mut lines = vec![format!(
        "{}   ·   {} B",
        p.display(),
        fs::metadata(p)?.len()
    )];
    if b.starts_with(b"\x7fELF") && b.len() >= 20 {
        lines.push(format!(
            "ELF {} · {} endian · Machine {:#x}",
            if b[4] == 2 { 64 } else { 32 },
            if b[5] == 2 { "big" } else { "little" },
            if b[5] == 2 {
                u16::from_be_bytes([b[18], b[19]])
            } else {
                u16::from_le_bytes([b[18], b[19]])
            }
        ));
    } else if kind == "hex" {
        for l in std::str::from_utf8(&b)?.lines().take(500) {
            let s = l.strip_prefix(':').unwrap_or("");
            let ok = s.len() >= 10
                && s.len() % 2 == 0
                && s.bytes().all(|c| c.is_ascii_hexdigit())
                && u8::from_str_radix(&s[..2], 16).is_ok_and(|n| n as usize * 2 + 10 == s.len())
                && (0..s.len())
                    .step_by(2)
                    .map(|n| u8::from_str_radix(&s[n..n + 2], 16).unwrap())
                    .fold(0u8, u8::wrapping_add)
                    == 0;
            lines.push(format!("{}   {}", if ok { "✓" } else { "!" }, l));
        }
        return Ok(lines.join("\n"));
    } else if !matches!(kind.as_str(), "bin" | "elf" | "axf") && !b.contains(&0) {
        return Ok(String::from_utf8_lossy(&b).into_owned());
    }
    for (i, c) in b.chunks(16).take(512).enumerate() {
        lines.push(format!(
            "{:08x}   {:48}   {}",
            i * 16,
            c.iter().map(|n| format!("{n:02X} ")).collect::<String>(),
            c.iter()
                .map(|&n| if n.is_ascii_graphic() { n as char } else { '.' })
                .collect::<String>()
        ))
    }
    Ok(lines.join("\n"))
}
fn summary(root: &Path, p: &Path) -> bool {
    p == root
        || !matches!(
            p.file_name().and_then(|s| s.to_str()),
            Some(
                ".git"
                    | ".env"
                    | ".ssh"
                    | ".svn"
                    | ".aws"
                    | "System Volume Information"
                    | "$RECYCLE.BIN"
            )
        ) && safe_local(p).is_ok()
}
fn walk(root: &Path) -> impl Iterator<Item = walkdir::DirEntry> + '_ {
    walkdir::WalkDir::new(root)
        .follow_links(false)
        .max_depth(80)
        .into_iter()
        .filter_entry(move |e| summary(root, e.path()))
        .take(100000)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
}
pub fn disk(dir: &Path, stop: &AtomicBool) -> Result<String> {
    safe_local(dir)?;
    let mut rows = vec![];
    let mut total = 0u64;
    for e in walk(dir) {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        let size = e.metadata()?.len();
        total = total.saturating_add(size);
        rows.push((size, e.into_path()))
    }
    rows.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut out = format!("{} files  ·  {} B  ·  Top 250\n", rows.len(), total);
    for (n, p) in rows.into_iter().take(250) {
        out.push_str(&format!("{n:>14}    {}\n", p.display()))
    }
    Ok(out)
}
pub fn sync(
    dir: &Path,
    to: &Path,
    approved: Option<&std::collections::HashSet<std::path::PathBuf>>,
    stop: &AtomicBool,
) -> Result<(String, std::collections::HashSet<std::path::PathBuf>)> {
    let mut paths = std::collections::HashSet::new();
    let apply = approved.is_some();
    safe_local(dir)?;
    safe_local(to)?;
    let a = dir.canonicalize()?.to_string_lossy().to_lowercase();
    let b = to.canonicalize()?.to_string_lossy().to_lowercase();
    ensure!(
        !Path::new(&a).starts_with(&b) && !Path::new(&b).starts_with(&a),
        "choose separate roots"
    );
    let mut lines = vec![];
    for e in walk(dir) {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        let rel = e.path().strip_prefix(dir)?;
        if approved.is_some_and(|p| !p.contains(rel)) {
            continue;
        }
        let dst = to.join(rel);
        let mut parent = to.to_owned();
        for c in rel.parent().unwrap_or(Path::new("")).components() {
            parent.push(c);
            if parent.try_exists()? {
                safe_local(&parent)?
            } else {
                break;
            }
        }
        if dst.try_exists()? {
            continue;
        }
        ensure!(lines.len() < 5000, "limit 5000");
        if apply {
            let folder = dst.parent().unwrap();
            fs::create_dir_all(folder)?;
            safe_local(folder)?;
            let mut src = File::open(e.path())?;
            let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
            let mut buf = [0; 65536];
            loop {
                ensure!(!stop.load(Ordering::Relaxed), "cancelled");
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                tmp.write_all(&buf[..n])?
            }
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(&dst)?;
        }
        paths.insert(rel.to_owned());
        lines.push(rel.display().to_string())
    }
    Ok((
        format!(
            "{}   →   {}\n{}   {}\n{}",
            dir.display(),
            to.display(),
            if apply { "Copied" } else { "Missing" },
            lines.len(),
            lines.join("\n")
        ),
        paths,
    ))
}
fn run(bin: &Path, args: &[&str], root: &Path, stop: &AtomicBool) -> Result<String> {
    safe_local(root)?;
    safe_local(bin)?;
    ensure!(bin.is_absolute() && bin.is_file(), "program unavailable");
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pipe = child.stdout.take().unwrap();
    let read = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = pipe.take(4 * 1024 * 1024).read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if stop.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(25) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("cancelled / timed out")
        }
        std::thread::sleep(Duration::from_millis(40))
    }
    let data = read.join().map_err(|_| anyhow::anyhow!("reader stopped"))?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}
pub fn project(dir: &Path, stop: &AtomicBool) -> Result<String> {
    safe_local(dir)?;
    let mut lines = vec![];
    let mut git = false;
    let mut svn = false;
    for p in dir.ancestors() {
        for k in [
            ".git",
            ".svn",
            "Cargo.toml",
            "SConstruct",
            "CMakeLists.txt",
            "Makefile",
            "pyproject.toml",
        ] {
            let path = p.join(k);
            if path.exists() {
                git |= k == ".git";
                svn |= k == ".svn";
                lines.push(path.display().to_string())
            }
        }
    }
    if crate::enabled("projects", true) {
        let root = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default());
        if git {
            for bin in [root.join("Git/cmd/git.exe"), root.join("Git/bin/git.exe")] {
                if bin.is_file() {
                    for args in [
                        vec!["status", "--short", "--branch"],
                        vec!["log", "--oneline", "-25"],
                        vec!["diff", "--stat", "--no-ext-diff", "--no-textconv"],
                    ] {
                        let mut a = vec![
                            "--no-pager",
                            "-c",
                            "core.fsmonitor=false",
                            "-c",
                            "core.hooksPath=NUL",
                        ];
                        a.extend(args);
                        lines.push(run(&bin, &a, dir, stop)?)
                    }
                    break;
                }
            }
        }
        if svn {
            let bin = root.join("TortoiseSVN/bin/svn.exe");
            if bin.is_file() {
                lines.push(run(&bin, &["status", "--non-interactive"], dir, stop)?)
            }
        }
    }
    Ok(lines.join("\n"))
}
pub fn search(dir: &Path, query: &str, stop: &AtomicBool) -> Result<Vec<PathBuf>> {
    safe_local(dir)?;
    let q = query.trim();
    ensure!(!q.is_empty() && q.len() <= 512, "empty query");
    if let Some(q) = q.strip_prefix("rg:").map(str::trim) {
        ensure!(!q.is_empty(), "empty query");
        if crate::enabled("search", true) {
            let code = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                .join("Programs/Microsoft VS Code");
            let mut paths =
                vec![code.join("resources/app/node_modules/@vscode/ripgrep/bin/rg.exe")];
            if let Ok(entries) = code.read_dir() {
                for e in entries.flatten().take(100) {
                    paths.push(e.path().join("resources/app/node_modules.asar.unpacked/@vscode/ripgrep-universal/bin/win32-x64/rg.exe"));
                }
            }
            if let Some(rg) = paths.into_iter().find(|p| p.is_file()) {
                let result = run(
                    &rg,
                    &[
                        "--no-config",
                        "--files-with-matches",
                        "-0",
                        "-i",
                        "-F",
                        "--max-filesize",
                        "2M",
                        "--",
                        q,
                        ".",
                    ],
                    dir,
                    stop,
                )?;
                return Ok(result
                    .split('\0')
                    .filter(|s| !s.is_empty())
                    .map(|s| dir.join(s.trim_start_matches(".\\")))
                    .take(1000)
                    .collect());
            }
        }
        let mut rows = vec![];
        let q = q.to_lowercase();
        for e in walk(dir) {
            ensure!(!stop.load(Ordering::Relaxed), "cancelled");
            if e.metadata().is_ok_and(|m| m.len() <= 2097152)
                && fs::read_to_string(e.path()).is_ok_and(|s| s.to_lowercase().contains(&q))
            {
                rows.push(e.into_path());
                if rows.len() >= 1000 {
                    break;
                }
            }
        }
        return Ok(rows);
    }
    if crate::enabled("search", true)
        && let Ok(rows) = crate::everything::find(dir, q)
    {
        return Ok(rows);
    }
    let q = q.to_lowercase();
    Ok(walk(dir)
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().contains(&q))
        .take(1000)
        .map(|e| e.into_path())
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn files() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("中文 ' &.bin");
        fs::write(&p, b"abc").unwrap();
        let stop = AtomicBool::new(false);
        assert!(checksum(&p, &stop).unwrap().contains("ba7816bf"));
        assert!(preview(&p).unwrap().contains("61 62 63"));
        assert!(disk(t.path(), &stop).unwrap().contains("3 B"));
        assert_eq!(search(t.path(), "rg:abc", &stop).unwrap(), vec![p.clone()]);
        let b = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".env"), b"do not copy").unwrap();
        let (_, approved) = sync(t.path(), b.path(), None, &stop).unwrap();
        fs::write(t.path().join("later.txt"), b"late").unwrap();
        assert_eq!(b.path().read_dir().unwrap().count(), 0);
        sync(t.path(), b.path(), Some(&approved), &stop).unwrap();
        assert!(!b.path().join("later.txt").exists());
        assert!(!b.path().join(".env").exists());
        fs::write(&p, b"new").unwrap();
        sync(t.path(), b.path(), Some(&approved), &stop).unwrap();
        assert!(!b.path().join("later.txt").exists());
        assert_eq!(
            fs::read(b.path().join(p.file_name().unwrap())).unwrap(),
            b"abc"
        );
        assert!(sync(t.path(), t.path(), None, &stop).is_err());
        stop.store(true, Ordering::Relaxed);
        assert!(checksum(&p, &stop).is_err());
        assert!(disk(t.path(), &stop).is_err());
    }
}

pub struct Draft(tempfile::TempDir);
impl Draft {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("Arke-local-edit-")
            .tempdir()?;
        safe_local(dir.path())?;
        fs::write(dir.path().join("edit.txt"), bytes)?;
        Ok(Self(dir))
    }
    pub fn path(&self) -> PathBuf {
        self.0.path().join("edit.txt")
    }
    pub fn open(&self) -> Result<()> {
        Command::new(crate::term::system_exe("notepad.exe"))
            .arg(self.path())
            .spawn()?;
        Ok(())
    }
    pub fn read(&self) -> Result<Vec<u8>> {
        safe_local(&self.path())?;
        let mut b = vec![];
        File::open(self.path())?
            .take(2 * 1024 * 1024 + 1)
            .read_to_end(&mut b)?;
        ensure!(
            b.len() <= 2 * 1024 * 1024 && !b.contains(&0) && std::str::from_utf8(&b).is_ok(),
            "UTF-8 text only"
        );
        Ok(b)
    }
}

/// Snapshot for the existing status row. Limit native queries to once per second.
#[cfg(windows)]
pub fn usage() -> String {
    use std::{sync::Mutex, time::Instant};
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    };
    static LAST: Mutex<Option<(Instant, u64, u64, String)>> = Mutex::new(None);
    let Ok(mut value) = LAST.try_lock() else {
        return String::new();
    };
    if let Some((when, _, _, label)) = &*value
        && when.elapsed().as_secs() < 1
    {
        return label.clone();
    }
    let (mut idle, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // All pointers refer to initialized, writable stack values.
    if unsafe {
        GetSystemTimes(&mut idle, &mut k, &mut u) == 0 || GlobalMemoryStatusEx(&mut memory) == 0
    } {
        return String::new();
    }
    let time = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    let total = time(k) + time(u);
    let free = time(idle);
    let cpu = value.as_ref().map_or_else(
        || "…".to_string(),
        |(_, t, f, _)| {
            format!(
                "{}%",
                100u64.saturating_sub(
                    free.saturating_sub(*f) * 100 / total.saturating_sub(*t).max(1)
                )
            )
        },
    );
    let label = format!("CPU {cpu}    RAM {}%", memory.dwMemoryLoad);
    *value = Some((Instant::now(), total, free, label.clone()));
    label
}
#[cfg(not(windows))]
pub fn usage() -> String {
    String::new()
}
