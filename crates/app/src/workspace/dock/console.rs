use super::*;
use crate::{
    assets::Icon,
    native_ui::{button, icon},
    theme,
};
use arke_native::{Layout, ssh_config::SshHost, term, vt100};
use gpui::{
    Bounds, ClipboardItem, ElementInputHandler, EntityInputHandler, FocusHandle, HighlightStyle,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, StyledText, Task, UTF16Selection, WeakEntity, point,
};
use std::{
    cell::Cell,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

type Parser = vt100::Parser<term::Prompt>;
type CellPos = (usize, usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PasteKind {
    Direct,
    ConfirmMultiline,
    Reject,
}

fn classify_paste(text: &str) -> PasteKind {
    if text.is_empty() || text.len() > 16384 {
        return PasteKind::Reject;
    }
    let mut multiline = false;
    for ch in text.chars() {
        if matches!(ch, '\n' | '\r' | '\t') {
            multiline = true;
        } else if ch.is_control() {
            return PasteKind::Reject;
        }
    }
    if multiline {
        PasteKind::ConfirmMultiline
    } else {
        PasteKind::Direct
    }
}

fn normalize_selection(a: CellPos, b: CellPos) -> (CellPos, CellPos) {
    if a <= b { (a, b) } else { (b, a) }
}

fn in_selection(sel: Option<(CellPos, CellPos)>, row: usize, col: usize) -> bool {
    let Some((a, b)) = sel else {
        return false;
    };
    let (start, end) = normalize_selection(a, b);
    if start == end {
        return false;
    }
    let pos = (row, col);
    pos >= start && pos <= end
}

fn extract_selection(screen: &vt100::Screen, a: CellPos, b: CellPos) -> String {
    let (start, end) = normalize_selection(a, b);
    let (rows, cols) = screen.size();
    let max_row = usize::from(rows).saturating_sub(1);
    let max_col = usize::from(cols).saturating_sub(1);
    if start == end {
        return String::new();
    }
    let mut lines = Vec::new();
    for r in start.0.min(max_row)..=end.0.min(max_row) {
        let c_start = if r == start.0 { start.1 } else { 0 };
        let c_end = if r == end.0 {
            end.1.min(max_col)
        } else {
            max_col
        };
        let mut line = String::new();
        for c in c_start..=c_end {
            if let Some(cell) = screen.cell(r as u16, c as u16) {
                if cell.is_wide_continuation() {
                    continue;
                }
                if cell.has_contents() {
                    line.push_str(cell.contents());
                } else {
                    line.push(' ');
                }
            }
        }
        lines.push(line.trim_end().to_owned());
    }
    lines.join("\n")
}

fn can_fill(
    shell: &str,
    dir: &std::path::Path,
    expected: &std::path::Path,
    ready: bool,
    done: bool,
) -> bool {
    shell == "PowerShell"
        && ready
        && !done
        && dir == expected
        && RemoteUrl::from_path(dir).is_none()
}
fn session_history_allowed(shell: &str) -> bool {
    match shell {
        "SSH" => arke_native::enabled("remote", true),
        "WSL" => arke_native::enabled("commands", true),
        _ => false,
    }
}
pub(super) struct Session {
    id: u64,
    name: String,
    dir: PathBuf,
    shell: String,
    tx: flume::Sender<term::Control>,
    parser: Parser,
    at_prompt: bool,
    paused: bool,
    unix_dir: Option<String>,
    recent: Vec<term::Executed>,
    done: bool,
    pending: Option<PathBuf>,
    last: Instant,
    selection: Option<(CellPos, CellPos)>,
    _reader: Task<()>,
    _follow: Option<Task<()>>,
}

impl Session {
    fn send(&mut self, data: Vec<u8>) -> bool {
        if data.is_empty() || data.len() > 20000 || self.done {
            return false;
        }
        self.parser.screen_mut().set_scrollback(0);
        self.at_prompt = false;
        self.tx.try_send((data, 0, 0)).is_ok()
    }
    fn resize(&mut self, cols: u16, rows: u16) {
        if self.parser.screen().size() != (rows, cols)
            && self.tx.try_send((vec![], cols, rows)).is_ok()
        {
            self.parser.screen_mut().set_size(rows, cols);
        }
    }
    fn matches(&self, path: &std::path::Path) -> bool {
        if self.done {
            return false;
        }
        match (RemoteUrl::from_path(&self.dir), RemoteUrl::from_path(path)) {
            (Some(a), Some(b)) => a.same_origin(&b),
            (None, None) => self.dir == path,
            _ => false,
        }
    }
    fn process_bytes(&mut self, b: &[u8]) -> Option<PathBuf> {
        self.parser.process(b);
        if let Some(data) = self.parser.callbacks_mut().answer.take() {
            let _ = self.tx.try_send((data, 0, 0));
        }
        if let Some(hint) = self.parser.callbacks_mut().path.take()
            && self.shell == "PowerShell"
            && valid_hint(&hint)
        {
            self.at_prompt = true;
            let dest = PathBuf::from(hint);
            if dest != self.dir {
                self.dir = dest.clone();
                return Some(dest);
            }
        }
        None
    }
}

fn valid_hint(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && &b[1..3] == b":\\"
        && !s[2..].contains([':', '/'])
        && !s.chars().any(char::is_control)
        && !s[3..].split('\\').any(|x| matches!(x, "." | ".."))
}

pub(super) struct Console {
    owner: WeakEntity<Workspace>,
    main: gpui::AnyWindowHandle,
    hub: Arc<arke_remote::Remotes>,
    pub(super) focus: FocusHandle,
    pub(super) dir: PathBuf,
    pub(super) layout: Layout,
    pub(super) tabs: Vec<Session>,
    next_id: u64,
    active: usize,
    menu: &'static str,
    close_confirm: Option<usize>,
    notice: String,
    area: Rc<Cell<(u16, u16)>>,
    cell_metrics: Rc<Cell<(f32, f32)>>,
    body_bounds: Rc<Cell<Bounds<Pixels>>>,
    plus_x: Rc<Cell<f32>>,
    selecting: bool,
    paste_pending: Option<(u64, String)>,
    ime_text: String,
    ime_marked: Option<Range<usize>>,
    serials: Vec<String>,
    ssh_hosts: Vec<SshHost>,
    local_commands: Option<(u64, PathBuf, Vec<String>)>,
    baud: u32,
}

impl Console {
    pub(super) fn new(
        owner: WeakEntity<Workspace>,
        main: gpui::AnyWindowHandle,
        hub: Arc<arke_remote::Remotes>,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            owner,
            main,
            hub,
            dir,
            focus: cx.focus_handle(),
            layout: if cfg!(test) {
                Layout::default()
            } else {
                Layout::load()
            },
            tabs: vec![],
            next_id: 1,
            active: 0,
            menu: "",
            close_confirm: None,
            notice: String::new(),
            area: Rc::new(Cell::new((92, 16))),
            cell_metrics: Rc::new(Cell::new((8., 19.6))),
            body_bounds: Rc::new(Cell::new(Bounds::default())),
            plus_x: Rc::new(Cell::new(8.)),
            selecting: false,
            paste_pending: None,
            ime_text: String::new(),
            ime_marked: None,
            serials: vec![],
            ssh_hosts: vec![],
            local_commands: None,
            baud: 115200,
        }
    }

    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(super) fn clear_transient(&mut self) {
        self.paste_pending = None;
        self.ime_text.clear();
        self.ime_marked = None;
        self.close_confirm = None;
        self.menu = "";
        self.local_commands = None;
        for t in &mut self.tabs {
            t.pending = None;
            t._follow = None;
        }
    }
    pub(super) fn fill_command(
        &mut self,
        dir: &std::path::Path,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if !arke_native::enabled("commands", true)
            || classify_paste(text) != PasteKind::Direct
            || self.paste_pending.is_some()
            || !self.ime_text.is_empty()
        {
            return false;
        }
        if let Some(t) = self.tabs.get_mut(self.active)
            && can_fill(&t.shell, &t.dir, dir, t.at_prompt, t.done)
        {
            t.pending = None;
            t._follow = None;
            if t.send(text.as_bytes().to_vec()) {
                cx.notify();
                return true;
            }
        }
        false
    }
    fn request_close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(idx) else {
            return;
        };
        if t.shell == "SSH" && !t.done {
            self.menu = "";
            self.close_confirm = Some(idx);
            cx.notify();
        } else {
            self.close_tab_now(idx, cx);
        }
    }

    fn close_tab_now(&mut self, idx: usize, cx: &mut Context<Self>) {
        self.close_confirm = None;
        self.clear_transient();
        if idx < self.tabs.len() {
            if idx < self.active {
                self.active -= 1;
            }
            self.tabs.remove(idx);
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len().saturating_sub(1);
            }
        }
        self.menu = "";
        if self.tabs.is_empty() {
            self.host("hide", cx);
        }
        cx.notify();
    }

    pub(super) fn sync_pty_size(&mut self) {
        let (cols, rows) = self.area.get();
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.resize(cols, rows);
        }
    }

    fn on_session_output(
        &mut self,
        id: u64,
        chunks: Vec<Vec<u8>>,
        disconnected: bool,
        cx: &mut Context<Self>,
    ) {
        if self.owner.upgrade().is_none() {
            self.tabs.clear();
            return;
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let is_active = idx == self.active;
        let mut follow_to = None;
        {
            let t = &mut self.tabs[idx];
            if t.parser.callbacks().capture {
                let store = crate::settings::SettingsStore::global(cx);
                let settings = &store.read(cx).settings;
                let enabled = if t.shell == "PowerShell" {
                    settings.record_terminal_commands
                } else {
                    settings.record_shell_commands
                };
                t.parser.callbacks_mut().suppress = t.paused || !enabled;
            }
            for b in chunks {
                if let Some(path) = t.process_bytes(&b) {
                    follow_to = Some(path);
                }
            }
            let events = std::mem::take(&mut t.parser.callbacks_mut().completed);
            if matches!(t.shell.as_str(), "SSH" | "WSL") && t.parser.callbacks().capture {
                let enabled = crate::settings::SettingsStore::global(cx)
                    .read(cx)
                    .settings
                    .record_shell_commands
                    && session_history_allowed(&t.shell);
                if let Some(dir) = t.parser.callbacks_mut().unix_dir.take() {
                    t.unix_dir = Some(dir);
                    t.at_prompt = true;
                }
                if enabled && !t.paused {
                    for e in events.into_iter().filter(|e| e.dir.starts_with('/')) {
                        t.recent
                            .retain(|old| old.dir != e.dir || old.text != e.text);
                        t.recent.insert(0, e);
                    }
                    t.recent.truncate(64);
                } else if !enabled {
                    t.recent.clear();
                }
            } else if !events.is_empty()
                && !t.paused
                && t.shell == "PowerShell"
                && crate::settings::SettingsStore::global(cx)
                    .read(cx)
                    .settings
                    .record_terminal_commands
            {
                cx.background_executor()
                    .spawn(async move {
                        for event in events {
                            if valid_hint(&event.dir) {
                                let _ = arke_native::history::record(
                                    std::path::Path::new(&event.dir),
                                    &event.text,
                                    Some((event.success, event.millis)),
                                );
                            }
                        }
                    })
                    .detach();
            }
            if disconnected {
                t.recent.clear();
                t.unix_dir = None;
                t.done = true;
            }
            if is_active {
                let (cols, rows) = self.area.get();
                t.resize(cols, rows);
            }
        }
        if is_active
            && self.layout.follow == 2
            && let Some(to) = follow_to
            && self.dir != to
            && RemoteUrl::from_path(&self.dir).is_none()
        {
            let owner = self.owner.clone();
            let prior = self.dir.clone();
            cx.spawn(async move |_, cx| {
                if cx
                    .background_executor()
                    .spawn(async move { term::safe_local(&to).is_ok().then_some(to) })
                    .await
                    .is_some_and(|dest| {
                        owner
                            .update(cx, |s, cx| {
                                if s.dock.shown
                                    && !s.page_shown()
                                    && s.active_view().read(cx).current_path()
                                        == Some(prior.as_path())
                                {
                                    s.active_view().clone().update(cx, |v, cx| {
                                        v.navigate(dest, arke_core::NavKind::New, cx)
                                    });
                                }
                            })
                            .is_ok()
                    })
                {}
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn folder_changed(&mut self, dir: PathBuf, shown: bool, cx: &mut Context<Self>) {
        self.dir = dir.clone();
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.pending = None;
            t._follow = None;
            if shown
                && t.shell == "PowerShell"
                && self.layout.follow != 0
                && t.at_prompt
                && dir != t.dir
                && valid_hint(&dir.to_string_lossy())
            {
                let target = dir;
                self.notice.clear();
                t.last = Instant::now();
                let id = t.id;
                let stamp = t.last;
                let task = cx.spawn(async move |me, cx| {
                    let check_target = target.clone();
                    let checked = cx
                        .background_executor()
                        .spawn(async move {
                            term::safe_local(&check_target)
                                .is_ok()
                                .then_some(check_target)
                        })
                        .await;
                    let Some(dest) = checked else {
                        return;
                    };
                    let ok = me
                        .update(cx, |s, _| {
                            if s.dir == dest
                                && s.layout.follow != 0
                                && let Some(session) = s.tabs.get_mut(s.active)
                                && session.id == id
                                && session.at_prompt
                                && session.last == stamp
                                && session.dir != dest
                            {
                                session.pending = Some(dest);
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !ok {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(400))
                        .await;
                    let _ = me.update(cx, |s, cx| {
                        if let Some(session) = s.tabs.get_mut(s.active)
                            && session.id == id
                            && session.last == stamp
                            && let Some(dest) = session.pending.take()
                            && session.at_prompt
                            && !session.done
                            && session.shell == "PowerShell"
                            && dest != session.dir
                            && let Ok(cmd) = term::powershell_path(&dest.to_string_lossy())
                        {
                            session.send(format!("{cmd}\r").into_bytes());
                            cx.notify();
                        }
                    });
                });
                t._follow = Some(task);
            }
        }
    }

    pub(super) fn open_current(&mut self, cx: &mut Context<Self>) {
        if let Some(idx) = self.tabs.iter().position(|t| t.matches(&self.dir)) {
            self.clear_transient();
            self.active = idx;
            self.menu = "";
            return;
        }
        let kind = if RemoteUrl::from_path(&self.dir).is_some() {
            "SSH"
        } else if self.dir.to_string_lossy().starts_with(r"\\wsl") {
            "WSL"
        } else if arke_native::enabled("commands", true) {
            "PowerShell"
        } else {
            self.options("serial", cx);
            return;
        };
        self.start(kind, cx)
    }

    fn reconnect_active(&mut self, cx: &mut Context<Self>) {
        let Some(old) = self.tabs.get(self.active) else {
            return;
        };
        if !old.done {
            return;
        }
        let shell = old.shell.clone();
        let dir = old.dir.clone();
        self.clear_transient();
        self.tabs.remove(self.active);
        self.active = self.active.saturating_sub(1);
        let prev = self.dir.clone();
        self.dir = dir;
        self.start(&shell, cx);
        self.dir = prev;
    }

    fn start(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.menu = "";
        self.notice.clear();
        if self.tabs.len() >= 12
            || kind == "SSH" && self.tabs.iter().filter(|t| t.shell == "SSH").count() >= 8
        {
            self.notice = l("limit");
            return;
        }
        let serial = kind.starts_with("COM");
        let mut dir = self.dir.clone();
        let remote = RemoteUrl::from_path(&dir);
        if remote.is_some() && kind != "SSH" {
            dir = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
        }
        if kind == "SSH"
            && (remote.as_ref().is_none_or(|u| u.scheme != Scheme::Sftp)
                || !arke_native::enabled("remote", true))
        {
            self.notice = l("login");
            return;
        }
        if !serial && kind != "SSH" && !arke_native::enabled("commands", true) {
            self.notice = l("disabled");
            return;
        }
        let capture = kind == "PowerShell"
            && crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .record_terminal_commands;
        let token = if kind == "PowerShell" {
            term::prompt_token()
        } else {
            String::new()
        };
        let (tx, input) = flume::bounded(128);
        let (out, rx) = flume::bounded(96);
        let name = if kind == "SSH" {
            format!(
                "SSH · {}",
                remote
                    .as_ref()
                    .unwrap()
                    .origin()
                    .trim_start_matches("sftp://")
            )
        } else {
            kind.to_owned()
        };
        let (cols, rows) = self.area.get();
        let parser = vt100::Parser::new_with_callbacks(
            rows.clamp(2, 100),
            cols.clamp(8, 320),
            2200,
            term::Prompt {
                token: token.clone(),
                capture,
                ..Default::default()
            },
        );
        let hub = self.hub.clone();
        let shell = kind.to_owned();
        let path = dir.clone();
        let baud = self.baud;
        let result = std::thread::Builder::new()
            .name("native-terminal".into())
            .spawn(move || {
                let error = if shell == "SSH" {
                    hub.terminal(&remote.unwrap(), input, out.clone())
                        .err()
                        .map(|e| e.to_string())
                } else if serial {
                    term::serial(&shell, baud, input, out.clone())
                        .err()
                        .map(|e| e.to_string())
                } else {
                    term::local(&shell, &path, &token, capture, input, out.clone())
                        .err()
                        .map(|e| e.to_string())
                };
                if let Some(e) = error {
                    let _ = out.try_send(
                        format!(
                            "\r\n[Arke] {}\r\n",
                            e.chars()
                                .filter(|c| !c.is_control())
                                .take(400)
                                .collect::<String>()
                        )
                        .into_bytes(),
                    );
                }
            });
        if let Err(e) = result {
            self.notice = e.to_string();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let reader = cx.spawn(async move |weak, cx| {
            loop {
                match rx.recv_async().await {
                    Ok(first) => {
                        let mut batch = vec![first];
                        for _ in 0..63 {
                            match rx.try_recv() {
                                Ok(more) => batch.push(more),
                                Err(_) => break,
                            }
                        }
                        if weak
                            .update(cx, |this, cx| this.on_session_output(id, batch, false, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = weak.update(cx, |this, cx| {
                            this.on_session_output(id, Vec::new(), true, cx)
                        });
                        break;
                    }
                }
            }
        });
        let _ = tx.try_send((vec![], cols, rows));
        self.tabs.push(Session {
            id,
            name,
            dir,
            shell: kind.into(),
            tx,
            parser,
            at_prompt: false,
            paused: false,
            unix_dir: None,
            recent: vec![],
            done: false,
            pending: None,
            last: Instant::now(),
            selection: None,
            _reader: reader,
            _follow: None,
        });
        self.clear_transient();
        self.active = self.tabs.len() - 1;
        cx.notify();
    }

    fn options(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.close_confirm = None;
        self.menu = if self.menu == id { "" } else { id };
        self.notice.clear();
        self.local_commands = None;
        if self.menu == "commands"
            && let Some(t) = self
                .tabs
                .get(self.active)
                .filter(|t| t.shell == "PowerShell")
        {
            let (id, dir) = (t.id, t.dir.clone());
            let path = dir.clone();
            cx.spawn(async move |me, cx| {
                let rows = cx
                    .background_executor()
                    .spawn(async move {
                        arke_native::history::suggest(&path, "", false, false)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|r| r.text)
                            .collect::<Vec<_>>()
                    })
                    .await;
                let _ = me.update(cx, |s, cx| {
                    if s.menu == "commands"
                        && s.tabs
                            .get(s.active)
                            .is_some_and(|t| t.id == id && t.dir == dir)
                    {
                        s.local_commands = Some((id, dir, rows));
                        cx.notify();
                    }
                });
            })
            .detach();
        } else if self.menu == "serial" {
            cx.spawn(async move |me, cx| {
                let ports = cx
                    .background_executor()
                    .spawn(async { term::ports() })
                    .await;
                let _ = me.update(cx, |s, cx| {
                    s.serials = ports;
                    cx.notify()
                });
            })
            .detach()
        } else if self.menu == "new" && arke_native::enabled("remote", true) {
            cx.spawn(async move |me, cx| {
                let hosts = cx
                    .background_executor()
                    .spawn(async { arke_native::ssh_config::hosts() })
                    .await;
                let _ = me.update(cx, |s, cx| {
                    s.ssh_hosts = hosts;
                    cx.notify()
                });
            })
            .detach()
        }
        cx.notify()
    }

    fn open_ssh_host(&mut self, url_text: String, cx: &mut Context<Self>) {
        self.menu = "";
        let path = PathBuf::from(url_text);
        let owner = self.owner.clone();
        let main = self.main;
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, w, cx| {
                let _ = owner.update(cx, |s, cx| {
                    s.active_view()
                        .clone()
                        .update(cx, |v, cx| v.navigate(path, arke_core::NavKind::New, cx));
                    s.active_view().read(cx).focus_handle(cx).focus(w, cx);
                    cx.notify();
                });
            });
        });
    }

    fn host(&mut self, action: &'static str, cx: &mut Context<Self>) {
        self.menu = "";
        let owner = self.owner.clone();
        let main = self.main;
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, w, cx| {
                let _ = owner.update(cx, |s, cx| {
                    if action == "hide" {
                        s.fold_terminal(w, cx)
                    } else if action == "commands" {
                        s.panel_action("commands", &s.active_view().clone(), w, cx)
                    } else {
                        s.place_terminal(action, w, cx)
                    }
                });
            });
        });
    }

    fn point_to_cell(&self, pos: Point<Pixels>) -> Option<CellPos> {
        let bounds = self.body_bounds.get();
        let (cell_w, line_h) = self.cell_metrics.get();
        if cell_w <= 0. || line_h <= 0. {
            return None;
        }
        let local_x = (f32::from(pos.x - bounds.left())).max(0.);
        let local_y = (f32::from(pos.y - bounds.top())).max(0.);
        let t = self.tabs.get(self.active)?;
        let (rows, cols) = t.parser.screen().size();
        let row = ((local_y / line_h).floor() as usize).min(usize::from(rows).saturating_sub(1));
        let col = ((local_x / cell_w).floor() as usize).min(usize::from(cols).saturating_sub(1));
        Some((row, col))
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        cx.stop_propagation();
        if k.key == "h"
            && m.control
            && m.shift
            && self
                .tabs
                .get(self.active)
                .is_some_and(|t| matches!(t.shell.as_str(), "PowerShell" | "SSH" | "WSL"))
        {
            self.options("commands", cx);
            return;
        }
        if k.key == "f12" && m.alt {
            self.host("hide", cx);
            return;
        }
        if k.key == "escape" && self.paste_pending.is_some() {
            self.paste_pending = None;
            cx.notify();
            return;
        }
        if k.key == "escape" && self.close_confirm.is_some() {
            self.close_confirm = None;
            cx.notify();
            return;
        }
        if k.key == "enter"
            && let Some(idx) = self.close_confirm
        {
            self.close_tab_now(idx, cx);
            return;
        }
        if k.key == "escape" && !self.menu.is_empty() {
            self.menu = "";
            cx.notify();
            return;
        }
        if k.key == "escape" && self.layout.escape {
            self.host("hide", cx);
            return;
        }
        if m.control && m.shift && k.key == "c" {
            self.copy(cx);
            return;
        }
        if m.control && m.shift && k.key == "v" {
            self.paste(cx);
            return;
        }
        if !self.ime_text.is_empty() {
            return;
        }
        if let Some(t) = self.tabs.get_mut(self.active)
            && let Some(text) = encode(k, t.parser.screen().application_cursor())
        {
            t.selection = None;
            t.pending = None;
            t._follow = None;
            if !t.send(text.into_bytes()) {
                self.notice = l("busy")
            }
            cx.notify()
        }
    }
    fn copy(&self, cx: &mut App) {
        if let Some(t) = self.tabs.get(self.active) {
            let text = if let Some((a, b)) = t.selection {
                let picked = extract_selection(t.parser.screen(), a, b);
                if picked.is_empty() {
                    t.parser.screen().contents()
                } else {
                    picked
                }
            } else {
                t.parser.screen().contents()
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            match classify_paste(&text) {
                PasteKind::Direct => {
                    if let Some(t) = self.tabs.get_mut(self.active)
                        && !t.send(text.into_bytes())
                    {
                        self.notice = l("busy");
                    }
                    self.paste_pending = None;
                }
                PasteKind::ConfirmMultiline => {
                    self.notice.clear();
                    self.paste_pending = self
                        .tabs
                        .get(self.active)
                        .filter(|t| !t.done)
                        .map(|t| (t.id, text));
                }
                PasteKind::Reject => {
                    self.notice = l("unsafe");
                }
            }
            cx.notify();
        }
    }

    fn confirm_paste(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, text)) = self.paste_pending.take()
            && let Some(t) = self.tabs.get_mut(self.active)
            && t.id == id
            && !t.done
        {
            let payload = if t.parser.screen().bracketed_paste() {
                format!("\x1b[200~{text}\x1b[201~").into_bytes()
            } else {
                text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
            };
            if !t.send(payload) {
                self.notice = l("busy");
            }
        }
        self.focus.focus(w, cx);
        cx.notify();
    }
}

impl EntityInputHandler for Console {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let len = self.ime_text.encode_utf16().count();
        let start = range_utf16.start.min(len);
        let end = range_utf16.end.min(len);
        actual_range.replace(start..end);
        let s: String = self
            .ime_text
            .encode_utf16()
            .skip(start)
            .take(end - start)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|u| char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}'))
            .collect();
        Some(s)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.ime_text.encode_utf16().count();
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn set_selected_text_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut Context<Self>) {}

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.ime_text.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.ime_marked.clone()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked = None;
        self.ime_text.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked = None;
        self.ime_text.clear();
        if !new_text.is_empty()
            && let Some(t) = self.tabs.get_mut(self.active)
        {
            if classify_paste(new_text) != PasteKind::Direct {
                return;
            }
            t.selection = None;
            t.pending = None;
            let _ = t.send(new_text.as_bytes().to_vec());
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_text = new_text.to_owned();
        let len = self.ime_text.encode_utf16().count();
        self.ime_marked = (len > 0).then_some(0..len);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (cell_w, line_h) = self.cell_metrics.get();
        let (row, col) = self
            .tabs
            .get(self.active)
            .map(|t| t.parser.screen().cursor_position())
            .unwrap_or((0, 0));
        let left = bounds.left() + px(f32::from(col) * cell_w);
        let top = bounds.top() + px(f32::from(row) * line_h);
        Some(Bounds::from_corners(
            point(left, top),
            point(left + px(cell_w), top + px(line_h)),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}

fn encode(k: &gpui::Keystroke, app: bool) -> Option<String> {
    let m = k.modifiers;
    let key = k.key.as_str();
    if m.control && key == "backspace" {
        return Some("\x17".to_owned());
    }
    if m.control && key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        return Some(char::from(key.as_bytes()[0] & 31).to_string());
    }
    if m.alt && key == "left" {
        return Some("\x1bb".to_owned());
    }
    if m.alt && key == "right" {
        return Some("\x1bf".to_owned());
    }
    let s = match key {
        "enter" => "\r",
        "backspace" => "\x7f",
        "tab" if m.shift => "\x1b[Z",
        "tab" => "\t",
        "escape" => "\x1b",
        "space" => " ",
        "up" | "down" | "left" | "right" | "home" | "end" => {
            let b = match key {
                "up" => "A",
                "down" => "B",
                "left" => "D",
                "right" => "C",
                "home" => "H",
                _ => "F",
            };
            let mod_code =
                1 + u8::from(m.shift) + (u8::from(m.alt) * 2) + (u8::from(m.control) * 4);
            if mod_code > 1 {
                return Some(format!("\x1b[1;{mod_code}{b}"));
            }
            return Some(format!("\x1b{}{b}", if app { "O" } else { "[" }));
        }
        "delete" => "\x1b[3~",
        "pageup" => "\x1b[5~",
        "pagedown" => "\x1b[6~",
        "insert" => "\x1b[2~",
        "f1" => "\x1bOP",
        "f2" => "\x1bOQ",
        "f3" => "\x1bOR",
        "f4" => "\x1bOS",
        "f5" => "\x1b[15~",
        "f6" => "\x1b[17~",
        "f7" => "\x1b[18~",
        "f8" => "\x1b[19~",
        "f9" => "\x1b[20~",
        "f10" => "\x1b[21~",
        "f11" => "\x1b[23~",
        "f12" => "\x1b[24~",
        _ => {
            if let Some(c) = &k.key_char {
                c
            } else if key.chars().count() == 1 {
                if m.shift {
                    return Some(key.to_uppercase());
                }
                key
            } else {
                return None;
            }
        }
    };
    Some(if m.alt {
        format!("\x1b{s}")
    } else {
        s.to_owned()
    })
}

fn ink(c: vt100::Color) -> Option<gpui::Hsla> {
    let n = match c {
        vt100::Color::Default => return None,
        vt100::Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        vt100::Color::Idx(i) if i < 16 => {
            let dark = [
                0x464d57, 0xe67878, 0x80c485, 0xe7ca87, 0x80b5f5, 0xc899e3, 0x72d3ce, 0xd5dae0,
                0x969fa9, 0xff8888, 0xa0df94, 0xffe0a2, 0x99cbff, 0xd7a9ff, 0x83e8df, 0xf5f5f5,
            ];
            let light = [
                0x242931, 0xb52b33, 0x16763a, 0x875600, 0x2255a9, 0x823e92, 0x046976, 0x48515c,
                0x69707a, 0xb63245, 0x10682c, 0x915301, 0x1458ba, 0x71358d, 0x106772, 0x252e38,
            ];
            if theme::is_dark() {
                dark[i as usize]
            } else {
                light[i as usize]
            }
        }
        vt100::Color::Idx(i) if i < 232 => {
            let n = i - 16;
            let v = |b: u8| if b == 0 { 0 } else { 55 + 40 * b };
            u32::from_be_bytes([0, v(n / 36), v(n / 6 % 6), v(n % 6)])
        }
        vt100::Color::Idx(i) => u32::from(8 + 10 * (i - 232)) * 0x010101,
    };
    Some(gpui::rgb(n).into())
}

fn rows(
    s: &vt100::Screen,
    height: gpui::Pixels,
    sel: Option<(CellPos, CellPos)>,
    ime: &str,
) -> impl IntoIterator<Item = AnyElement> {
    let (r, c) = s.size();
    let cursor = s.cursor_position();
    let sel_bg: gpui::Hsla = theme::signal().opacity(0.26).into();
    let ime_owned = ime.to_owned();
    (0..r).map(move |row| {
        let mut line = String::new();
        let mut spans = Vec::new();
        for col in 0..c {
            let Some(cell) = s.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let begin = line.len();
            let caret = (row, col) == cursor && !s.hide_cursor() && s.scrollback() == 0;
            if caret && !ime_owned.is_empty() {
                line.push_str(&ime_owned);
                spans.push((
                    begin..line.len(),
                    HighlightStyle {
                        color: Some(theme::text().into()),
                        background_color: Some(theme::wash().into()),
                        underline: Some(gpui::UnderlineStyle {
                            thickness: px(1.),
                            color: Some(theme::signal().into()),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
                continue;
            }
            if cell.has_contents() {
                line.push_str(cell.contents())
            } else {
                line.push(' ')
            }
            let (mut fg, mut bg) = (ink(cell.fgcolor()), ink(cell.bgcolor()));
            if cell.inverse() {
                (fg, bg) = (
                    Some(bg.unwrap_or(theme::paper().into())),
                    Some(fg.unwrap_or(theme::text().into())),
                )
            }
            if in_selection(sel, usize::from(row), usize::from(col)) {
                bg = Some(sel_bg);
            }
            if caret {
                fg = Some(theme::on_signal().into());
                bg = Some(theme::signal().into());
            }
            if fg.is_some() || bg.is_some() || cell.bold() {
                spans.push((
                    begin..line.len(),
                    HighlightStyle {
                        color: fg,
                        background_color: bg,
                        font_weight: cell.bold().then_some(theme::FW_STRONG),
                        ..Default::default()
                    },
                ));
            }
        }
        div()
            .flex_none()
            .h(height)
            .line_height(height)
            .whitespace_nowrap()
            .child(StyledText::new(line).with_highlights(spans))
            .into_any_element()
    })
}

impl Console {
    fn activate_hook(&mut self, id: u64, kind: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = "";
        if !crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .record_shell_commands
            || self.paste_pending.is_some()
            || !self.ime_text.is_empty()
        {
            return;
        }
        let Some(t) = self
            .tabs
            .get_mut(self.active)
            .filter(|t| t.id == id && !t.done)
        else {
            return;
        };
        if !session_history_allowed(&t.shell) || t.parser.callbacks().capture {
            return;
        }
        let token = term::prompt_token();
        if let Some(hook) = term::shell_hook(kind, &token)
            && t.send(hook.into_bytes())
        {
            let cb = t.parser.callbacks_mut();
            cb.token = token;
            cb.capture = true;
            self.notice = l("cmd_scoped_confirm");
            self.focus.focus(w, cx);
        }
        cx.notify()
    }

    fn history_items(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![];
        let Some(t) = self.tabs.get(self.active) else {
            return rows;
        };
        let id = t.id;
        let store = crate::settings::SettingsStore::global(cx);
        let settings = &store.read(cx).settings;
        let local = t.shell == "PowerShell";
        let enabled = if local {
            settings.record_terminal_commands
        } else {
            settings.record_shell_commands
        };
        let note = |key: &str| {
            theme::type_caption(
                div()
                    .px(px(6.))
                    .text_color(theme::text_muted())
                    .child(l(key)),
            )
            .into_any_element()
        };
        if local {
            if self.dir == t.dir && RemoteUrl::from_path(&self.dir).is_none() {
                rows.push(button(
                    "cmd-manage",
                    l("cmd_manage"),
                    false,
                    cx.listener(|s, _, _, cx| s.host("commands", cx)),
                ));
            }
            if !enabled || !t.parser.callbacks().capture {
                rows.push(note("cmd_local_note"));
            }
        } else {
            if !session_history_allowed(&t.shell) {
                return rows;
            }
            if !enabled {
                return vec![note("cmd_scoped_note")];
            }
            if !t.parser.callbacks().capture {
                rows.push(note("cmd_scoped_confirm"));
                for kind in ["Bash", "Zsh"] {
                    rows.push(button(
                        kind,
                        kind,
                        false,
                        cx.listener(move |s, _, w, cx| s.activate_hook(id, kind, w, cx)),
                    ));
                }
                return rows;
            }
        }
        if enabled && t.parser.callbacks().capture {
            rows.push(button(
                "cmd-toggle",
                l(if t.paused { "cmd_resume" } else { "cmd_pause" }),
                false,
                cx.listener(move |s, _, _, cx| {
                    if let Some(t) = s.tabs.get_mut(s.active).filter(|t| t.id == id) {
                        if !t.paused || t.at_prompt {
                            t.paused = !t.paused;
                        } else {
                            s.notice = l("cmd_busy");
                        }
                    }
                    s.menu = "";
                    cx.notify()
                }),
            ));
        }
        let data = if local {
            self.local_commands
                .as_ref()
                .filter(|(tab, path, _)| *tab == id && *path == t.dir)
                .map(|v| v.2.clone())
                .unwrap_or_default()
        } else {
            t.recent
                .iter()
                .filter(|e| Some(&e.dir) == t.unix_dir.as_ref())
                .take(8)
                .map(|e| e.text.clone())
                .collect()
        };
        if data.is_empty() {
            rows.push(note("cmd_empty"));
        }
        for (i, cmd) in data.into_iter().enumerate() {
            let dir = t.dir.clone();
            let unix = t.unix_dir.clone();
            rows.push(button(
                ("session-cmd", i),
                cmd.clone(),
                false,
                cx.listener(move |s, _, w, cx| {
                    s.menu = "";
                    let mut ok = false;
                    if s.tabs.get(s.active).is_some_and(|t| t.id == id) {
                        if local {
                            ok = s.fill_command(&dir, &cmd, cx);
                        } else if crate::settings::SettingsStore::global(cx)
                            .read(cx)
                            .settings
                            .record_shell_commands
                            && s.paste_pending.is_none()
                            && s.ime_text.is_empty()
                            && classify_paste(&cmd) == PasteKind::Direct
                            && let Some(t) = s.tabs.get_mut(s.active)
                            && session_history_allowed(&t.shell)
                            && t.at_prompt
                            && unix.is_some()
                            && t.unix_dir == unix
                            && t.recent
                                .iter()
                                .any(|r| Some(&r.dir) == unix.as_ref() && r.text == cmd)
                        {
                            ok = t.send(cmd.as_bytes().to_vec());
                        }
                    }
                    if ok {
                        s.focus.focus(w, cx)
                    } else {
                        s.notice = l("cmd_busy")
                    }
                    cx.notify();
                }),
            ));
        }
        rows
    }

    fn menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.menu.is_empty() {
            return None;
        }
        let mut items = vec![];
        macro_rules! item {
            ($key:expr,$name:expr,$f:expr) => {
                items.push(button($key, $name, false, cx.listener($f)))
            };
        }
        match self.menu {
            "commands" => items = self.history_items(cx),
            "new" => {
                let mut sections: Vec<Vec<AnyElement>> = Vec::new();
                if arke_native::enabled("commands", true) {
                    let mut local = Vec::new();
                    for kind in ["PowerShell", "CMD", "WSL"] {
                        local.push(button(
                            kind,
                            kind,
                            false,
                            cx.listener(move |s, _, w, cx| {
                                s.start(kind, cx);
                                s.focus.focus(w, cx);
                            }),
                        ));
                    }
                    sections.push(local);
                }
                if arke_native::enabled("remote", true) {
                    let mut ssh = Vec::new();
                    if let Some(url) =
                        RemoteUrl::from_path(&self.dir).filter(|u| u.scheme == Scheme::Sftp)
                    {
                        let label = format!("SSH · {}", url.origin().trim_start_matches("sftp://"));
                        ssh.push(button(
                            "ssh",
                            label,
                            false,
                            cx.listener(|s, _, w, cx| {
                                s.start("SSH", cx);
                                s.focus.focus(w, cx);
                            }),
                        ));
                    }
                    for (i, host) in self.ssh_hosts.iter().enumerate() {
                        if let Some(url) = host.sftp_url() {
                            let label = format!("SSH · {}", host.alias);
                            ssh.push(button(
                                ("ssh-host", i),
                                label,
                                false,
                                cx.listener(move |s, _, _, cx| {
                                    s.open_ssh_host(url.clone(), cx);
                                }),
                            ));
                        }
                    }
                    if !ssh.is_empty() {
                        sections.push(ssh);
                    }
                }
                if arke_native::enabled("serial", false) {
                    sections.push(vec![button(
                        "serial",
                        l("serial"),
                        false,
                        cx.listener(|s, _, _, cx| {
                            s.options("serial", cx);
                        }),
                    )]);
                }
                for (si, group) in sections.into_iter().enumerate() {
                    if si > 0 {
                        items.push(
                            div()
                                .h(px(1.))
                                .w_full()
                                .my(px(2.))
                                .bg(theme::line())
                                .into_any_element(),
                        );
                    }
                    items.extend(group);
                }
            }
            "serial" => {
                let mut baud_chips = Vec::new();
                for rate in [9600, 19200, 38400, 57600, 115200, 230400, 921600] {
                    baud_chips.push(button(
                        ("baud", rate as usize),
                        rate.to_string(),
                        rate == self.baud,
                        cx.listener(move |s, _, _, cx| {
                            s.baud = rate;
                            cx.notify();
                        }),
                    ));
                }
                let mut port_rows: Vec<AnyElement> = Vec::new();
                if self.serials.is_empty() {
                    port_rows.push(
                        theme::type_caption(
                            div()
                                .px(theme::s_8())
                                .py(theme::s_4())
                                .text_color(theme::text_muted())
                                .child(l("noport")),
                        )
                        .into_any_element(),
                    );
                } else {
                    let baud_label = format!("{} →", self.baud);
                    for (i, port) in self.serials.iter().cloned().enumerate() {
                        let open_port = port.clone();
                        port_rows.push(
                            div()
                                .id(("com", i))
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(28.))
                                .px(theme::s_8())
                                .rounded(theme::r_row())
                                .cursor_pointer()
                                .hover(|d| d.bg(theme::wash()))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.start(&open_port, cx);
                                    s.focus.focus(w, cx);
                                }))
                                .child(theme::type_dense(div().child(port)))
                                .child(theme::type_caption(
                                    div()
                                        .text_color(theme::text_muted())
                                        .child(baud_label.clone()),
                                ))
                                .into_any_element(),
                        );
                    }
                }
                return Some(
                    div()
                        .id("term-options")
                        .flex()
                        .flex_col()
                        .w(px(268.))
                        .gap(theme::s_8())
                        .p(theme::s_8())
                        .max_h(px(300.))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(theme::type_caption(
                                    div().text_color(theme::text_muted()).child(l("baud_rate")),
                                ))
                                .child(div().flex().flex_wrap().gap(px(4.)).children(baud_chips)),
                        )
                        .child(div().h(px(1.)).w_full().bg(theme::line()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(theme::type_caption(
                                            div()
                                                .text_color(theme::text_muted())
                                                .child(l("serial_port")),
                                        ))
                                        .child(button(
                                            "serial-refresh",
                                            "↻",
                                            false,
                                            cx.listener(|_, _, _, cx| {
                                                cx.spawn(async move |me, cx| {
                                                    let ports = cx
                                                        .background_executor()
                                                        .spawn(async { term::ports() })
                                                        .await;
                                                    let _ = me.update(cx, |s, cx| {
                                                        s.serials = ports;
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            }),
                                        )),
                                )
                                .children(port_rows),
                        )
                        .into_any_element(),
                );
            }
            "close" => {
                item!("terminate", l("confirmclose"), |s, _, _, cx| {
                    if s.active < s.tabs.len() {
                        s.tabs.remove(s.active);
                        s.active = s.active.saturating_sub(1);
                    }
                    s.menu = "";
                    if s.tabs.is_empty() {
                        s.host("hide", cx)
                    }
                    cx.notify()
                });
                item!("cancel", l("cancel"), |s, _, _, cx| s.options("close", cx))
            }
            "tasks" => {
                if let Some(t) = self.tabs.get(self.active)
                    && t.shell == "SSH"
                    && arke_native::enabled("remote", true)
                {
                    if let Some(dest) =
                        RemoteUrl::from_path(&self.dir).filter(|_| t.matches(&self.dir))
                        && let Ok(cd) = term::remote_path(&dest.path)
                    {
                        item!("cd", cd.clone(), move |s, _, w, cx| s.insert(&cd, w, cx));
                    }
                    if let Ok(map) = serde_json::from_str::<
                        std::collections::BTreeMap<String, String>,
                    >(arke_native::REMOTE)
                    {
                        for (i, (label, cmd)) in map.into_iter().enumerate() {
                            item!(("task", i), label, move |s, _, w, cx| s.insert(&cmd, w, cx))
                        }
                    }
                }
            }
            _ => {
                for m in ["bottom", "right", "float"] {
                    items.push(button(
                        m,
                        l(m),
                        self.layout.mode == m,
                        cx.listener(move |s, _, _, cx| s.host(m, cx)),
                    ))
                }
                for (i, id) in ["independent", "follow", "both"].iter().enumerate() {
                    items.push(button(
                        ("follow", i),
                        l(id),
                        self.layout.follow == i as u8,
                        cx.listener(move |s, _, _, cx| {
                            s.layout.follow = i as u8;
                            let _ = s.layout.save();
                            for t in &mut s.tabs {
                                t.pending = None;
                                t._follow = None;
                            }
                            cx.notify();
                        }),
                    ))
                }
                for (id, delta) in [("A−", -1), ("A+", 1)] {
                    item!(id, id, move |s, _, _, cx| {
                        s.layout.font = (s.layout.font + delta).clamp(10, 26);
                        let _ = s.layout.save();
                        cx.notify()
                    });
                }
                item!("copy", l("copy"), |s, _, _, cx| s.copy(cx));
                item!("paste", l("paste"), |s, _, _, cx| s.paste(cx));
                if self
                    .tabs
                    .get(self.active)
                    .is_some_and(|t| matches!(t.shell.as_str(), "PowerShell" | "WSL" | "SSH"))
                {
                    item!("history", l("history"), |s, _, _, cx| s
                        .options("commands", cx));
                }
            }
        }
        Some(
            div()
                .id("term-options")
                .flex()
                .flex_col()
                .items_stretch()
                .gap(px(2.))
                .max_h(px(280.))
                .overflow_y_scroll()
                .children(items)
                .into_any_element(),
        )
    }

    fn insert(&mut self, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.get_mut(self.active)
            && t.shell == "SSH"
            && classify_paste(text) == PasteKind::Direct
        {
            t.send(text.as_bytes().to_vec());
        }
        self.menu = "";
        self.focus.focus(w, cx);
        cx.notify();
    }
}

impl Render for Console {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.tabs.iter().any(|t| !t.recent.is_empty())
            && !crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .record_shell_commands
        {
            for t in &mut self.tabs {
                t.recent.clear();
            }
        }
        let mut bar = div()
            .flex()
            .items_center()
            .h(theme::h_ctx())
            .w_full()
            .flex_none()
            .px(theme::s_8())
            .gap(theme::s_4())
            .border_b_1()
            .border_color(theme::line());
        let mut tabs = div()
            .id("term-tabs")
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .items_center()
            .gap(theme::s_4());
        for (i, t) in self.tabs.iter().enumerate() {
            let active = self.active == i;
            let title = if t.done {
                format!("{} · {}", t.name, l("ended"))
            } else {
                t.name.clone()
            };
            tabs = tabs.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .pl(theme::s_8())
                    .pr(px(4.))
                    .h(px(24.))
                    .rounded(theme::r_row())
                    .bg(if active {
                        theme::wash()
                    } else {
                        gpui::transparent_black().into()
                    })
                    .border_1()
                    .border_color(if active {
                        theme::line()
                    } else {
                        gpui::transparent_black().into()
                    })
                    .hover(|d| d.bg(theme::wash()))
                    .child(
                        div()
                            .id(("session", i))
                            .cursor_pointer()
                            .text_size(theme::fs_12())
                            .text_color(if active {
                                theme::text()
                            } else {
                                theme::text_muted()
                            })
                            .child(title)
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.clear_transient();
                                s.active = i;
                                s.notice.clear();
                                s.menu = "";
                                s.close_confirm = None;
                                s.sync_pty_size();
                                s.focus.focus(w, cx);
                                cx.notify()
                            })),
                    )
                    .child(
                        div()
                            .id(("session-close", i))
                            .cursor_pointer()
                            .px(px(4.))
                            .rounded(theme::r_row())
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .hover(|d| d.bg(theme::line()).text_color(theme::text()))
                            .child("×")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.request_close_tab(i, cx);
                            })),
                    ),
            );
        }
        // Keep '+' right beside the last session tab (CLion / Windows Terminal style).
        let plus_x = self.plus_x.clone();
        let body_bounds_for_plus = self.body_bounds.clone();
        tabs = tabs.child(
            div()
                .relative()
                .flex_none()
                .child(
                    gpui::canvas(
                        move |b, _, _| {
                            let origin_x = f32::from(body_bounds_for_plus.get().left());
                            let local = (f32::from(b.left()) - origin_x + 8.).max(8.);
                            plus_x.set(local);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(icon(
                    "new",
                    Icon::Plus,
                    l("new"),
                    cx.listener(|s, _, _, cx| s.options("new", cx)),
                )),
        );
        bar = bar.child(tabs);
        if self
            .tabs
            .get(self.active)
            .is_some_and(|t| !t.done && matches!(t.shell.as_str(), "PowerShell" | "SSH" | "WSL"))
        {
            bar = bar.child(icon(
                "term-history",
                Icon::History,
                l("cmd_session"),
                cx.listener(|s, _, _, cx| s.options("commands", cx)),
            ));
        }
        if self.tabs.get(self.active).is_some_and(|t| t.done) {
            bar = bar.child(button(
                "reconnect",
                "↻",
                false,
                cx.listener(|s, _, w, cx| {
                    s.reconnect_active(cx);
                    s.focus.focus(w, cx);
                }),
            ));
        }
        if self.tabs.get(self.active).is_some_and(|t| t.shell == "SSH") {
            bar = bar.child(icon(
                "tasks",
                Icon::Bolt,
                l("tasks"),
                cx.listener(|s, _, _, cx| s.options("tasks", cx)),
            ));
        }
        bar = bar
            .child(icon(
                "more",
                Icon::More,
                l("layout"),
                cx.listener(|s, _, _, cx| s.options("more", cx)),
            ))
            .child(button(
                "hide",
                "—",
                false,
                cx.listener(|s, _, _, cx| s.host("hide", cx)),
            ));
        let menu = self.menu(cx);
        let align_right = matches!(self.menu, "more" | "tasks" | "commands");
        let close_confirm_bar = self.close_confirm.and_then(|idx| {
            let name = self.tabs.get(idx)?.name.clone();
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::s_12())
                    .py(theme::s_8())
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::line())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_menu())
                    .child(theme::type_dense(
                        div().child(format!("{} · {name}", l("close_ssh_prompt"))),
                    ))
                    .child(button(
                        "confirm-close-tab",
                        l("close_confirm"),
                        true,
                        cx.listener(move |s, _, _, cx| s.close_tab_now(idx, cx)),
                    ))
                    .child(button(
                        "cancel-close-tab",
                        l("cancel"),
                        false,
                        cx.listener(|s, _, w, cx| {
                            s.close_confirm = None;
                            s.focus.focus(w, cx);
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            )
        });
        let popover = close_confirm_bar.or_else(|| {
            menu.map(|m| {
                div()
                    .min_w(px(180.))
                    .max_w(px(360.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::line())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_menu())
                    .p(theme::s_4())
                    .child(m)
                    .into_any_element()
            })
        });
        let paste_bar = self
            .paste_pending
            .as_ref()
            .filter(|(id, _)| {
                self.tabs
                    .get(self.active)
                    .is_some_and(|t| t.id == *id && !t.done)
            })
            .map(|(_, text)| {
                let line_count = text.lines().count().max(1);
                let first = text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(48)
                    .collect::<String>();
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::s_8())
                    .py(theme::s_4())
                    .bg(theme::wash())
                    .border_b_1()
                    .border_color(theme::line())
                    .child(theme::type_caption(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{line_count} {} · {first}", l("paste_lines"))),
                    ))
                    .child(button(
                        "paste-confirm",
                        l("paste"),
                        true,
                        cx.listener(|s, _, w, cx| s.confirm_paste(w, cx)),
                    ))
                    .child(button(
                        "paste-cancel",
                        l("cancel"),
                        false,
                        cx.listener(|s, _, w, cx| {
                            s.paste_pending = None;
                            s.focus.focus(w, cx);
                            cx.notify();
                        }),
                    ))
            });

        let fs = theme::scaled_px(self.layout.font as f32);
        let line = fs * 1.4;
        let sample = gpui::TextRun {
            len: 10,
            font: gpui::font(theme::mono_font()),
            color: theme::text().into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = w
            .text_system()
            .shape_line("MMMMMMMMMM".into(), fs, &[sample], None);
        let cell_w = (f32::from(shaped.width) / 10.).max(f32::from(fs) * 0.52);
        let line_h = f32::from(line);
        self.cell_metrics.set((cell_w, line_h));

        let area = self.area.clone();
        let body_bounds = self.body_bounds.clone();
        let entity = cx.entity().clone();
        let focus_handle = self.focus.clone();
        let weak_resize = cx.weak_entity();
        let measure = gpui::canvas(
            move |b, _, _| {
                body_bounds.set(b);
                let new_cols = (f32::from(b.size.width) / cell_w).floor().clamp(8., 320.) as u16;
                let new_rows = (f32::from(b.size.height) / line_h).floor().clamp(2., 100.) as u16;
                let prev = area.get();
                area.set((new_cols, new_rows));
                (prev != (new_cols, new_rows), b)
            },
            move |_, (resized, b), w, cx| {
                w.handle_input(
                    &focus_handle,
                    ElementInputHandler::new(b, entity.clone()),
                    cx,
                );
                if resized {
                    let weak = weak_resize.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |s, _| s.sync_pty_size());
                    });
                }
            },
        )
        .absolute()
        .size_full();

        let mut body = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .overflow_hidden()
            .font_family(theme::mono_font())
            .text_size(fs)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    s.menu = "";
                    s.focus.focus(w, cx);
                    if let Some(pos) = s.point_to_cell(e.position)
                        && let Some(t) = s.tabs.get_mut(s.active)
                    {
                        t.selection = Some((pos, pos));
                        s.selecting = true;
                    }
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if !s.selecting {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    s.selecting = false;
                    return;
                }
                if let Some(pos) = s.point_to_cell(e.position)
                    && let Some(t) = s.tabs.get_mut(s.active)
                    && let Some((anchor, _)) = t.selection
                {
                    t.selection = Some((anchor, pos));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _: &MouseUpEvent, _, _| {
                    s.selecting = false;
                }),
            )
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                if let Some(t) = s.tabs.get_mut(s.active) {
                    let screen = t.parser.screen_mut();
                    let d = f32::from(e.delta.pixel_delta(px(18.)).y);
                    let n = screen.scrollback().saturating_add_signed((d / 8.) as isize);
                    screen.set_scrollback(n);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(measure);

        let mut status = self.notice.clone();
        if let Some(t) = self.tabs.get(self.active) {
            body = body.children(rows(t.parser.screen(), line, t.selection, &self.ime_text));
            if status.is_empty() {
                status = if t.shell == "SSH" {
                    format!("{}  ·  {}", t.name, l("ssh_tip"))
                } else {
                    format!("{}  ·  {}", t.shell, t.dir.display())
                }
            }
        } else {
            body = body.child(l("new"))
        }

        div()
            .id("native-terminal")
            .relative()
            .track_focus(&self.focus)
            .key_context("NativeTerminal")
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::paper())
            .text_color(theme::text())
            .child(bar)
            .children(paste_bar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(theme::s_8())
                    .pt(theme::s_4())
                    .child(body),
            )
            .child(theme::type_caption(
                div()
                    .px(theme::s_8())
                    .py(theme::s_4())
                    .text_color(theme::text_muted())
                    .truncate()
                    .child(status),
            ))
            .children(popover.map(|pop| {
                let panel_w = f32::from(self.body_bounds.get().size.width).max(260.);
                let anchor_left = self.plus_x.get().clamp(8., (panel_w - 200.).max(8.));
                div()
                    .id("term-popover")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .absolute()
                    .top(theme::h_ctx() + px(2.))
                    .when(align_right, |d| d.right(theme::s_8()))
                    .when(!align_right, |d| d.left(px(anchor_left)))
                    .child(pop)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_history_checks_the_active_target() {
        let local = std::path::Path::new(r"C:\users");
        assert!(can_fill("PowerShell", local, local, true, false));
        for shell in ["SSH", "COM1", "CMD", "WSL"] {
            assert!(!can_fill(shell, local, local, true, false));
        }
        assert!(!can_fill(
            "PowerShell",
            local,
            std::path::Path::new(r"C:\other"),
            true,
            false
        ));
        assert!(!can_fill("PowerShell", local, local, false, false));
        assert!(!can_fill("PowerShell", local, local, true, true));
    }
    #[test]
    fn safety() {
        assert_eq!(classify_paste("\x1b[200~"), PasteKind::Reject);
        assert_eq!(classify_paste("ls\npwd"), PasteKind::ConfirmMultiline);
        assert_eq!(classify_paste("a\tb"), PasteKind::ConfirmMultiline);
        assert_eq!(classify_paste("dir a"), PasteKind::Direct);
        assert!(valid_hint(r"C:\a"));
        for s in [r"\\server\a", r"Z:\file:ads", "x", "C:\\..\r"] {
            assert!(!valid_hint(s))
        }
    }
    #[test]
    fn key_bytes() {
        for (k, v) in [
            ("up", "\x1b[A"),
            ("ctrl-c", "\x03"),
            ("ctrl-left", "\x1b[1;5D"),
            ("shift-right", "\x1b[1;2C"),
            ("ctrl-backspace", "\x17"),
            ("tab", "\t"),
            ("enter", "\r"),
            ("f12", "\x1b[24~"),
        ] {
            assert_eq!(
                encode(&gpui::Keystroke::parse(k).unwrap(), false).unwrap(),
                v
            )
        }
    }
}
