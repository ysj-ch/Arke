//! In-place result and history pages reuse the current explorer tab.
use super::*;
use crate::{
    assets::Icon,
    native_ui::{button, icon},
};
use arke_native::{history, tools};
use gpui::{ClipboardItem, FocusHandle, WeakEntity};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::path::Path;
#[derive(Clone, Copy, PartialEq, Eq)]
enum SheetKind {
    Tools,
    Commands,
    Files,
    Preview,
    Disk,
    Projects,
    Sync,
    RemoteEdit,
}
impl SheetKind {
    fn from_key(key: &str) -> Self {
        match key {
            "tools" => Self::Tools,
            "commands" => Self::Commands,
            "files" => Self::Files,
            "preview" => Self::Preview,
            "disk" => Self::Disk,
            "projects" => Self::Projects,
            "sync" | "apply" => Self::Sync,
            "edit" => Self::RemoteEdit,
            _ => Self::Tools,
        }
    }
}
pub(crate) struct Sheet {
    kind: SheetKind,
    edit: Option<EditCopy>,
    owner: WeakEntity<Workspace>,
    view: Entity<Explorer>,
    title: String,
    body: String,
    disk: Option<tools::DiskReport>,
    records: Vec<history::Record>,
    source: PathBuf,
    peer: Option<PathBuf>,
    focus: FocusHandle,
    stop: Arc<AtomicBool>,
    ready: bool,
    approved: Option<std::collections::HashSet<PathBuf>>,
}
impl Drop for Sheet {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Workspace {
    pub(super) fn native_action(
        &mut self,
        key: &str,
        view: &Entity<Explorer>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = view.read(cx).current_path().map(std::path::Path::to_owned) else {
            return;
        };
        let (items, query) = view.read(cx).panel_selection();
        let peer = view.read(cx).panel_peer().map(std::path::Path::to_owned);
        let remote_edit = if key == "edit" {
            items
                .first()
                .and_then(|p| RemoteUrl::from_path(p))
                .filter(|u| u.scheme == Scheme::Sftp && arke_native::enabled("remote", true))
        } else {
            None
        };
        if key == "sync" {
            if !arke_native::enabled("sync", false) {
                view.read(cx).panel_notice(&l("disabled"));
                return;
            }
            let (left_path, right_path, left_view, right_view) = if items.len() == 2 {
                (items[0].clone(), items[1].clone(), view.clone(), None)
            } else {
                let Some(peer) = peer else {
                    view.read(cx).panel_notice(&l("two_dirs"));
                    return;
                };
                let tab = &self.tabs[self.active];
                if tab.is_split() {
                    if tab.compare.is_none() {
                        self.toggle_compare(self.active, cx);
                    }
                    let tab = &self.tabs[self.active];
                    let lv = tab.panes[0].view.clone();
                    let rv = tab.panes[1].view.clone();
                    let lp = lv.read(cx).current_path().map(Path::to_owned).unwrap_or_else(|| path.clone());
                    let rp = rv.read(cx).current_path().map(Path::to_owned).unwrap_or(peer);
                    (lp, rp, lv, Some(rv))
                } else {
                    (path.clone(), peer, view.clone(), None)
                }
            };
            if (RemoteUrl::from_path(&left_path).is_some()
                || RemoteUrl::from_path(&right_path).is_some())
                && !arke_core::network_policy::active().is_some_and(|p| p.remote_panel)
            {
                view.read(cx).panel_notice(&l("disabled"));
                return;
            }
            self.dock.view = None;
            let owner = cx.weak_entity();
            let hub = self.services.remotes.clone();
            self.dock.sync = Some(cx.new(|cx| {
                super::sync::SyncPanel::new(owner, hub, left_view, right_view, left_path, right_path, cx)
            }));
            cx.notify();
            return;
        }
        if RemoteUrl::from_path(&path).is_some() && remote_edit.is_none() {
            if matches!(key, "commands" | "search") {
                self.panel_action("terminal", view, w, cx)
            }
            return;
        }
        if remote_edit.is_none() && key != "tools" && !arke_native::enabled(key, false) {
            view.read(cx).panel_notice(&l("disabled"));
            return;
        }
        if key == "search" {
            self.dock.view = None;
            view.update(cx, |v, cx| v.quick_query(path, query, w, cx));
            cx.notify();
            return;
        }
        let source = path.clone();
        let to = None;
        let owner = cx.weak_entity();
        let view = view.clone();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        self.dock.origin = Some(view.entity_id());
        self.dock.cwd = Some(path);
        let key = key.to_owned();
        let kind = if remote_edit.is_some() {
            SheetKind::RemoteEdit
        } else {
            SheetKind::from_key(&key)
        };
        self.dock.view = Some(cx.new(|cx| {
            let mut sheet = Sheet {
                kind,
                edit: None,
                owner,
                view,
                title: l(&key),
                body: l("loading"),
                disk: None,
                source,
                peer: to,
                focus,
                stop: Arc::new(AtomicBool::new(false)),
                records: vec![],
                ready: false,
                approved: None,
            };
            if let Some(url) = remote_edit {
                sheet.remote_edit(url, self.services.remotes.clone(), cx)
            } else if kind == SheetKind::Tools {
                sheet.body = l("tools")
            } else {
                sheet.load(key, items, cx)
            }
            sheet
        }));
        cx.notify()
    }
}
impl Sheet {
    fn load(&mut self, key: String, items: Vec<PathBuf>, cx: &mut Context<Self>) {
        let dir = self.source.clone();
        let to = self.peer.clone();
        let stop = self.stop.clone();
        let approved = self.approved.take();
        self.ready = false;
        self.body = l("loading");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (out, rows, preview, disk_report) = cx
                .background_executor()
                .spawn(async move {
                    let mut records = vec![];
                    let mut preview = None;
                    let mut disk_report = None;
                    let r = (|| {
                        Ok::<_, String>(match key.as_str() {
                            "commands" => {
                                records =
                                    history::change(&dir, "", "list").map_err(|e| e.to_string())?;
                                String::new()
                            }
                            "files" => {
                                let mut lines = vec![];
                                for p in items {
                                    let sum =
                                        tools::checksum(&p, &stop).map_err(|e| e.to_string())?;
                                    lines.push(format!("{}\n{}", p.display(), sum))
                                }
                                lines.join("\n\n")
                            }
                            "preview" => {
                                if let Some(p) = items.first() {
                                    tools::preview(p).map_err(|e| e.to_string())?
                                } else {
                                    String::new()
                                }
                            }
                            "disk" => {
                                let report =
                                    tools::disk_report(&dir, &stop).map_err(|e| e.to_string())?;
                                let mut lines = vec![format!(
                                    "{} files · {} B{}",
                                    report.files,
                                    report.total_bytes,
                                    if report.truncated {
                                        " (truncated at 100000 files)"
                                    } else {
                                        ""
                                    }
                                )];
                                for (bytes, p) in &report.largest {
                                    lines.push(format!("{bytes:>14}    {}", p.display()));
                                }
                                disk_report = Some(report);
                                lines.join("\n")
                            }
                            "projects" => tools::project(&dir, &stop).map_err(|e| e.to_string())?,
                            "apply" | "sync" => {
                                let apply = key == "apply";
                                let (report, seen) = tools::sync(
                                    &dir,
                                    to.as_deref().ok_or("No peer")?,
                                    if apply {
                                        Some(approved.as_ref().ok_or("Refresh preview")?)
                                    } else {
                                        None
                                    },
                                    &stop,
                                )
                                .map_err(|e| e.to_string())?;
                                if !apply && !seen.is_empty() {
                                    preview = Some(seen)
                                }
                                report
                            }
                            _ => String::new(),
                        })
                    })();
                    (r, records, preview, disk_report)
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                s.ready = out.is_ok() && preview.is_some();
                s.approved = preview;
                s.disk = disk_report;
                s.body = out.unwrap_or_else(|err| err);
                if s.body.is_empty() {
                    s.body = l("empty")
                }
                s.records = rows;
                cx.notify()
            });
        })
        .detach()
    }
    fn return_to_files(&self, cmd: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |s, cx| {
            s.dock.view = None;
            if let Some(cmd) = cmd {
                self.view.update(cx, |v, cx| v.fill_command(cmd, w, cx))
            } else {
                self.view.read(cx).focus_handle(cx).focus(w, cx)
            }
            cx.notify()
        });
    }
}
impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .h(theme::h_ctx())
            .child(icon(
                "return",
                Icon::ArrowLeft,
                l("back"),
                cx.listener(|s, _, w, cx| s.return_to_files(None, w, cx)),
            ))
            .child(theme::type_card_heading(div().child(self.title.clone())))
            .child(theme::type_caption(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(self.source.display().to_string()),
            ))
            .child(icon(
                "copy",
                Icon::Copy,
                l("copy"),
                cx.listener(|s, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(s.body.clone()))
                }),
            ));
        if self.edit.is_some() {
            bar = bar.child(button(
                "publish",
                l("publish"),
                true,
                cx.listener(|s, _, _, cx| s.publish(cx)),
            ))
        }
        if self.ready {
            bar = bar.child(button(
                "confirm",
                l("copy_missing"),
                true,
                cx.listener(|s, _, _, cx| s.load("apply".into(), vec![], cx)),
            ))
        }
        let mut list = div()
            .id("file-report")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .overflow_x_scroll();
        if self.kind == SheetKind::Tools {
            let mut options = div().flex().flex_col().items_start().gap(theme::s_8());
            for key in [
                "terminal", "commands", "search", "files", "preview", "projects", "disk", "sync",
            ] {
                if key != "terminal" && !arke_native::enabled(key, false) {
                    continue;
                }
                options = options.child(button(
                    key,
                    l(key),
                    false,
                    cx.listener(move |s, _, w, cx| {
                        let _ = s.owner.update(cx, |owner, cx| {
                            owner.dock.view = None;
                            s.view.read(cx).focus_handle(cx).focus(w, cx);
                            owner.panel_action(key, &s.view, w, cx);
                            cx.notify();
                        });
                    }),
                ));
            }
            list = list.child(options)
        } else if let Some(report) = &self.disk {
            let total = report.total_bytes.max(1) as f64;
            let fmt = |b: u64| {
                const KB: f64 = 1024.;
                const MB: f64 = KB * 1024.;
                const GB: f64 = MB * 1024.;
                let v = b as f64;
                if v >= GB {
                    format!("{:.2} GiB", v / GB)
                } else if v >= MB {
                    format!("{:.1} MiB", v / MB)
                } else if v >= KB {
                    format!("{:.1} KiB", v / KB)
                } else {
                    format!("{b} B")
                }
            };
            list = list.child(theme::type_caption(
                div().pb(theme::s_8()).text_color(theme::text_muted()).child(format!(
                    "{} {}  ·  {}{}",
                    report.files,
                    l("disk_files"),
                    fmt(report.total_bytes),
                    if report.truncated {
                        format!("  {}", l("disk_truncated"))
                    } else {
                        String::new()
                    }
                )),
            ));
            list = list.child(theme::type_card_heading(div().py(theme::s_4()).child(l("disk_folders"))));
            for (i, (bytes, path)) in report.folders.iter().enumerate() {
                let pct = (*bytes as f64 / total).clamp(0., 1.);
                let target = path.clone();
                let name = path
                    .strip_prefix(&self.source)
                    .ok()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| l("disk_root_files"));
                list = list.child(
                    div()
                        .id(("disk-dir", i))
                        .relative()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .h(px(26.))
                        .px(theme::s_8())
                        .rounded(theme::r_row())
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::wash()))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let dest = target.clone();
                            let _ = s.owner.update(cx, |ws, cx| {
                                ws.dock.view = None;
                                s.view.update(cx, |v, cx| {
                                    v.navigate(dest, arke_core::NavKind::New, cx);
                                });
                                s.view.read(cx).focus_handle(cx).focus(w, cx);
                                cx.notify();
                            });
                        }))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(gpui::relative(pct as f32))
                                .rounded(theme::r_row())
                                .bg(theme::signal().opacity(0.16)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .child(theme::type_caption(
                            div().w(px(84.)).text_color(theme::text_muted()).child(fmt(*bytes)),
                        ))
                        .child(theme::type_caption(
                            div()
                                .w(px(48.))
                                .text_color(theme::text_muted())
                                .child(format!("{:.1}%", pct * 100.)),
                        )),
                );
            }
            list = list.child(theme::type_card_heading(div().pt(theme::s_12()).pb(theme::s_4()).child(l("disk_largest"))));
            for (i, (bytes, path)) in report.largest.iter().enumerate() {
                let pct = (*bytes as f64 / total).clamp(0., 1.);
                let parent = path.parent().map(Path::to_owned);
                let label = path
                    .strip_prefix(&self.source)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| path.display().to_string());
                list = list.child(
                    div()
                        .id(("disk-file", i))
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .h(px(24.))
                        .px(theme::s_8())
                        .rounded(theme::r_row())
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::wash()))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(dest) = parent.clone() {
                                let _ = s.owner.update(cx, |ws, cx| {
                                    ws.dock.view = None;
                                    s.view.update(cx, |v, cx| {
                                        v.navigate(dest, arke_core::NavKind::New, cx);
                                    });
                                    s.view.read(cx).focus_handle(cx).focus(w, cx);
                                    cx.notify();
                                });
                            }
                        }))
                        .child(theme::type_dense(div().flex_1().min_w_0().truncate().child(label)))
                        .child(theme::type_caption(
                            div().w(px(84.)).text_color(theme::text_muted()).child(fmt(*bytes)),
                        ))
                        .child(theme::type_caption(
                            div()
                                .w(px(48.))
                                .text_color(theme::text_muted())
                                .child(format!("{:.1}%", pct * 100.)),
                        )),
                );
            }
        } else if self.records.is_empty() {
            list = list.child(theme::type_mono(
                div().child(self.body.chars().take(120000).collect::<String>()),
            ));
        } else {
            for (idx, r) in self.records.iter().enumerate().take(500) {
                let cmd = r.text.clone();
                let pin = cmd.clone();
                let remove = cmd.clone();
                let row = div()
                    .flex()
                    .items_center()
                    .rounded(theme::r_row())
                    .hover(|d| d.bg(theme::wash()))
                    .child(button(
                        ("pin", idx),
                        if r.pin { "★" } else { "☆" },
                        r.pin,
                        cx.listener(move |s, _, _, cx| {
                            s.update_history(pin.clone(), "pin", cx);
                        }),
                    ))
                    .child(
                        div()
                            .id(("record", idx))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .truncate()
                            .child(cmd.clone())
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.return_to_files(Some(cmd.clone()), w, cx)
                            })),
                    )
                    .child(button(
                        ("delete", idx),
                        l("remove"),
                        false,
                        cx.listener(move |s, _, _, cx| {
                            s.update_history(remove.clone(), "remove", cx);
                        }),
                    ));
                list = list.child(row);
            }
        }
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    s.return_to_files(None, w, cx);
                    cx.stop_propagation()
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::paper())
            .rounded(theme::r_paper())
            .text_color(theme::text())
            .px(theme::s_12())
            .gap(theme::s_8())
            .child(bar)
            .child(list)
    }
}

