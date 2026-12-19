//! PTY I/O stays on workers. Closing the last input handle ends the session.
use anyhow::{Result, ensure};
use portable_pty::{CommandBuilder, PtySize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
pub type Control = (Vec<u8>, u16, u16);
pub type Input = flume::Receiver<Control>;
pub type Output = flume::Sender<Vec<u8>>;
fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.clamp(2, 100),
        cols: cols.clamp(8, 320),
        ..Default::default()
    }
}
pub fn powershell_path(p: &str) -> Result<String> {
    ensure!(
        !p.chars()
            .any(|c| c.is_control() || matches!(c, '‘' | '’' | '‚' | '‛')),
        "路径含不支持的字符"
    );
    Ok(format!(
        "Set-Location -LiteralPath '{}'",
        p.replace('\'', "''")
    ))
}
pub fn remote_path(p: &str) -> Result<String> {
    ensure!(
        p.starts_with('/') && !p.chars().any(char::is_control) && !p.split('/').any(|s| s == ".."),
        "无效的远程路径"
    );
    Ok(format!("cd -- '{}'", p.replace('\'', r"'\''")))
}
/// Reparse point, offline, recall-on-open, or recall-on-data-access file attributes.
#[cfg(windows)]
pub const UNSAFE_ATTRS: u32 = 0x400 | 0x1000 | 0x40000 | 0x400000;
/// Single-level safety check for an already-rooted child path without re-walking ancestors.
pub fn safe_entry(p: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        std::fs::symlink_metadata(p)
            .is_ok_and(|m| m.file_attributes() & UNSAFE_ATTRS == 0)
    }
    #[cfg(not(windows))]
    {
        std::fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink())
    }
}
pub fn safe_local(dir: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let name = dir.as_os_str().to_str().unwrap_or("");
        let b = name.as_bytes();
        ensure!(
            b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'\\' | b'/')
                && !name[2..].contains(':')
                && !name.chars().any(char::is_control),
            "请使用本机目录"
        );
        let root = [u16::from(b[0]), 58, 92, 0];
        // SAFETY: `root` is a NUL-terminated UTF-16 drive root buffer on the stack.
        let ty = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
        ensure!(matches!(ty, 2 | 3 | 6), "不支持网络映射盘");
        ensure!(
            !dir.components()
                .any(|part| matches!(part, std::path::Component::ParentDir)),
            "路径含上级引用"
        );
        // Check the parent first, before looking through any reparse point.
        for p in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
            ensure!(
                std::fs::symlink_metadata(p)?.file_attributes()
                    & (0x400 | 0x1000 | 0x40000 | 0x400000)
                    == 0,
                "跳过链接及脱机占位路径"
            );
        }
    }
    Ok(())
}
/// Marker for the local shell prompt. Disable follow if no random value is available.
pub fn prompt_token() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        let mut bytes = [0u8; 16];
        // SAFETY: `bytes` is a valid writable 16-byte stack buffer for the system RNG.
        if unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } == 0
        {
            return format!("p{:032x}", u128::from_ne_bytes(bytes));
        }
    }
    String::new()
}
pub fn system_exe(rel: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let mut raw = [0u16; 1024];
        // SAFETY: `raw` is a writable 1024-u16 stack buffer and its length matches the call.
        let len = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                raw.as_mut_ptr(),
                1024,
            )
        } as usize;
        if len > 0 && len < raw.len() {
            return PathBuf::from(String::from_utf16_lossy(&raw[..len])).join(rel);
        }
    }
    PathBuf::from(r"C:\Windows\System32").join(rel)
}
pub fn local(kind: &str, dir: &Path, token: &str, rx: Input, tx: Output) -> Result<()> {
    ensure!(
        crate::enabled("commands", true),
        "请启用本地终端和手动联网模式"
    );
    local_inner(kind, dir, token, rx, tx, true)
}
fn local_inner(
    kind: &str,
    dir: &Path,
    token: &str,
    rx: Input,
    tx: Output,
    enforce: bool,
) -> Result<()> {
    let name = dir.to_string_lossy();
    let wsl = name
        .strip_prefix(r"\\wsl.localhost\")
        .or_else(|| name.strip_prefix(r"\\wsl$\"));
    if wsl.is_none() {
        safe_local(dir)?;
    }
    let exe = if kind == "PowerShell" {
        let pwsh = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default())
            .join(r"PowerShell\7\pwsh.exe");
        if pwsh.is_file() && safe_local(&pwsh).is_ok() {
            pwsh
        } else {
            system_exe(r"WindowsPowerShell\v1.0\powershell.exe")
        }
    } else {
        system_exe(match kind {
            "CMD" => "cmd.exe",
            "WSL" => "wsl.exe",
            _ => anyhow::bail!("未知终端"),
        })
    };
    ensure!(exe.is_file(), "未安装该终端");
    let mut cmd = CommandBuilder::new(&exe);
    if wsl.is_none() {
        cmd.cwd(dir)
    } else {
        cmd.cwd(exe.parent().unwrap());
    }
    match kind {
        "CMD" => cmd.args(["/D", "/Q"]),
        "WSL" => {
            if let Some(rest) = wsl {
                let (distro, folder) = rest.split_once('\\').unwrap_or((rest, ""));
                ensure!(
                    distro.starts_with(|c: char| c.is_ascii_alphanumeric())
                        && distro
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                        && !folder.chars().any(char::is_control)
                        && !folder.contains(".."),
                    "WSL 路径无效"
                );
                cmd.args([
                    "-d",
                    distro,
                    "--cd",
                    &format!("/{}", folder.replace('\\', "/")),
                ])
            } else {
                cmd.arg("--cd");
                cmd.arg(dir)
            }
        }
        _ => {
            ensure!(
                token.chars().all(|c| c.is_ascii_alphanumeric()),
                "invalid session"
            );
            cmd.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command"]);
            cmd.arg(format!(r"function global:prompt {{ if ($pwd.Provider.Name -eq 'FileSystem') {{ [Console]::Write(([string][char]27)+']7;file://{token}/'+$pwd.ProviderPath.Replace('\','/')+[char]7) }}; 'PS '+$pwd.Path+'> ' }}"))
        }
    }
    let pair = portable_pty::native_pty_system().openpty(size(92, 16))?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let output = thread::Builder::new()
        .name("native-pty-read".into())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        })?;
    let (send_data, rx_data) = flume::bounded::<Vec<u8>>(64);
    let input = thread::Builder::new()
        .name("native-pty-write".into())
        .spawn(move || {
            while let Ok(data) = rx_data.recv() {
                if writer
                    .write_all(&data)
                    .and_then(|_| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        })?;
    let mut ticks = 0;
    while !output.is_finished() && !input.is_finished() && child.try_wait()?.is_none() {
        ticks += 1;
        if enforce && ticks >= 24 {
            ticks = 0;
            if !crate::enabled("commands", true) {
                break;
            }
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((data, x, y)) if data.is_empty() => {
                let _ = pair.master.resize(size(x, y));
            }
            Ok((data, _, _)) => {
                if send_data.try_send(data).is_err() {
                    break;
                }
            }
            Err(flume::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    drop(send_data);
    let _ = child.kill();
    let _ = child.wait();
    drop(pair.master);
    Ok(())
}
pub fn serial(name: &str, baud: u32, rx: Input, tx: Output) -> Result<()> {
    ensure!(
        crate::enabled("serial", false)
            && name.starts_with("COM")
            && name[3..].parse::<u16>().is_ok()
            && (300..=4000000).contains(&baud),
        "无效的串口设置"
    );
    let mut port = serialport::new(name, baud)
        .timeout(Duration::from_millis(40))
        .open()?;
    let mut buf = [0u8; 4096];
    let mut check = std::time::Instant::now();
    while !rx.is_disconnected() {
        if check.elapsed() > Duration::from_secs(1) {
            check = std::time::Instant::now();
            if !crate::enabled("serial", false) {
                break;
            }
        }
        if let Ok((mut v, _, _)) = rx.try_recv() {
            if v == b"\r" {
                v.push(10)
            }
            port.write_all(&v)?
        }
        match port.read(&mut buf) {
            Ok(n) if n > 0 => tx.send(buf[..n].to_vec())?,
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub fn ports() -> Vec<String> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.port_name)
        .collect()
}
#[derive(Default)]
pub struct Prompt {
    pub token: String,
    pub path: Option<String>,
    pub answer: Option<Vec<u8>>,
}
impl vt100::Callbacks for Prompt {
    fn unhandled_csi(
        &mut self,
        s: &mut vt100::Screen,
        _: Option<u8>,
        _: Option<u8>,
        args: &[&[u16]],
        kind: char,
    ) {
        if kind == 'n' && args.first().and_then(|a| a.first()) == Some(&6) {
            let (r, c) = s.cursor_position();
            self.answer = Some(format!("\x1b[{};{}R", r + 1, c + 1).into_bytes());
        }
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if self.token.is_empty() || params.first().copied() != Some(b"7") {
            return;
        }
        let bytes = params[1..].join(&b';');
        if let Ok(value) = std::str::from_utf8(&bytes)
            && let Some(s) = value.strip_prefix(&format!("file://{}/", self.token))
            && s.len() <= 4096
            && !s.chars().any(char::is_control)
        {
            self.path = Some(s.replace('/', r"\"))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escapes() {
        #[cfg(windows)]
        {
            let marker = prompt_token();
            assert_eq!(marker.len(), 33);
            assert_ne!(marker, prompt_token());
            assert!(safe_local(std::path::Path::new(r"C:\Windows\..\Windows")).is_err());
        }
        assert_eq!(
            powershell_path("A' B&").unwrap(),
            "Set-Location -LiteralPath 'A'' B&'"
        );
        for p in ["‘", "’", "a\nb", "a\u{1b}"] {
            assert!(powershell_path(p).is_err())
        }
        assert_eq!(remote_path("/a'b").unwrap(), r"cd -- '/a'\''b'");
        for p in ["/../a", "/a\nb", "hi"] {
            assert!(remote_path(p).is_err())
        }
    }
    #[test]
    fn fragmented_and_untrusted() {
        let mut p = vt100::Parser::new_with_callbacks(
            8,
            80,
            100,
            Prompt {
                token: "ok".into(),
                path: None,
                answer: None,
            },
        );
        p.process(b"\x1b]7;file://bad/abc\x07\x1b]52;c;aaaa\x07");
        assert!(p.callbacks().path.is_none());
        for b in b"\x1b]7;file://ok/E:/test;a\x07\x1b[32mhello" {
            p.process(&[*b])
        }
        assert_eq!(p.callbacks().path.as_deref(), Some("E:\\test;a"));
        assert!(p.screen().contents().contains("hello"));
    }
    #[test]
    #[cfg(windows)]
    fn live_pty() {
        let folder = tempfile::tempdir().unwrap();
        for kind in ["PowerShell", "CMD"] {
            let (tx, rx) = flume::bounded(16);
            let (out, read) = flume::bounded(80);
            let path = folder.path().to_owned();
            let t = thread::spawn(move || local_inner(kind, &path, "probe", rx, out, false));
            let mut p = vt100::Parser::new_with_callbacks(
                16,
                92,
                400,
                Prompt {
                    token: "probe".into(),
                    path: None,
                    answer: None,
                },
            );
            let start = std::time::Instant::now();
            let mut sent = false;
            while start.elapsed().as_secs() < 14 {
                if let Ok(data) = read.recv_timeout(Duration::from_millis(200)) {
                    p.process(&data);
                    if let Some(d) = p.callbacks_mut().answer.take() {
                        tx.send((d, 0, 0)).unwrap()
                    }
                }
                if !sent
                    && (p.callbacks().path.is_some()
                        || kind == "CMD" && p.screen().contents().contains('>'))
                {
                    sent = true;
                    for n in 0..24 {
                        tx.send((vec![], 80 + n, 15 + n % 4)).unwrap()
                    }
                    tx.send((
                        if kind == "CMD" {
                            b"set /a 42*99\r".to_vec()
                        } else {
                            b"Write-Output (42*99)\r".to_vec()
                        },
                        0,
                        0,
                    ))
                    .unwrap();
                }
                if p.screen().contents().contains("4158") {
                    break;
                }
            }
            drop(tx);
            drop(read);
            t.join().unwrap().unwrap();
            assert!(
                p.screen().contents().contains("4158"),
                "{} {}",
                kind,
                p.screen().contents()
            );
        }
    }
}
