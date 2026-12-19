//! Query a running local Everything instance over its Unicode IPC. No DLL loading.
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};
fn decode(data: &[u8], root: &Path) -> Result<Vec<PathBuf>> {
    ensure!((28..=4194304).contains(&data.len()), "invalid reply");
    let number = |p: usize| u32::from_le_bytes(data[p..p + 4].try_into().unwrap()) as usize;
    let n = number(20);
    ensure!(n <= 1000 && data.len() >= 28 + 12 * n, "invalid count");
    let string = |start: usize| -> Result<String> {
        ensure!(
            start % 2 == 0 && start >= 28 + 12 * n && start < data.len(),
            "invalid offset"
        );
        let mut text = vec![];
        for u in data[start..].chunks_exact(2).take(32768) {
            let x = u16::from_le_bytes([u[0], u[1]]);
            if x == 0 {
                return Ok(String::from_utf16(&text)?);
            }
            text.push(x)
        }
        anyhow::bail!("unterminated string")
    };
    let mut files = vec![];
    for i in 0..n {
        let at = 28 + i * 12;
        let name = string(number(at + 4))?;
        let mut dir = string(number(at + 8))?;
        if dir.len() == 2 && dir.ends_with(':') {
            dir.push('\\')
        }
        if name.contains(['\\', '/', ':']) || name == "." || name == ".." || name.is_empty() {
            continue;
        }
        let path = PathBuf::from(dir).join(name);
        if path.starts_with(root)
            && !path
                .components()
                .any(|p| matches!(p, std::path::Component::ParentDir))
        {
            files.push(path)
        }
    }
    Ok(files)
}
#[cfg(windows)]
pub fn find(root: &Path, q: &str) -> Result<Vec<PathBuf>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::*,
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
        UI::WindowsAndMessaging::*,
    };
    thread_local! {static RESULT:std::cell::RefCell<Option<Vec<u8>>>=const{std::cell::RefCell::new(None)};}
    const REPLY: usize = 0x41524b35;
    unsafe extern "system" fn proc(h: HWND, m: u32, w: usize, l: isize) -> isize {
        if m == WM_COPYDATA && l != 0 {
            // SAFETY: For `WM_COPYDATA`, Windows guarantees `l` points to a valid `COPYDATASTRUCT`.
            let msg = unsafe { &*(l as *const COPYDATASTRUCT) };
            if msg.dwData == REPLY && (28..=4194304).contains(&msg.cbData) && !msg.lpData.is_null()
            {
                // SAFETY: `lpData` is non-null and valid for `cbData` bytes for the duration of `WM_COPYDATA`.
                let data = unsafe {
                    std::slice::from_raw_parts(msg.lpData.cast::<u8>(), msg.cbData as usize)
                };
                RESULT.with(|r| *r.borrow_mut() = Some(data.to_vec()));
                return 1;
            }
            return 0;
        }
        // SAFETY: Forwarding unhandled window messages to `DefWindowProcW` is required by Win32.
        unsafe { DefWindowProcW(h, m, w, l) }
    }
    ensure!(
        crate::enabled("search", true) || cfg!(test),
        "manual mode required"
    );
    crate::term::safe_local(root)?;
    ensure!(
        !q.is_empty() && q.len() <= 512 && !q.contains('"') && !q.chars().any(char::is_control),
        "invalid query"
    );
    use arke_core::wide;
    let class = wide("ArkeIndexQuery5");
    let client = wide("EVERYTHING_TASKBAR_NOTIFICATION");
    let text = format!(
        "\"{}\\\" <{}>",
        root.display().to_string().trim_end_matches('\\'),
        q
    );
    // SAFETY: `client` is a valid NUL-terminated UTF-16 class name.
    let target = unsafe { FindWindowW(client.as_ptr(), null()) };
    ensure!(!target.is_null(), "Everything unavailable");
    // SAFETY: Passing null returns the current module handle.
    let module = unsafe { GetModuleHandleW(null()) };
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        let def = WNDCLASSW {
            hInstance: module,
            lpszClassName: class.as_ptr(),
            lpfnWndProc: Some(proc),
            ..Default::default()
        };
        // SAFETY: `def` points to valid UTF-16 class name and matching module handle for this registration.
        unsafe {
            RegisterClassW(&def);
        }
    });
    // SAFETY: Creating a message-only window owned by this thread using the registered class.
    let win = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            module,
            null(),
        )
    };
    ensure!(!win.is_null(), "message window");
    RESULT.with(|r| r.take());
    let mut bytes = Vec::new();
    for v in [win as u32, REPLY as u32, 0, 0, 1000] {
        bytes.extend(v.to_le_bytes())
    }
    for u in wide(&text) {
        bytes.extend(u.to_le_bytes())
    }
    let packet = COPYDATASTRUCT {
        dwData: 2,
        cbData: bytes.len() as u32,
        lpData: bytes.as_mut_ptr().cast(),
    };
    let mut r = 0;
    // SAFETY: `packet` and its backing `bytes` live until `SendMessageTimeoutW` returns.
    let ok = unsafe {
        SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            win as usize,
            &packet as *const _ as isize,
            SMTO_ABORTIFHUNG,
            1200,
            &mut r,
        )
    };
    let start = std::time::Instant::now();
    while ok != 0 && r != 0 && start.elapsed().as_millis() < 3200 {
        let mut msg = MSG::default();
        // SAFETY: `msg` is initialized and `win` is a valid HWND created on this thread.
        let got = unsafe { PeekMessageW(&mut msg, win, 0, 0, PM_REMOVE) };
        if got != 0 {
            // SAFETY: `msg` was just populated by `PeekMessageW`.
            unsafe {
                DispatchMessageW(&msg);
            }
        }
        if RESULT.with(|r| r.borrow().is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // SAFETY: `win` is owned by this thread and no longer needed.
    unsafe {
        DestroyWindow(win);
    }
    let data = RESULT
        .with(|r| r.take())
        .ok_or_else(|| anyhow::anyhow!("Everything timeout"))?;
    decode(&data, root)
}
#[cfg(not(windows))]
pub fn find(_: &Path, _: &str) -> Result<Vec<PathBuf>> {
    anyhow::bail!("Windows only")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed() {
        for i in 0..256 {
            let d = vec![255; i];
            assert!(decode(&d, Path::new("C:\\")).is_err())
        }
    }
    #[test]
    fn live() {
        if std::env::var_os("ARKE_TEST_EVERYTHING").is_some() {
            let root = std::env::current_dir().unwrap();
            let list = find(&root, "Cargo.toml").unwrap();
            assert!(list.contains(&root.join("Cargo.toml")))
        }
    }
}
