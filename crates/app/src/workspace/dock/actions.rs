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
pub(crate) struct Sheet {
    edit: Option<EditCopy>,
    owner: WeakEntity<Workspace>,
    view: Entity<Explorer>,
    title: String,
    body: String,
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
        let mut source = path.clone();
        let mut to = None;
        if key == "sync" {
            if items.len() == 2 {
                source = items[0].clone();
                to = Some(items[1].clone())
            } else {
                to = peer
            }
            if to.is_none() {
                view.read(cx).panel_notice(&l("two_dirs"));
                return;
            }
        }
        let owner = cx.weak_entity();
        let view = view.clone();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        self.dock.origin = Some(view.entity_id());
        self.dock.cwd = Some(path);
        let key = key.to_owned();
        self.dock.view = Some(cx.new(|cx| {
            let mut sheet = Sheet {
                edit: None,
                owner,
                view,
                title: l(&key),
                body: l("loading"),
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
            } else if key == "tools" {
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
            let (out, rows, preview) = cx
                .background_executor()
                .spawn(async move {
                    let mut records = vec![];
                    let mut preview = None;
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
                            "disk" => tools::disk(&dir, &stop).map_err(|e| e.to_string())?,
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
                    (r, records, preview)
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                s.ready = out.is_ok() && preview.is_some();
                s.approved = preview;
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
        if self.title == l("tools") {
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
                            if let Ok(list) = history::change(&s.source, &pin, "pin") {
                                s.records = list;
                                cx.notify()
                            }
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
                            if let Ok(list) = history::change(&s.source, &remove, "remove") {
                                s.records = list;
                                cx.notify()
                            }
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
                    let file = arke_native::tools::Draft::new(prior.contents())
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