struct EditCopy {
    file: arke_native::tools::Draft,
    url: RemoteUrl,
    prior: arke_remote::Revision,
}
impl Sheet {
    fn update_history(&mut self, cmd: String, action: &'static str, cx: &mut Context<Self>) {
        let dir = self.source.clone();
        cx.spawn(async move |me, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { history::change(&dir, &cmd, action) })
                .await;
            if let Ok(list) = result {
                let _ = me.update(cx, |s, cx| {
                    s.records = list;
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn remote_edit(
        &mut self,
        url: RemoteUrl,
        hub: Arc<arke_remote::Remotes>,
        cx: &mut Context<Self>,
    ) {
        self.title = l("edit");
        cx.spawn(async move |me, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !arke_native::enabled("remote", true) {
                        return Err(l("disabled"));
                    }
                    let prior = hub.text_revision(&url).map_err(|e| e.to_string())?;
                    let name = url.path.rsplit('/').next().unwrap_or("edit.txt");
                    let file = arke_native::tools::Draft::new_for(name, prior.contents())
                        .map_err(|e| e.to_string())?;
                    Ok(EditCopy { file, url, prior })
                })
                .await;
            let _ = me.update(cx, |s, cx| {
                match result {
                    Ok(copy) => {
                        s.body = format!(
                            "{}\n\n{}\n\n{}",
                            copy.url.to_path().display(),
                            l("edit_hint"),
                            copy.file.path().display()
                        );
                        if let Err(e) = copy.file.open() {
                            s.body.push_str(&format!("\n{e}"))
                        }
                        s.edit = Some(copy);
                    }
                    Err(e) => s.body = e,
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn publish(&mut self, cx: &mut Context<Self>) {
        if let Some(copy) = self.edit.take() {
            let Some(hub) = self
                .owner
                .upgrade()
                .map(|s| s.read(cx).services.remotes.clone())
            else {
                return;
            };
            self.body = l("loading");
            cx.notify();
            cx.spawn(async move |me, cx| {
                let (result, copy) = cx
                    .background_executor()
                    .spawn(async move {
                        let r = (|| {
                            if !arke_native::enabled("remote", true) {
                                return Err(l("disabled"));
                            }
                            let data = copy.file.read().map_err(|e| e.to_string())?;
                            if data == copy.prior.contents() {
                                return Err(l("no_change"));
                            }
                            hub.save_revision(&copy.url, &copy.prior, &data)
                                .map_err(|e| e.to_string())
                        })();
                        (r, copy)
                    })
                    .await;
                let _ = me.update(cx, |s, cx| {
                    match result {
                        Ok(()) => s.body = l("done"),
                        Err(err) => {
                            s.body = format!(
                                "{}\n{}\n{}",
                                l("conflict"),
                                err,
                                copy.file.path().display()
                            );
                            s.edit = Some(copy)
                        }
                    }
                    cx.notify()
                });
            })
            .detach()
        }
    }
}
