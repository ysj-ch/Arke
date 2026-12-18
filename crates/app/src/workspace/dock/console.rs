use super::*;
use crate::{
    assets::Icon,
    native_ui::{button, icon},
    theme,
};
use arke_native::{Layout, term, vt100};
use gpui::{
    ClipboardItem, FocusHandle, HighlightStyle, KeyDownEvent, MouseButton, ScrollEvent, StyledText,
    WeakEntity,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
type Parser = vt100::Parser<term::Prompt>;
pub(super) struct Session {
    name: String,
    dir: PathBuf,
    shell: String,
    tx: flume::Sender<term::Control>,
    rx: flume::Receiver<Vec<u8>>,
    parser: Parser,
    at_prompt: bool,
    done: bool,
    pending: Option<PathBuf>,
    last: Instant,
}
impl Session {
    fn send(&mut self, data: Vec<u8>) -> bool {
        if data.is_empty() || data.len() > 16384 || self.done {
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
    fn pump(&mut self) -> (bool, Option<PathBuf>) {
        let mut changed = false;
        let mut path = None;
        for _ in 0..24 {
            match self.rx.try_recv() {
                Ok(b) => {
                    changed = true;
                    self.parser.process(&b);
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
                            path = Some(dest.clone());
                            self.dir = dest;
                        }
                    }
                }
                Err(flume::TryRecvError::Disconnected) => {
                    if !self.done {
                        self.done = true;
                        changed = true
                    }
                    break;
                }
                Err(_) => break,
            }
        }
        if self.last.elapsed() > Duration::from_millis(400)
            && let Some(dir) = self.pending.take()
            && self.at_prompt
            && !self.done
            && self.shell == "PowerShell"
            && dir != self.dir
            && let Ok(cmd) = term::powershell_path(&dir.to_string_lossy())
        {
            self.send(format!("{cmd}\r").into_bytes());
            changed = true;
        }
        (changed, path)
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
    active: usize,
    menu: &'static str,
    notice: String,
    area: Rc<Cell<(u16, u16)>>,
    serials: Vec<String>,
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
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(34))
                    .await;
                if !weak.update(cx, |this, cx| this.tick(cx)).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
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
            active: 0,
            menu: "",
            notice: String::new(),
            area: Rc::new(Cell::new((92, 16))),
            serials: vec![],
            baud: 115200,
        }
    }
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.owner.upgrade().is_none() {
            self.tabs.clear();
            let h = cx.windows().into_iter().find(|w| {
                w.downcast::<Console>()
                    .is_some_and(|h| h.entity(cx).is_ok_and(|v| v.entity_id() == cx.entity_id()))
            });
            if let Some(w) = h {
                cx.defer(move |cx| {
                    let _ = w.update(cx, |_, win, _| win.remove_window());
                });
            }
            return false;
        }
        let (cols, rows) = self.area.get();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i == self.active {
                t.resize(cols, rows);
            }
            let (changed, path) = t.pump();
            if changed {
                cx.notify()
            }
            if i == self.active
                && self.layout.follow == 2
                && let Some(to) = path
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
                .detach()
            }
        }
        true
    }
    pub(super) fn folder_changed(&mut self, dir: PathBuf, shown: bool, cx: &mut Context<Self>) {
        self.dir = dir.clone();
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.pending = None;
            if shown
                && t.shell == "PowerShell"
                && self.layout.follow != 0
                && t.at_prompt
                && dir != t.dir
                && valid_hint(&dir.to_string_lossy())
            {
                let target = dir.clone();
                self.notice.clear();
                t.last = Instant::now();
                let tx = t.tx.clone();
                let stamp = t.last;
                cx.spawn(async move |me, cx| {
                    let checked = cx
                        .background_executor()
                        .spawn(async move { term::safe_local(&target).is_ok().then_some(target) })
                        .await;
                    if let Some(dest) = checked {
                        let _ = me.update(cx, |s, _| {
                            if s.dir == dest
                                && s.layout.follow != 0
                                && let Some(session) = s.tabs.get_mut(s.active)
                                && session.tx.same_channel(&tx)
                                && session.at_prompt
                                && session.last == stamp
                                && session.dir != dest
                            {
                                session.pending = Some(dest);
                            }
                        });
                    }
                })
                .detach();
            }
        }
    }
    pub(super) fn open_current(&mut self, cx: &mut Context<Self>) {
        if let Some(idx) = self.tabs.iter().position(|t| t.matches(&self.dir)) {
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
        let token = if kind == "PowerShell" {
            format!(
                "p{:x}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            )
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
        let parser = vt100::Parser::new_with_callbacks(
            16,
            92,
            2200,
            term::Prompt {
                token: token.clone(),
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
                    term::local(&shell, &path, &token, input, out.clone())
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
        self.tabs.push(Session {
            name,
            dir,
            shell: kind.into(),
            tx,
            rx,
            parser,
            at_prompt: false,
            done: false,
            pending: None,
            last: Instant::now(),
        });
        self.active = self.tabs.len() - 1;
        cx.notify();
    }
    fn options(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.menu = if self.menu == id { "" } else { id };
        self.notice.clear();
        if self.menu == "serial" {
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
        }
        cx.notify()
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
    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        cx.stop_propagation();
        if k.key == "f12" && m.alt {
            self.host("hide", cx);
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
        if let Some(t) = self.tabs.get_mut(self.active)
            && let Some(text) = encode(k, t.parser.screen().application_cursor())
        {
            t.pending = None;
            if !t.send(text.into_bytes()) {
                self.notice = l("busy")
            }
            cx.notify();
        }
    }
    fn copy(&self, cx: &mut App) {
        if let Some(t) = self.tabs.get(self.active) {
            cx.write_to_clipboard(ClipboardItem::new_string(t.parser.screen().contents()));
        }
    }
    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
            && let Some(t) = self.tabs.get_mut(self.active)
        {
            if !safe_paste(&text) {
                self.notice = l("unsafe");
            } else if !t.send(text.into_bytes()) {
                self.notice = l("busy")
            }
            cx.notify()
        }
    }
}
fn safe_paste(text: &str) -> bool {
    !text.is_empty() && text.len() <= 16384 && !text.chars().any(char::is_control)
}
fn encode(k: &gpui::Keystroke, app: bool) -> Option<String> {
    let m = k.modifiers;
    let key = k.key.as_str();
    if m.control && key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        return Some(char::from(key.as_bytes()[0] & 31).to_string());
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
fn rows(s: &vt100::Screen, height: gpui::Pixels) -> impl IntoIterator<Item = AnyElement> {
    let (r, c) = s.size();
    let cursor = s.cursor_position();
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
            if cell.has_contents() {
                line.push_str(cell.contents())
            } else {
                line.push(' ')
            }
            let caret = (row, col) == cursor && !s.hide_cursor() && s.scrollback() == 0;
            let (mut fg, mut bg) = (ink(cell.fgcolor()), ink(cell.bgcolor()));
            if cell.inverse() {
                (fg, bg) = (
                    Some(bg.unwrap_or(theme::paper().into())),
                    Some(fg.unwrap_or(theme::text().into())),
                )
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
            "new" => {
                if arke_native::enabled("commands", true) {
                    for kind in ["PowerShell", "CMD", "WSL"] {
                        item!(kind, kind, move |s, _, w, cx| {
                            s.start(kind, cx);
                            s.focus.focus(w, cx)
                        })
                    }
                }
                if arke_native::enabled("remote", true) {
                    item!("ssh", "SSH", |s, _, w, cx| {
                        s.start("SSH", cx);
                        s.focus.focus(w, cx)
                    })
                }
                if arke_native::enabled("serial", false) {
                    item!("serial", l("serial"), |s, _, _, cx| s.options("serial", cx))
                }
            }
            "serial" => {
                for rate in [9600, 19200, 38400, 57600, 115200, 230400, 921600] {
                    items.push(button(
                        ("baud", rate as usize),
                        rate.to_string(),
                        rate == self.baud,
                        cx.listener(move |s, _, _, cx| {
                            s.baud = rate;
                            cx.notify()
                        }),
                    ))
                }
                if self.serials.is_empty() {
                    items.push(div().child(l("noport")).into_any_element())
                }
                for (i, port) in self.serials.iter().cloned().enumerate() {
                    item!(("com", i), port.clone(), move |s, _, w, cx| {
                        s.start(&port, cx);
                        s.focus.focus(w, cx)
                    })
                }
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
                                t.pending = None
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
                for (id, d) in [("−", -50), ("+", 50)] {
                    item!(id, id, move |s, _, _, cx| {
                        if s.layout.mode == "right" {
                            s.layout.right = (s.layout.right + d).clamp(300, 1900);
                            s.host("right", cx)
                        } else {
                            s.layout.bottom = (s.layout.bottom + d).clamp(180, 1600);
                        }
                        let _ = s.layout.save();
                        cx.notify()
                    });
                }
                item!("copy", l("copy"), |s, _, _, cx| s.copy(cx));
                item!("paste", l("paste"), |s, _, _, cx| s.paste(cx));
                item!("history", l("history"), |s, _, _, cx| s
                    .host("commands", cx));
            }
        }
        Some(
            div()
                .id("term-options")
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::s_4())
                .px(theme::s_8())
                .max_h(px(110.))
                .overflow_y_scroll()
                .children(items)
                .into_any_element(),
        )
    }
    fn insert(&mut self, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.get_mut(self.active)
            && t.shell == "SSH"
            && safe_paste(text)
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
            let title = if t.done {
                format!("{} · {}", t.name, l("ended"))
            } else {
                t.name.clone()
            };
            tabs = tabs.child(button(
                ("session", i),
                title,
                self.active == i,
                cx.listener(move |s, _, w, cx| {
                    s.active = i;
                    s.notice.clear();
                    s.menu = "";
                    s.focus.focus(w, cx);
                    cx.notify()
                }),
            ));
        }
        bar = bar.child(tabs);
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
                "new",
                Icon::Plus,
                l("new"),
                cx.listener(|s, _, _, cx| s.options("new", cx)),
            ))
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
            ))
            .child(icon(
                "close",
                Icon::Close,
                l("close"),
                cx.listener(|s, _, _, cx| s.options("close", cx)),
            ));
        let menu = self.menu(cx);
        let fs = theme::scaled_px(self.layout.font as f32);
        let line = fs * 1.4;
        let area = self.area.clone();
        let measure = gpui::canvas(
            move |b, _, _| {
                area.set((
                    (f32::from(b.size.width) / f32::from(fs * 0.56))
                        .floor()
                        .clamp(8., 320.) as u16,
                    (f32::from(b.size.height) / f32::from(line))
                        .floor()
                        .clamp(2., 100.) as u16,
                ));
            },
            |_, _, _, _| {},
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
                cx.listener(|s, _, w, cx| {
                    s.menu = "";
                    s.focus.focus(w, cx);
                    cx.notify()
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
            body = body.children(rows(t.parser.screen(), line));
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
        let _ = w;
        div()
            .id("native-terminal")
            .track_focus(&self.focus)
            .key_context("NativeTerminal")
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::paper())
            .text_color(theme::text())
            .child(bar)
            .children(menu)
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
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safety() {
        for s in ["\x1b[200~", "ls\npwd", "\t", "\r"] {
            assert!(!safe_paste(s))
        }
        assert!(safe_paste("dir a"));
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
