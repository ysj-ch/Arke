//! The file area and terminal use a single GPUI tree. Only the explicit
//! detached layout creates a window, retaining the same live session entity.
use super::{Workspace, sidebar::SidebarAction};
use crate::{explorer::Explorer, native_ui::l, theme};
use arke_core::remote::{RemoteUrl, Scheme};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use std::path::PathBuf;
mod console;
use console::Console;
mod actions;
#[derive(Default)]
pub(super) struct Dock {
    console: Option<Entity<Console>>,
    float: Option<WindowHandle<Console>>,
    shown: bool,
    mode: String,
    extent: i32,
    cwd: Option<PathBuf>,
    pub(super) view: Option<Entity<actions::Sheet>>,
    origin: Option<gpui::EntityId>,
}
impl Workspace {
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
            self.dock.mode = c.read(cx).layout.mode.clone();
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
            c.update(cx, |c, cx| {
                self.dock.extent = c.layout.right;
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
        px(self.dock.extent.max(300) as f32).min(available * 0.65)
    }
    pub(super) fn panel_wrap(
        &self,
        content: AnyElement,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(c) = self
            .dock
            .console
            .clone()
            .filter(|_| self.dock.shown && self.dock.mode != "float" && !self.page_shown())
        else {
            return content;
        };
        let side = self.dock.mode == "right";
        let pref = &c.read(cx).layout;
        let height = px(pref.bottom as f32).min(w.viewport_size().height * 0.68);
        let mut pane = div()
            .flex_none()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(theme::paper())
            .border_color(theme::line())
            .child(c);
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
