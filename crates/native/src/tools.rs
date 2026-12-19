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
const MAX_WALK: usize = 100_000;
fn summary(root: &Path, entry: &walkdir::DirEntry) -> bool {
    let p = entry.path();
    if p == root {
        return true;
    }
    if matches!(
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
    ) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & crate::term::UNSAFE_ATTRS == 0)
    }
    #[cfg(not(windows))]
    {
        !entry.path_is_symlink()
    }
}
fn walk_files(root: &Path, stop: &AtomicBool) -> Result<(Vec<walkdir::DirEntry>, bool)> {
    safe_local(root)?;
    let mut files = Vec::new();
    let mut truncated = false;
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .max_depth(80)
        .into_iter()
        .filter_entry(move |e| summary(root, e))
    {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        let Ok(e) = entry else {
            continue;
        };
        if !e.file_type().is_file() {
            continue;
        }
        if files.len() >= MAX_WALK {
            truncated = true;
            break;
        }
        files.push(e);
    }
    Ok((files, truncated))
}
fn find_on_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(exe_name);
        if candidate.is_file() && safe_local(&candidate).is_ok() {
            return Some(candidate);
        }
    }
    None
}
/// Structured disk usage result for interactive folder and file inspection.
#[derive(Clone, Debug)]
pub struct DiskReport {
    /// Total file count scanned.
    pub files: usize,
    /// Total size in bytes of scanned files.
    pub total_bytes: u64,
    /// Whether the scan stopped at `MAX_WALK`.
    pub truncated: bool,
    /// Top folders ordered by descending total bytes: `(bytes, path)`.
    pub folders: Vec<(u64, PathBuf)>,
    /// Top files ordered by descending size: `(bytes, path)`.
    pub largest: Vec<(u64, PathBuf)>,
}
pub fn disk_report(dir: &Path, stop: &AtomicBool) -> Result<DiskReport> {
    let (entries, truncated) = walk_files(dir, stop)?;
    let mut rows = Vec::with_capacity(entries.len().min(4096));
    let mut folder_totals: std::collections::HashMap<PathBuf, u64> =
        std::collections::HashMap::new();
    let mut total = 0u64;
    for e in entries {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        let size = e.metadata()?.len();
        total = total.saturating_add(size);
        let path = e.into_path();
        if let Ok(rel) = path.strip_prefix(dir)
            && let Some(first) = rel.components().next()
        {
            let key = if rel.components().count() > 1 {
                dir.join(first.as_os_str())
            } else {
                dir.to_owned()
            };
            *folder_totals.entry(key).or_insert(0) = folder_totals
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(size);
        }
        rows.push((size, path));
    }
    let files = rows.len();
    rows.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    rows.truncate(250);
    let mut folders: Vec<(u64, PathBuf)> = folder_totals.into_iter().map(|(p, b)| (b, p)).collect();
    folders.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    folders.truncate(100);
    Ok(DiskReport {
        files,
        total_bytes: total,
        truncated,
        folders,
        largest: rows,
    })
}
pub fn disk(dir: &Path, stop: &AtomicBool) -> Result<String> {
    let report = disk_report(dir, stop)?;
    let mut out = format!(
        "{} files  ·  {} B  ·  Top 250{}\n",
        report.files,
        report.total_bytes,
        if report.truncated {
            "  (truncated at 100000 files)"
        } else {
            ""
        }
    );
    for (n, p) in report.largest {
        out.push_str(&format!("{n:>14}    {}\n", p.display()));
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
    let (entries, truncated) = walk_files(dir, stop)?;
    let mut lines = vec![];
    for e in entries {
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
    let note = if truncated {
        "\n(warning: source scan truncated at 100000 files)"
    } else {
        ""
    };
    Ok((
        format!(
            "{}   →   {}\n{}   {}{}\n{}",
            dir.display(),
            to.display(),
            if apply { "Copied" } else { "Missing" },
            lines.len(),
            note,
            lines.join("\n")
        ),
        paths,
    ))
}
/// Scans a local folder into `(relative_slash_path, size, modified)` records safely.
pub fn scan_local(
    root: &Path,
    max_items: usize,
    stop: &AtomicBool,
) -> Result<(Vec<(String, u64, Option<std::time::SystemTime>)>, bool)> {
    let (entries, mut truncated) = walk_files(root, stop)?;
    let mut out = Vec::with_capacity(entries.len().min(max_items));
    for e in entries {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        if out.len() >= max_items {
            truncated = true;
            break;
        }
        let Ok(rel) = e.path().strip_prefix(root) else {
            continue;
        };
        let Ok(meta) = e.metadata() else {
            continue;
        };
        let key = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        out.push((key, meta.len(), meta.modified().ok()));
    }
    Ok((out, truncated))
}
/// Atomically copies `src` to `dst` using a same-directory temp file and `sync_all`.
pub fn copy_atomic(
    src: &Path,
    dst: &Path,
    stop: &AtomicBool,
    bytes: &std::sync::atomic::AtomicU64,
) -> Result<()> {
    safe_local(src)?;
    let parent = dst
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid target folder"))?;
    ensure!(!dst.try_exists()?, "target exists");
    ensure_local_directory(parent)?;
    let mut input = File::open(src)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut buf = [0u8; 65536];
    loop {
        ensure!(!stop.load(Ordering::Relaxed), "cancelled");
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        tmp.write_all(&buf[..n])?;
        bytes.fetch_add(n as u64, Ordering::Relaxed);
    }
    tmp.as_file().sync_all()?;
    ensure!(!stop.load(Ordering::Relaxed), "cancelled");
    safe_local(parent)?;
    tmp.persist_noclobber(dst)?;
    Ok(())
}
/// Validate each existing ancestor before creating the next directory.
pub fn ensure_local_directory(dir: &Path) -> Result<()> {
    ensure!(
        dir.is_absolute()
            && !dir
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
        "invalid parent"
    );
    for p in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !p.try_exists()? {
            fs::create_dir(p)?;
        }
        safe_local(p)?;
        ensure!(p.is_dir(), "not a directory");
    }
    Ok(())
}
/// A download is committed only after the transfer finishes and its length is verified.
pub fn download_new(
    dst: &Path,
    expected: u64,
    stop: &AtomicBool,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let parent = dst
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing directory"))?;
    ensure_local_directory(parent)?;
    ensure!(!dst.try_exists()?, "target exists");
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    ensure!(
        !stop.load(Ordering::Relaxed) && tmp.as_file().metadata()?.len() == expected,
        "cancelled / incomplete"
    );
    safe_local(parent)?;
    tmp.persist_noclobber(dst)?;
    Ok(())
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
/// Returns true when `dir` or a nearby ancestor holds a recognized VCS or build manifest.
pub fn has_project_marker(dir: &Path) -> bool {
    if safe_local(dir).is_err() {
        return false;
    }
    const MARKERS: [&str; 7] = [
        ".git",
        ".svn",
        "Cargo.toml",
        "SConstruct",
        "CMakeLists.txt",
        "Makefile",
        "pyproject.toml",
    ];
    for p in dir.ancestors().take(16) {
        if MARKERS.iter().any(|k| p.join(k).exists()) {
            return true;
        }
    }
    false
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
            let candidates = [
                find_on_path("git.exe"),
                Some(root.join("Git/cmd/git.exe")),
                Some(root.join("Git/bin/git.exe")),
            ];
            if let Some(bin) = candidates.into_iter().flatten().find(|p| p.is_file()) {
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
                    lines.push(run(&bin, &a, dir, stop)?);
                }
            }
        }
        if svn {
            let bin =
                find_on_path("svn.exe").unwrap_or_else(|| root.join("TortoiseSVN/bin/svn.exe"));
            if bin.is_file() {
                lines.push(run(&bin, &["status", "--non-interactive"], dir, stop)?);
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
            let mut paths = Vec::new();
            if let Some(p) = find_on_path("rg.exe") {
                paths.push(p);
            }
            let code = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                .join("Programs/Microsoft VS Code");
            paths.push(code.join("resources/app/node_modules/@vscode/ripgrep/bin/rg.exe"));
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
        let (entries, _) = walk_files(dir, stop)?;
        for e in entries {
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
    let (entries, _) = walk_files(dir, stop)?;
    Ok(entries
        .into_iter()
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().contains(&q))
        .take(1000)
        .map(walkdir::DirEntry::into_path)
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_commit_never_clobbers() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::write(&a, b"source").unwrap();
        fs::write(&b, b"independent").unwrap();
        let stop = AtomicBool::new(false);
        assert!(copy_atomic(&a, &b, &stop, &std::sync::atomic::AtomicU64::new(0)).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"independent");
        let c = root.path().join("sub/c");
        assert!(
            download_new(&c, 3, &stop, |f| {
                f.write_all(b"new")?;
                fs::write(&c, b"late")?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read(&c).unwrap(), b"late");
    }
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

pub struct Draft {
    dir: tempfile::TempDir,
    file: PathBuf,
}
impl Draft {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        Self::new_for("edit.txt", bytes)
    }
    /// Creates a temporary editing copy preserving a safe file extension from `name`.
    pub fn new_for(name: &str, bytes: &[u8]) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("Arke-local-edit-")
            .tempdir()?;
        safe_local(dir.path())?;
        let ext = Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 16
                    && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
            .unwrap_or("txt");
        let file = dir.path().join(format!("edit.{ext}"));
        fs::write(&file, bytes)?;
        Ok(Self { dir, file })
    }
    pub fn path(&self) -> PathBuf {
        let _ = &self.dir;
        self.file.clone()
    }
    pub fn open(&self) -> Result<()> {
        self.open_with(None)
    }
    pub fn open_with(&self, editor: Option<&Path>) -> Result<()> {
        let exe = editor
            .filter(|p| p.is_absolute() && p.is_file() && safe_local(p).is_ok())
            .map(Path::to_owned)
            .unwrap_or_else(|| crate::term::system_exe("notepad.exe"));
        Command::new(exe).arg(self.path()).spawn()?;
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
    use parking_lot::Mutex;
    use std::time::Instant;
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    };
    static LAST: Mutex<Option<(Instant, u64, u64, String)>> = Mutex::new(None);
    let mut value = LAST.lock();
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
    // SAFETY: `idle`, `k`, and `u` are initialized writable stack `FILETIME` values.
    let times_ok = unsafe { GetSystemTimes(&mut idle, &mut k, &mut u) };
    // SAFETY: `memory` is an initialized writable stack `MEMORYSTATUSEX` with `dwLength` set.
    let mem_ok = unsafe { GlobalMemoryStatusEx(&mut memory) };
    if times_ok == 0 || mem_ok == 0 {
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
