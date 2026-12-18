//! Optional Windows panel. Each window owns one child process, communicating only through
//! inherited anonymous pipes. No shell command, authentication data or TCP listener here.
use std::{
    cell::Cell,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

use gpui::{AnyElement, Context, Entity, Pixels, Window, div, prelude::*, px};
use rust_i18n::t;
use serde_json::{Value, json};

use super::Workspace;
use crate::{explorer::Explorer, theme};

#[derive(Default)]
pub(super) struct Dock {
    channel: Option<Bridge>,
    mode: String,
    shown: bool,
    extent: i32,
    generation: u64,
}

struct Bridge {
    requests: SyncSender<Value>,
    replies: Receiver<String>,
    last: Rc<Cell<Option<[i32; 6]>>>,
    context: Value,
}

fn start(hwnd: isize) -> std::io::Result<Bridge> {
    let exe = std::env::current_exe()?.with_file_name("ArkePanel.exe");
    let mut cmd = Command::new(&exe);
    if let Some(base) = exe.parent() {
        cmd.current_dir(base);
    }
    let mut child = cmd
        .arg(hwnd.to_string())
        .arg(std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped input");
    let output = child.stdout.take().expect("piped output");
    let (requests, rx) = mpsc::sync_channel::<Value>(32);
    let (tx, replies) = mpsc::sync_channel(32);
    std::thread::Builder::new()
        .name("panel-input".into())
        .spawn(move || {
            while let Ok(value) = rx.recv() {
                if writeln!(input, "{value}").is_err() {
                    break;
                }
            }
        })?;
    std::thread::Builder::new()
        .name("panel-output".into())
        .spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = String::new();
                match reader.by_ref().take(16385).read_line(&mut line) {
                    Ok(1..=16384) if line.ends_with('\n') => {
                        if tx.send(line.trim_end().to_owned()).is_err() {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            drop(tx);
            let _ = child.wait();
        })?;
    Ok(Bridge {
        requests,
        replies,
        last: Rc::default(),
        context: Value::Null,
    })
}

fn location(path: Option<&Path>) -> Value {
    let Some(p) = path else { return Value::Null };
    if let Some(remote) = arke_core::remote::RemoteUrl::from_path(p) {
        if remote.scheme != arke_core::remote::Scheme::Sftp {
            return json!({"kind":"unsupported"});
        }
        return json!({"kind":"sftp","host":remote.host,"port":remote.port,"user":remote.user,
                      "path":remote.path});
    }
    match p.to_str() {
        Some(path) if !arke_core::remote::is_remote(p) => json!({"kind":"local","path":path}),
        _ => json!({"kind":"unsupported"}),
    }
}

fn placement(s: &str) -> Option<(String, i32)> {
    let (kind, size) = s.split_once(' ')?;
    matches!(kind, "bottom" | "right" | "float" | "max")
        .then(|| Some((kind.to_owned(), size.parse::<i32>().ok()?.clamp(180, 2000))))?
}

fn same_server(current: &arke_core::remote::RemoteUrl, reply: &str) -> Option<PathBuf> {
    let payload = serde_json::from_str::<Value>(reply).ok()?;
    let path = payload["path"].as_str()?;
    if current.scheme != arke_core::remote::Scheme::Sftp
        || !path.starts_with('/')
        || path.contains('\\')
        || path.split('/').any(|part| part == "..")
        || path.chars().any(char::is_control)
        || !payload["host"]
            .as_str()?
            .eq_ignore_ascii_case(&current.host)
        || payload["user"].as_str()? != current.user.as_deref()?
        || payload["port"].as_u64()? != u64::from(current.port)
    {
        return None;
    }
    Some(current.with_path(path).to_path())
}

fn local_return(s: &str) -> bool {
    let b = s.as_bytes();
    (3..=4096).contains(&b.len())
        && b[0].is_ascii_alphabetic()
        && b[1..3] == *b":\\"
        && !s[2..].contains([':', '/'])
        && !s.chars().any(char::is_control)
        && !s[3..].split('\\').any(|part| matches!(part, ".." | "."))
}

impl Workspace {
    pub(super) fn panel_action(
        &mut self,
        kind: &str,
        view: &Entity<Explorer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cfg!(windows) || !arke_core::network_policy::active().is_some_and(|p| p.tools) {
            return;
        }
        if kind == "toggle" && self.dock.shown {
            self.dock.shown = false;
            if let Some(b) = &self.dock.channel {
                let _ = b.requests.try_send(json!({"op":"hide"}));
            }
            cx.notify();
            return;
        }
        if self.dock.channel.is_none() {
            let Some(hwnd) = crate::shell::window_ref(window) else {
                return;
            };
            match start(hwnd.raw()) {
                Ok(bridge) => self.dock.channel = Some(bridge),
                Err(e) => {
                    log::warn!("panel unavailable: {e}");
                    view.read(cx)
                        .panel_notice(&t!("error.tools_unavailable"));
                    return;
                }
            }
            self.dock.generation += 1;
            self.watch_panel(cx);
        }
        let Some(b) = &mut self.dock.channel else {
            return;
        };
        let source = view.read(cx);
        let loc = location(source.current_path());
        let (selected, query) = source.panel_selection();
        let peer = location(source.panel_peer());
        let msg = json!({"op":"open","action":kind,"location":loc,"selected":selected,
                       "query":query,"peer":peer,"dark":theme::is_dark()});
        b.context = Value::Null;
        b.last.set(None);
        if b.requests.try_send(msg).is_ok() {
            self.dock.shown = true;
            cx.notify();
        } else {
            source.panel_notice(&t!("dock.busy"));
        }
    }

    fn watch_panel(&self, cx: &mut Context<Self>) {
        let generation = self.dock.generation;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                if !this
                    .update(cx, |this, cx| {
                        if this.dock.generation != generation {
                            return false;
                        }
                        loop {
                            let Some(b) = &this.dock.channel else {
                                return false;
                            };
                            match b.replies.try_recv() {
                                Ok(s) => {
                                    if s == "hide" {
                                        this.dock.shown = false;
                                    } else if let Some((mode, size)) = placement(&s) {
                                        b.last.set(None);
                                        this.dock.mode = mode;
                                        this.dock.extent = size;
                                    } else if let Some(payload) = s.strip_prefix("server ") {
                                        // Only navigate an already open SFTP location on the same account.
                                        let view = this.active_view().clone();
                                        if this.dock.shown
                                            && !this.page_shown()
                                            && arke_core::network_policy::active()
                                                .is_some_and(|p| p.remote_panel)
                                            && let Some(current) = view
                                                .read(cx)
                                                .current_path()
                                                .and_then(arke_core::remote::RemoteUrl::from_path)
                                            && let Some(path) = same_server(&current, payload)
                                        {
                                            view.update(cx, |e, cx| {
                                                e.navigate(path, arke_core::NavKind::New, cx)
                                            });
                                        }
                                    } else if let Some(path) = s.strip_prefix("local ") {
                                        if this.dock.shown
                                            && !this.page_shown()
                                            && local_return(path)
                                            && !arke_core::network_policy::restricted()
                                        {
                                            let view = this.active_view().clone();
                                            if view.read(cx).current_path().is_some_and(|p| {
                                                p.to_str().is_some_and(local_return)
                                            }) {
                                                view.update(cx, |e, cx| {
                                                    e.navigate(
                                                        PathBuf::from(path),
                                                        arke_core::NavKind::New,
                                                        cx,
                                                    )
                                                });
                                            }
                                        }
                                    } else {
                                        continue;
                                    }
                                    cx.notify();
                                }
                                Err(mpsc::TryRecvError::Empty) => return true,
                                Err(mpsc::TryRecvError::Disconnected) => {
                                    this.dock.channel = None;
                                    this.dock.shown = false;
                                    cx.notify();
                                    return false;
                                }
                            }
                        }
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn panel_width(&self) -> Pixels {
        if !self.dock.shown || self.dock.mode != "right" {
            return px(0.);
        }
        let room = (self.last_viewport_width - theme::sidebar_width()).max(px(0.));
        px(self.dock.extent as f32).max(px(320.)).min(room * 0.65)
    }

    pub(super) fn panel_context(&mut self, cx: &Context<Self>) {
        if self.dock.channel.is_none() {
            return;
        }
        let page = self.page_shown();
        let view = self.active_view().read(cx);
        let msg = json!({"op":"context","location":if page {Value::Null}else{location(view.current_path())},
            "dark":theme::is_dark(),"blocked":self.edit.is_some()||self.menu.is_some()||self.palette.open.is_some()
            || self.dialogs.net().is_some() || self.dialogs.archive_password().is_some() ||view.panel_obscured()});
        if let Some(b) = &mut self.dock.channel
            && b.context != msg
            && b.requests.try_send(msg.clone()).is_ok()
        {
            b.context = msg;
        }
    }

    pub(super) fn panel_wrap(&self, content: AnyElement, window: &Window) -> AnyElement {
        let Some(b) = self.dock.channel.as_ref().filter(|_| self.dock.shown) else {
            return content;
        };
        let tx = b.requests.clone();
        let last = b.last.clone();
        let side = self.dock.mode == "right";
        let float = self.dock.mode == "float";
        let height = window.viewport_size().height;
        let h = if self.dock.mode == "max" {
            (height - px(140.)).max(px(150.))
        } else {
            px(self.dock.extent.max(250) as f32).min(height * 0.64)
        };
        let marker = gpui::canvas(
            move |rect, win, _| {
                let scale = win.scale_factor();
                let vals = [
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                    win.viewport_size().width,
                    win.viewport_size().height,
                ]
                .map(|v| (f32::from(v) * scale).round() as i32);
                if last.get() != Some(vals)
                    && tx
                        .try_send(json!({"op":"frame","rect":vals,"scale":scale}))
                        .is_ok()
                {
                    last.set(Some(vals));
                }
            },
            |_, (), _, _| {},
        )
        .size_full();
        let panel = div()
            .flex_none()
            .bg(theme::paper())
            .when(side, |d| d.h_full().w(self.panel_width()))
            .when(!side, |d| d.w_full().h(if float { px(0.) } else { h }))
            .child(marker);
        div()
            .flex()
            .when(!side, |d| d.flex_col())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(content),
            )
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_panel_messages() {
        assert_eq!(placement("right 4000").unwrap().1, 2000);
        assert!(placement("hidden 400").is_none());
        assert!(placement("bottom -4").unwrap().1 == 180);
        assert!(local_return(r"C:\hello 世界"));
        for x in [
            r"\\host\share",
            r"C:\..\path",
            r"C:\file:ads",
            "a",
            "C:\\foo\nbar",
            "https://test",
        ] {
            assert!(!local_return(x));
        }
    }
    #[test]
    fn scope_remote_location() {
        let here =
            arke_core::remote::RemoteUrl::parse_input("sftp://me@example.com:2222/hello").unwrap();
        let data = json!({"host":"example.com","user":"me","port":2222,"path":"/tmp"});
        assert!(same_server(&here, &data.to_string()).is_some());
        for (key, val) in [
            ("port", json!(22)),
            ("host", json!("other")),
            ("user", json!("admin")),
            ("path", json!("/../bad")),
        ] {
            let mut bad = data.clone();
            bad[key] = val;
            assert!(same_server(&here, &bad.to_string()).is_none());
        }
        let loc = location(Some(Path::new("sftp://me@example.com:2222/hello")));
        assert_eq!(loc["kind"], "sftp");
        assert_eq!(loc["port"], 2222);
        assert_eq!(
            location(Some(Path::new("https://example.com/")))["kind"],
            "unsupported"
        );
    }
}
