//! The file area and terminal use a single GPUI tree. Only the explicit
//! detached layout creates a window, retaining the same live session entity.
use super::{Workspace, sidebar::SidebarAction};
use crate::splitter::{DragEnd, Splitter};
use crate::{explorer::Explorer, native_ui::l, theme};
use arke_core::remote::{RemoteUrl, Scheme};
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, Focusable, MouseDownEvent,
    MouseMoveEvent, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, div,
    prelude::*, px, size,
};
use std::path::PathBuf;
mod console;
use console::Console;
mod actions;
mod sync;
const DEFAULT_BOTTOM: i32 = 326;
const DEFAULT_RIGHT: i32 = 526;
#[derive(Default)]
pub(super) struct Dock {
    console: Option<Entity<Console>>,
    float: Option<WindowHandle<Console>>,
    shown: bool,
    pub(super) mode: String,
    bottom: i32,
    right: i32,
    cwd: Option<PathBuf>,
    context_pending: std::cell::Cell<bool>,
    pub(super) toolbox_open: bool,
    pub(super) view: Option<Entity<actions::Sheet>>,
    pub(super) sync: Option<Entity<sync::SyncPanel>>,
    origin: Option<gpui::EntityId>,
}
impl Workspace {
    pub(super) fn release_console(&mut self, cx: &mut App) {
        if let Some(handle) = self.dock.float.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |console, w, _| {
                    console.tabs.clear();
                    w.remove_window()
                });
            });
        }
    }
    pub(super) fn panel_action(
        &mut self,
        kind: &str,
        view: &Entity<Explorer>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(policy) = arke_core::network_policy::active().filter(|p| p.tools) else {
            return;
        };
        if kind == "tools" {
            self.dock.toolbox_open = !self.dock.toolbox_open;
            cx.notify();
            return;
        }
        self.dock.toolbox_open = false;
        if kind == "toggle" && self.dock.shown {
            self.fold_terminal(w, cx);
            return;
        }
        let dir = view.read(cx).current_path().map(std::path::Path::to_owned);
        let url = dir.as_deref().and_then(RemoteUrl::from_path);
        if kind == "remote" && url.as_ref().is_none_or(|u| u.scheme != Scheme::Sftp) {
            if policy.remote_panel {
                self.run_sidebar_action(SidebarAction::MapDrive, w, cx)
            }
            return;
        }
        if !matches!(kind, "toggle" | "terminal" | "remote") {
            self.native_action(kind, view, w, cx);
            return;
        }
        let reopen = kind == "toggle"
            && self
                .dock
                .console
                .as_ref()
                .is_some_and(|c| !c.read(cx).tabs.is_empty());
        if !reopen {
            let ok = if let Some(u) = &url {
                u.scheme == Scheme::Sftp
                    && policy.remote_panel
                    && arke_native::enabled("remote", true)
            } else {
                arke_native::enabled("commands", true) || arke_native::enabled("serial", false)
            };
            if !ok {
                view.read(cx).panel_notice(&l("disabled"));
                return;
            }
        }
        let dir = dir
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        if self.dock.console.is_none() {
            let owner = cx.weak_entity();
            let hub = self.services.remotes.clone();
            let c = cx.new(|cx| Console::new(owner, w.window_handle(), hub, dir.clone(), cx));
            let layout = c.read(cx).layout.clone();
            self.dock.mode = layout.mode;
            self.dock.bottom = layout.bottom;
            self.dock.right = layout.right;
            self.dock.console = Some(c)
        }
        let c = self.dock.console.clone().unwrap();
        self.dock.cwd = Some(dir.clone());
        c.update(cx, |c, cx| {
            c.dir = dir;
            if !reopen {
                c.open_current(cx)
            }
        });
        self.place_terminal(&self.dock.mode.clone(), w, cx);
    }
    fn fold_terminal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dock.shown = false;
        if let Some(c) = &self.dock.console {
            c.update(cx, |s, _| s.clear_transient());
        }
        if let Some(handle) = self.dock.float.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, win, _| win.remove_window());
            });
        }
        self.active_view().read(cx).focus_handle(cx).focus(w, cx);
        cx.notify();
    }
    fn place_terminal(&mut self, mode: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.dock.console.clone() else {
            return;
        };
        self.dock.shown = true;
        if mode != "float"
            && let Some(handle) = self.dock.float.take()
        {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, win, _| win.remove_window());
            });
        }
        self.dock.mode = mode.to_owned();
        if mode == "float" {
            self.focus_handle(cx).focus(w, cx);
            if let Some(h) = self.dock.float
                && h.update(cx, |s, w, cx| {
                    w.activate_window();
                    s.focus.focus(w, cx)
                })
                .is_ok()
            {
                return;
            }
            let pref = c.read(cx).layout.clone();
            let bounds = Bounds::centered(
                None,
                size(px(pref.width as f32), px(pref.height as f32)),
                cx,
            );
            let weak = cx.weak_entity();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(format!("Arke · {}", l("terminal")).into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(size(px(380.), px(180.))),
                    ..Default::default()
                },
                move |w, cx| {
                    let owner = weak.clone();
                    w.on_window_should_close(cx, move |w, cx| {
                        let sz = w.viewport_size();
                        let _ = owner.update(cx, |s, cx| {
                            s.dock.float = None;
                            s.dock.shown = false;
                            if let Some(c) = s.dock.console.as_ref() {
                                c.update(cx, |c, _| {
                                    c.layout.width = f32::from(sz.width) as i32;
                                    c.layout.height = f32::from(sz.height) as i32;
                                    if !cfg!(test) {
                                        let _ = c.layout.save();
                                    }
                                });
                            }
                            cx.notify();
                        });
                        true
                    });
                    c.read(cx).focus.clone().focus(w, cx);
                    c
                },
            );
            if let Ok(h) = opened {
                self.dock.float = Some(h)
            } else {
                self.dock.mode = "bottom".into()
            }
        }
        if let Some(c) = self.dock.console.as_ref() {
            let mode = self.dock.mode.clone();
            if self.dock.bottom == 0 {
                self.dock.bottom = c.read(cx).layout.bottom;
            }
            if self.dock.right == 0 {
                self.dock.right = c.read(cx).layout.right;
            }
            let bottom = self.dock.bottom;
            let right = self.dock.right;
            c.update(cx, |c, cx| {
                c.layout.bottom = bottom;
                c.layout.right = right;
                c.layout.mode.clone_from(&mode);
                if !cfg!(test) {
                    let _ = c.layout.save();
                }
                if mode != "float" {
                    c.focus.focus(w, cx)
                }
                cx.notify()
            });
        }
        cx.notify()
    }
    pub(super) fn set_dock_size(
        &mut self,
        mode: &str,
        value: i32,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        if mode == "right" {
            self.dock.right = value.clamp(300, 1900);
        } else {
            self.dock.bottom = value.clamp(180, 1600);
        }
        if let Some(c) = self.dock.console.as_ref() {
            let bottom = self.dock.bottom;
            let right = self.dock.right;
            c.update(cx, |c, _| {
                c.layout.bottom = bottom;
                c.layout.right = right;
                if save && !cfg!(test) {
                    let _ = c.layout.save();
                }
            });
        }
        cx.notify();
    }
    fn drag_dock_edge(
        &mut self,
        pos: gpui::Point<gpui::Pixels>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dividers.dock {
            return;
        }
        let (start, from) = self.dividers.dock_from;
        if self.dock.mode == "right" {
            let available =
                f32::from((self.last_viewport_width - theme::sidebar_width()).max(px(0.)));
            let max_w = (available * 0.72).max(300.) as i32;
            let delta = (start - f32::from(pos.x)).round() as i32;
            self.dock.right = (from + delta).clamp(300, max_w.min(1900));
        } else {
            let max_h = (f32::from(w.viewport_size().height) * 0.75).max(180.) as i32;
            let delta = (start - f32::from(pos.y)).round() as i32;
            self.dock.bottom = (from + delta).clamp(180, max_h.min(1600));
        }
        if let Some(c) = self.dock.console.as_ref() {
            let bottom = self.dock.bottom;
            let right = self.dock.right;
            c.update(cx, |c, cx| {
                c.layout.bottom = bottom;
                c.layout.right = right;
                c.sync_pty_size();
                cx.notify();
            });
        }
        cx.notify();
    }
    fn finish_dock_drag(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.dividers.dock) {
            return;
        }
        if let Some(c) = self.dock.console.as_ref() {
            let bottom = self.dock.bottom;
            let right = self.dock.right;
            c.update(cx, |c, _| {
                c.layout.bottom = bottom;
                c.layout.right = right;
                c.sync_pty_size();
                if !cfg!(test) {
                    let _ = c.layout.save();
                }
            });
        }
        cx.notify();
    }
    /// Defers `panel_context` out of `render()` only when the active folder/view/page changed.
    pub(super) fn schedule_panel_context(&self, cx: &mut Context<Self>) {
        if self.dock.context_pending.get()
            || (self.dock.console.is_none() && self.dock.view.is_none())
        {
            return;
        }
        let view = self.active_view();
        let dir = view.read(cx).current_path().map(std::path::Path::to_owned);
        if self
            .dock
            .sync
            .as_ref()
            .is_some_and(|p| !p.read(cx).belongs_to(self, cx))
        {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |ws, cx| {
                    if ws
                        .dock
                        .sync
                        .as_ref()
                        .is_some_and(|p| !p.read(cx).belongs_to(ws, cx))
                    {
                        ws.dock.sync = None;
                        cx.notify();
                    }
                });
            });
        }
        let sheet_stale = self.dock.view.is_some()
            && (self.dock.origin != Some(view.entity_id())
                || self.page_shown()
                || self.dock.cwd != dir);
        if self.dock.cwd != dir || sheet_stale {
            self.dock.context_pending.set(true);
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |ws, cx| {
                    ws.dock.context_pending.set(false);
                    ws.panel_context(cx);
                });
            });
        }
    }
    pub(super) fn panel_context(&mut self, cx: &mut Context<Self>) {
        let dir = self
            .active_view()
            .read(cx)
            .current_path()
            .map(std::path::Path::to_owned);
        if self.dock.view.is_some()
            && (self.dock.origin != Some(self.active_view().entity_id())
                || self.page_shown()
                || self.dock.cwd != dir)
        {
            self.dock.view = None;
        }
        if self.dock.cwd != dir {
            self.dock.cwd = dir.clone();
            if let (Some(c), Some(dir)) = (&self.dock.console, dir) {
                let shown = self.dock.shown;
                c.update(cx, |c, cx| {
                    c.folder_changed(dir, shown, cx);
                    cx.notify()
                });
            }
        }
    }
    pub(super) fn panel_width(&self) -> gpui::Pixels {
        if !self.dock.shown || self.dock.mode != "right" {
            return px(0.);
        }
        let available = (self.last_viewport_width - theme::sidebar_width()).max(px(0.));
        let raw = if self.dock.right > 0 {
            self.dock.right
        } else {
            DEFAULT_RIGHT
        };
        px(raw.max(300) as f32).min((available * 0.72).max(px(300.)))
    }
    /// Do not send a local command to a different working directory, an interactive child,
    /// a serial port or a remote login. Fall back to an editable address bar.
    pub(super) fn send_to_terminal(
        &mut self,
        dir: &std::path::Path,
        cmd: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = self.active_view().clone();
        if v.read(cx).current_path() != Some(dir) {
            return;
        }
        let accepted = self
            .dock
            .console
            .clone()
            .is_some_and(|c| c.update(cx, |c, cx| c.fill_command(dir, &cmd, cx)));
        if accepted {
            self.place_terminal(&self.dock.mode.clone(), w, cx);
        } else {
            v.update(cx, |v, cx| v.fill_command(cmd, w, cx));
        }
        cx.notify()
    }
    fn toolbox_menu(&self, w: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.dock.toolbox_open || self.page_shown() {
            return None;
        }
        let policy = arke_core::network_policy::active().filter(|p| p.tools)?;
        let view = self.active_view().clone();
        let path = view
            .read(cx)
            .current_path()
            .map(std::path::Path::to_owned)?;
        let on_remote = RemoteUrl::from_path(&path).is_some();
        let (items, _) = view.read(cx).panel_selection();
        let has_file = !items.is_empty() && items.iter().any(|p| p.is_file());
        let is_split = self.tabs.get(self.active).is_some_and(super::Tab::is_split);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut push_row =
            |id: &'static str, icon_kind: crate::assets::Icon, label: String, key: &'static str| {
                let v = view.clone();
                rows.push(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .h(px(28.))
                        .px(theme::s_8())
                        .rounded(theme::r_row())
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::wash()))
                        .on_click(cx.listener(move |ws, _, w, cx| {
                            ws.dock.toolbox_open = false;
                            ws.panel_action(key, &v, w, cx);
                            cx.notify();
                        }))
                        .child(
                            gpui::svg()
                                .path(icon_kind.path())
                                .size(px(14.))
                                .text_color(theme::text_muted()),
                        )
                        .child(theme::type_dense(div().flex_1().child(label)))
                        .into_any_element(),
                );
            };
        if !on_remote && has_file && arke_native::enabled("files", false) {
            push_row(
                "tb-files",
                crate::assets::Icon::Check,
                rust_i18n::t!("dock.files").into_owned(),
                "files",
            );
        }
        if !on_remote && has_file && arke_native::enabled("preview", false) {
            push_row(
                "tb-preview",
                crate::assets::Icon::Preview,
                rust_i18n::t!("dock.preview").into_owned(),
                "preview",
            );
        }
        if !on_remote
            && arke_native::enabled("projects", false)
            && arke_native::tools::has_project_marker(&path)
        {
            push_row(
                "tb-proj",
                crate::assets::Icon::Workspaces,
                rust_i18n::t!("dock.projects").into_owned(),
                "projects",
            );
        }
        if is_split && arke_native::enabled("sync", false) && (!on_remote || policy.remote_panel) {
            push_row(
                "tb-sync",
                crate::assets::Icon::Compare,
                l("dual_sync"),
                "sync",
            );
        }
        if !on_remote && arke_native::enabled("disk", false) {
            push_row(
                "tb-disk",
                crate::assets::Icon::Drive,
                rust_i18n::t!("dock.disk").into_owned(),
                "disk",
            );
        }
        if !on_remote && arke_native::enabled("commands", false) {
            push_row(
                "tb-cmds",
                crate::assets::Icon::Terminal,
                l("commands"),
                "commands",
            );
        }
        if rows.is_empty() {
            return None;
        }
        let _ = w;
        Some(
            div()
                .id("toolbox-popover")
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .absolute()
                .top(px(46.))
                .right(px(96.))
                .min_w(px(210.))
                .bg(theme::surface())
                .border_1()
                .border_color(theme::line())
                .rounded(theme::r_paper())
                .shadow(theme::elev_menu())
                .p(theme::s_4())
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element(),
        )
    }
    fn status_tool_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let policy = arke_core::network_policy::active().filter(|p| p.tools)?;
        let count = self
            .dock
            .console
            .as_ref()
            .map_or(0, |c| c.read(cx).tab_count());
        let label = if count > 0 {
            format!("{} · {count}", l("term_bar"))
        } else {
            l("term_bar")
        };
        let active = self.dock.shown;
        let usage = if policy.resources {
            arke_native::tools::usage()
        } else {
            String::new()
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(26.))
                .w_full()
                .px(theme::s_8())
                .gap(theme::s_8())
                .bg(theme::surface())
                .border_t_1()
                .border_color(theme::line())
                .child(
                    div()
                        .id("bottom-term-toggle")
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .h(px(20.))
                        .px(theme::s_8())
                        .rounded(theme::r_row())
                        .cursor_pointer()
                        .bg(if active {
                            theme::wash()
                        } else {
                            gpui::transparent_black().into()
                        })
                        .hover(|d| d.bg(theme::wash()))
                        .on_click(cx.listener(|ws, _, w, cx| {
                            let v = ws.active_view().clone();
                            ws.panel_action("toggle", &v, w, cx);
                        }))
                        .child(
                            gpui::svg()
                                .path(crate::assets::Icon::Terminal.path())
                                .size(px(12.))
                                .text_color(if active {
                                    theme::signal()
                                } else {
                                    theme::text_muted()
                                }),
                        )
                        .child(theme::type_caption(
                            div()
                                .text_color(if active {
                                    theme::text()
                                } else {
                                    theme::text_muted()
                                })
                                .child(label),
                        )),
                )
                .child(div().flex_1())
                .when(!usage.is_empty(), |d| {
                    d.child(theme::type_caption(
                        div().text_color(theme::text_subtle()).child(usage),
                    ))
                })
                .into_any_element(),
        )
    }
    pub(super) fn panel_wrap(
        &self,
        content: AnyElement,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toolbox = self.toolbox_menu(w, cx);
        let bottom_bar = self.status_tool_bar(cx);
        let content =
            if let Some(sync_panel) = self.dock.sync.clone().filter(|_| !self.page_shown()) {
                let h = px(290.).min((w.viewport_size().height * 0.45).max(px(180.)));
                div()
                    .flex()
                    .flex_col()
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
                    .child(
                        div()
                            .flex_none()
                            .h(h)
                            .w_full()
                            .min_h_0()
                            .overflow_hidden()
                            .child(sync_panel),
                    )
                    .into_any_element()
            } else {
                content
            };
        let main = if let Some(c) = self
            .dock
            .console
            .clone()
            .filter(|_| self.dock.shown && self.dock.mode != "float" && !self.page_shown())
        {
            let side = self.dock.mode == "right";
            let raw_bottom = if self.dock.bottom > 0 {
                self.dock.bottom
            } else {
                c.read(cx).layout.bottom
            };
            let height =
                px(raw_bottom.max(180) as f32).min((w.viewport_size().height * 0.75).max(px(180.)));
            let (hit, line, cursor, reset_val) = if side {
                (
                    div().absolute().top_0().bottom_0().left(px(-4.)).w(px(8.)),
                    div().h_full().w(px(2.)).mx_auto(),
                    CursorStyle::ResizeColumn,
                    DEFAULT_RIGHT,
                )
            } else {
                (
                    div().absolute().left_0().right_0().top(px(-4.)).h(px(8.)),
                    div().w_full().h(px(2.)).my_auto(),
                    CursorStyle::ResizeRow,
                    DEFAULT_BOTTOM,
                )
            };
            let handle = Splitter::new("dock-edge", cursor)
                .dragging(self.dividers.dock)
                .on_start(cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.dividers.dock = true;
                    this.dividers.dock_from = if side {
                        (
                            f32::from(e.position.x),
                            this.dock.right.max(DEFAULT_RIGHT.min(300)),
                        )
                    } else {
                        (f32::from(e.position.y), this.dock.bottom.max(180))
                    };
                    cx.notify();
                }))
                .on_double_click(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    let mode = if side { "right" } else { "bottom" };
                    this.set_dock_size(mode, reset_val, true, cx);
                }))
                .on_drag(cx.listener(|this, e: &MouseMoveEvent, w, cx| {
                    this.drag_dock_edge(e.position, w, cx);
                }))
                .on_end(cx.listener(|this, _: &DragEnd, _, cx| this.finish_dock_drag(cx)))
                .render(hit, line);
            let mut pane = div()
                .relative()
                .flex_none()
                .min_w_0()
                .min_h_0()
                .bg(theme::paper())
                .border_color(theme::line())
                .child(div().size_full().overflow_hidden().child(c))
                .child(handle);
            pane = if side {
                pane.border_l_1().h_full().w(self.panel_width())
            } else {
                pane.border_t_1().h(height).w_full()
            };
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
                .child(pane)
                .into_any_element()
        } else {
            content
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(div().flex().flex_1().min_w_0().min_h_0().child(main))
            .children(bottom_bar)
            .children(toolbox)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn terminal_uses_existing_window_except_for_detached(cx: &mut gpui::TestAppContext) {
        let fs = arke_core::fake::FakeFs::new();
        fs.insert_many(r"C:\a", 2);
        let (ws, cx) = crate::tests::setup_workspace(cx, fs, r"C:\a");
        cx.run_until_parked();
        ws.update_in(cx, |s, w, cx| {
            let weak = cx.weak_entity();
            let hub = s.services.remotes.clone();
            let pane =
                cx.new(|cx| Console::new(weak, w.window_handle(), hub, PathBuf::from(r"C:\a"), cx));
            s.dock.console = Some(pane);
            s.place_terminal("bottom", w, cx)
        });
        cx.run_until_parked();
        let mut id = None;
        for kind in ["bottom", "right", "float", "bottom", "right", "bottom"] {
            ws.update_in(cx, |s, w, cx| {
                eprintln!("test layout {kind}");
                s.place_terminal(kind, w, cx);
                let pane = s.dock.console.as_ref().unwrap();
                assert_eq!(*id.get_or_insert(pane.entity_id()), pane.entity_id());
                assert_eq!(s.dock.float.is_some(), kind == "float");
                assert_eq!(s.dock.mode, kind);
                assert!(s.dock.shown);
                assert_eq!(s.panel_width() > px(0.), kind == "right");
            });
            cx.run_until_parked();
        }
        ws.update_in(cx, |s, w, cx| s.fold_terminal(w, cx));
        cx.run_until_parked();
        ws.update(cx, |s, _| {
            assert!(!s.dock.shown);
            assert!(s.dock.console.is_some())
        });
    }
}
