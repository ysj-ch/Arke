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
        std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & UNSAFE_ATTRS == 0)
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
pub fn local(
    kind: &str,
    dir: &Path,
    token: &str,
    capture: bool,
    rx: Input,
    tx: Output,
) -> Result<()> {
    ensure!(
        crate::enabled("commands", true),
        "请启用本地终端和手动联网模式"
    );
    local_inner(kind, dir, token, capture, rx, tx, true)
}
fn local_inner(
    kind: &str,
    dir: &Path,
    token: &str,
    capture: bool,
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
    #[cfg(test)]
    let exe = if kind == "PowerShell" && !enforce {
        std::env::var_os("ARKE_TEST_PWSH")
            .map(PathBuf::from)
            .unwrap_or(exe)
    } else {
        exe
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
            if capture && !token.is_empty() {
                cmd.arg(include_str!("prompt.ps1").replace("__TOKEN__", token))
            } else {
                cmd.arg(format!(r"function global:prompt {{ if ($pwd.Provider.Name -eq 'FileSystem') {{ [Console]::Write(([string][char]27)+']7;file://{token}/'+$pwd.ProviderPath.Replace('\','/')+[char]7) }}; 'PS '+$pwd.Path+'> ' }}"))
            }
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
/// Insert only after an explicit click. No control characters or trailing Enter.
pub fn shell_hook(shell: &str, token: &str) -> Option<String> {
    if token.len() != 33 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let src = match shell {
        "Bash" => include_str!("session.bash"),
        "Zsh" => include_str!("session.zsh"),
        _ => return None,
    };
    let text = format!(
        " {}",
        src.lines()
            .collect::<Vec<_>>()
            .join(" ")
            .replace("__TOKEN__", token)
    );
    (!text.chars().any(char::is_control)).then_some(text)
}

#[derive(Debug, PartialEq)]
pub struct Executed {
    pub dir: String,
    pub text: String,
    pub success: bool,
    pub millis: u64,
}

fn decode_command(payload: &str) -> Option<(u64, Executed)> {
    use base64::Engine;
    let decode =
        |s: &str| String::from_utf8(base64::engine::general_purpose::STANDARD.decode(s).ok()?).ok();
    let mut parts = payload.split(':');
    let seq = parts.next()?.parse().ok()?;
    let success = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let millis = parts.next()?.parse().ok()?;
    let dir = decode(parts.next()?)?;
    let text = decode(parts.next()?)?;
    if parts.next().is_some()
        || dir.is_empty()
        || dir.len() > 4096
        || dir.chars().any(char::is_control)
        || crate::history::secret(&text)
        || text.starts_with(char::is_whitespace)
        || text.starts_with("Set-Location -LiteralPath ")
    {
        return None;
    }
    Some((
        seq,
        Executed {
            dir,
            text,
            success,
            millis,
        },
    ))
}
#[derive(Default)]
pub struct Prompt {
    pub token: String,
    pub path: Option<String>,
    pub answer: Option<Vec<u8>>,
    pub capture: bool,
    pub suppress: bool,
    pub completed: Vec<Executed>,
    pub seq: u64,
    pub unix_dir: Option<String>,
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
        if params.iter().map(|s| s.len()).sum::<usize>() > 8192 {
            return;
        }
        let bytes = params[1..].join(&b';');
        if self.capture
            && let Ok(value) = std::str::from_utf8(&bytes)
            && let Some(payload) = value.strip_prefix(&format!("file://{}.pwd/", self.token))
        {
            use base64::Engine;
            self.unix_dir = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .ok()
                .and_then(|d| String::from_utf8(d).ok())
                .filter(|s| {
                    s.starts_with('/') && s.len() <= 4096 && !s.chars().any(char::is_control)
                });
            return;
        }
        if self.capture
            && !self.suppress
            && self.completed.len() < 8
            && let Ok(value) = std::str::from_utf8(&bytes)
            && let Some(payload) = value.strip_prefix(&format!("file://{}.cmd/", self.token))
            && let Some((seq, event)) = decode_command(payload)
            && seq > self.seq
        {
            self.seq = seq;
            self.completed.push(event);
            return;
        }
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
    fn hook_cannot_self_submit_or_use_arbitrary_shells() {
        let token = "a".repeat(33);
        for kind in ["Bash", "Zsh"] {
            let hook = shell_hook(kind, &token).unwrap();
            assert!(!hook.chars().any(char::is_control));
            assert!(hook.contains(&token));
            assert!(!hook.contains("__TOKEN__"));
        }
        for kind in ["CMD", "SSH", "COM1", "PowerShell"] {
            assert!(shell_hook(kind, &token).is_none())
        }
        assert!(shell_hook("Bash", &" ".repeat(33)).is_none());
        let mut p = vt100::Parser::new_with_callbacks(
            8,
            80,
            0,
            Prompt {
                token: "r".into(),
                capture: true,
                ..Default::default()
            },
        );
        p.process(b"\x1b]7;file://r.pwd/L3RtcA==\x07");
        assert_eq!(p.callbacks().unix_dir.as_deref(), Some("/tmp"));
        assert!(p.callbacks().path.is_none());
    }
    #[test]
    fn only_new_valid_frames_from_enabled_session() {
        let mut p = vt100::Parser::new_with_callbacks(
            8,
            80,
            0,
            Prompt {
                token: "a".into(),
                ..Default::default()
            },
        );
        let frame = b"\x1b]7;file://a.cmd/3:0:24:Qzpc:eA==\x07";
        p.process(frame);
        assert!(p.callbacks().completed.is_empty());
        p.callbacks_mut().capture = true;
        for b in frame {
            p.process(&[*b]);
        }
        p.process(frame);
        p.process(b"\x1b]7;file://a.cmd/4:1:50:Qzpc:dG9rZW4=\x07\x1b]7;file://bad.cmd/5:1:24:Qzpc:eA==\x07");
        assert_eq!(
            p.callbacks().completed,
            vec![Executed {
                dir: "C:\\".into(),
                text: "x".into(),
                success: false,
                millis: 24
            }]
        );
        for bad in [
            "2:1:1:Qzpc:YQo=",
            "2:2:0:Qzpc:eA==",
            "x",
            "2:1:0::eA==",
            "2:1:0:Qzpc:***",
        ] {
            assert!(decode_command(bad).is_none());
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
                capture: true,
                ..Default::default()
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
    fn live_submitted_commands_only() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("child");
        std::fs::create_dir(&sub).unwrap();
        for capture in [true, false] {
            let (tx, rx) = flume::bounded(32);
            let (out, read) = flume::bounded(64);
            let path = tmp.path().to_owned();
            let worker = thread::spawn(move || {
                local_inner("PowerShell", &path, "probe", capture, rx, out, false)
            });
            let mut p = vt100::Parser::new_with_callbacks(
                16,
                92,
                400,
                Prompt {
                    token: "probe".into(),
                    capture,
                    ..Default::default()
                },
            );
            let commands = [
                "cd child",
                "Write-Output 'password=redacted'",
                "Write-Error 'expected'",
                "Write-Output 'ok'",
            ];
            let mut i = 0;
            let started = std::time::Instant::now();
            while started.elapsed().as_secs() < 20 {
                if let Ok(data) = read.recv_timeout(Duration::from_millis(200)) {
                    p.process(&data);
                    if let Some(d) = p.callbacks_mut().answer.take() {
                        tx.send((d, 0, 0)).unwrap();
                    }
                    if p.callbacks_mut().path.take().is_some() {
                        if i == commands.len() {
                            break;
                        }
                        tx.send((format!("{}\r", commands[i]).into_bytes(), 0, 0))
                            .unwrap();
                        i += 1;
                    }
                }
            }
            drop(tx);
            drop(read);
            worker.join().unwrap().unwrap();
            assert_eq!(i, commands.len());
            let events = &p.callbacks().completed;
            if capture {
                assert_eq!(
                    events.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
                    vec![commands[0], commands[2], commands[3]]
                );
                assert_eq!(Path::new(&events[0].dir), tmp.path());
                assert_eq!(Path::new(&events[1].dir), sub);
                assert!(!events[1].success);
                assert!(events[2].success);
            } else {
                assert!(events.is_empty());
            }
        }
    }
    #[test]
    #[cfg(windows)]
    fn live_pty() {
        let folder = tempfile::tempdir().unwrap();
        for kind in ["PowerShell", "CMD"] {
            let (tx, rx) = flume::bounded(16);
            let (out, read) = flume::bounded(80);
            let path = folder.path().to_owned();
            let t = thread::spawn(move || local_inner(kind, &path, "probe", true, rx, out, false));
            let mut p = vt100::Parser::new_with_callbacks(
                16,
                92,
                400,
                Prompt {
                    token: "probe".into(),
                    path: None,
                    answer: None,
                    capture: true,
                    ..Default::default()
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
                if p.screen().contents().contains("4158")
                    && (kind == "CMD" || !p.callbacks().completed.is_empty())
                {
                    break;
                }
            }
            if kind == "PowerShell" {
                assert_eq!(
                    p.callbacks().completed.len(),
                    1,
                    "{}",
                    p.screen().contents()
                );
                let evt = &p.callbacks().completed[0];
                assert_eq!(evt.text, "Write-Output (42*99)");
                assert_eq!(Path::new(&evt.dir), folder.path());
                assert!(evt.success);
            } else {
                assert!(p.callbacks().completed.is_empty());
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
