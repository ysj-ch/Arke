//! Native card-styled tool sheets for checksums, previews, disk usage, project status,
//! remote text editing, and per-folder command snippets.
use super::*;
use crate::{
    assets::Icon,
    native_ui::{button, icon},
    text_input::{InputEvent, TextInput},
};
use arke_native::{history, tools};
use gpui::{ClipboardItem, FocusHandle, Subscription, WeakEntity};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SheetKind {
    Commands,
    Files,
    Preview,
    Disk,
    Projects,
    RemoteEdit,
}

impl SheetKind {
    fn from_key(key: &str) -> Self {
        match key {
            "commands" => Self::Commands,
            "files" => Self::Files,
            "preview" => Self::Preview,
            "disk" => Self::Disk,
            "projects" => Self::Projects,
            "edit" => Self::RemoteEdit,
            _ => Self::Commands,
        }
    }
}

struct ChecksumCard {
    path: PathBuf,
    rows: Vec<(String, String)>,
}

pub(crate) struct Sheet {
    kind: SheetKind,
    edit: Option<EditCopy>,
    owner: WeakEntity<Workspace>,
    view: Entity<Explorer>,
    title: String,
    body: String,
    checksums: Vec<ChecksumCard>,
    disk: Option<tools::DiskReport>,
    records: Vec<history::Record>,
    cmd_input: Option<Entity<TextInput>>,
    hash_input: Option<Entity<TextInput>>,
    notice: String,
    _sub: Option<Subscription>,
    source: PathBuf,
    focus: FocusHandle,
    stop: Arc<AtomicBool>,
}

impl Drop for Sheet {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn parse_checksum_rows(raw: &str) -> Vec<(String, String)> {
    raw.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let (label, value) = trimmed.split_once(char::is_whitespace)?;
            let value = value.trim();
            if label.is_empty() || value.is_empty() {
                None
            } else {
                Some((label.to_owned(), value.to_owned()))
            }
        })
        .collect()
}

fn sheet_section() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .p(theme::s_12())
        .bg(theme::surface())
        .border_1()
        .border_color(theme::line())
        .rounded(theme::r_paper())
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
                    let lp = lv
                        .read(cx)
                        .current_path()
                        .map(Path::to_owned)
                        .unwrap_or_else(|| path.clone());
                    let rp = rv
                        .read(cx)
                        .current_path()
                        .map(Path::to_owned)
                        .unwrap_or(peer);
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
                super::sync::SyncPanel::new(
                    owner, hub, left_view, right_view, left_path, right_path, cx,
                )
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
        if remote_edit.is_none() && !arke_native::enabled(key, false) {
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
        let owner = cx.weak_entity();
        let view = view.clone();
        let focus = cx.focus_handle();
        let kind = if remote_edit.is_some() {
            SheetKind::RemoteEdit
        } else {
            SheetKind::from_key(key)
        };
        if kind != SheetKind::Commands && kind != SheetKind::Files {
            focus.focus(w, cx);
        }
        self.dock.origin = Some(view.entity_id());
        self.dock.cwd = Some(path);
        let key = key.to_owned();
        let hub = self.services.remotes.clone();
        self.dock.view = Some(cx.new(|cx| {
            let cmd_input = (kind == SheetKind::Commands)
                .then(|| cx.new(|cx| TextInput::new(l("cmd_placeholder"), cx)));
            let hash_input = (kind == SheetKind::Files)
                .then(|| cx.new(|cx| TextInput::new(l("hash_compare"), cx)));
            let sub = if let Some(input) = &cmd_input {
                Some(cx.subscribe(input, |s: &mut Sheet, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Changed) {
                        cx.notify();
                    }
                }))
            } else {
                hash_input.as_ref().map(|input| {
                    cx.subscribe(input, |_, _, e: &InputEvent, cx| {
                        if matches!(e, InputEvent::Changed | InputEvent::Confirm) {
                            cx.notify();
                        }
                    })
                })
            };
            let mut sheet = Sheet {
                kind,
                edit: None,
                owner,
                view,
                title: l(&key),
                body: l("loading"),
                checksums: Vec::new(),
                disk: None,
                source,
                focus,
                stop: Arc::new(AtomicBool::new(false)),
                records: vec![],
                cmd_input,
                hash_input,
                notice: String::new(),
                _sub: sub,
            };
            if let Some(url) = remote_edit {
                sheet.remote_edit(url, hub, cx);
            } else {
                sheet.load(key, items, cx);
            }
            sheet
        }));
        cx.notify()
    }
}

impl Sheet {
    fn load(&mut self, key: String, items: Vec<PathBuf>, cx: &mut Context<Self>) {
        let dir = self.source.clone();
        let stop = self.stop.clone();
        self.body = l("loading");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (out, rows, checksums, disk_report) = cx
                .background_executor()
                .spawn(async move {
                    let mut records = vec![];
                    let mut checksums = vec![];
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
                                    lines.push(format!("{}\n{}", p.display(), sum));
                                    checksums.push(ChecksumCard {
                                        path: p,
                                        rows: parse_checksum_rows(&sum),
                                    });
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
                                    "{} {} · {} B{}",
                                    report.files,
                                    l("disk_files"),
                                    report.total_bytes,
                                    if report.truncated {
                                        format!(" {}", l("disk_truncated"))
                                    } else {
                                        String::new()
                                    }
                                )];
                                for (bytes, p) in &report.largest {
                                    lines.push(format!("{bytes:>14}    {}", p.display()));
                                }
                                disk_report = Some(report);
                                lines.join("\n")
                            }
                            "projects" => tools::project(&dir, &stop).map_err(|e| e.to_string())?,
                            _ => String::new(),
                        })
                    })();
                    (r, records, checksums, disk_report)
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                s.checksums = checksums;
                s.disk = disk_report;
                s.body = out.unwrap_or_else(|err| err);
                if s.body.is_empty() && s.kind != SheetKind::Commands {
                    s.body = if s.kind == SheetKind::Projects {
                        l("project_empty")
                    } else {
                        l("empty")
                    };
                }
                s.records = rows;
                cx.notify()
            });
        })
        .detach()
    }

    fn add_manual_command(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.cmd_input.clone() else {
            return;
        };
        let cmd = input.read(cx).text().trim().to_owned();
        if cmd.is_empty() {
            return;
        }
        if arke_native::history::secret(&cmd) {
            self.notice = l("cmd_secret_rejected");
            cx.notify();
            return;
        }
        self.notice.clear();
        let dir = self.source.clone();
        cx.spawn(async move |me, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { history::change(&dir, &cmd, "add_manual") })
                .await;
            let _ = me.update(cx, |s, cx| {
                match result {
                    Ok(list) => {
                        s.records = list;
                        if let Some(inp) = &s.cmd_input {
                            inp.update(cx, |i, cx| i.set_text("", cx));
                        }
                    }
                    Err(e) => s.notice = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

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

    fn send_cmd_to_terminal(&self, cmd: String, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |s, cx| {
            s.dock.view = None;
            s.send_to_terminal(&self.source, cmd, w, cx);
        });
    }

    fn render_checksums(&self, cx: &mut Context<Self>) -> gpui::Div {
        let expected = self
            .hash_input
            .as_ref()
            .map(|i| i.read(cx).text().trim().to_ascii_lowercase())
            .unwrap_or_default();
        let mut col = div().flex().flex_col().gap(theme::s_12()).pb(theme::s_12());
        if let Some(input) = &self.hash_input {
            let mut matched = false;
            if !expected.is_empty() {
                matched = self
                    .checksums
                    .iter()
                    .flat_map(|c| c.rows.iter())
                    .any(|(_, v)| v.to_ascii_lowercase() == expected);
            }
            col = col.child(
                sheet_section()
                    .flex_row()
                    .items_center()
                    .gap(theme::s_8())
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    .when(!expected.is_empty(), |d| {
                        let (bg, fg) = if matched {
                            (theme::signal_wash(), theme::signal())
                        } else {
                            (theme::danger_wash(false), theme::danger())
                        };
                        d.child(theme::type_dense(
                            div()
                                .px(theme::s_8())
                                .py(px(2.))
                                .rounded(theme::r_row())
                                .bg(bg)
                                .text_color(fg)
                                .child(if matched {
                                    format!("✓ {}", l("hash_match"))
                                } else {
                                    format!("× {}", l("hash_mismatch"))
                                }),
                        ))
                    }),
            );
        }
        for (ci, card) in self.checksums.iter().enumerate() {
            let mut c = sheet_section().child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        gpui::svg()
                            .path(Icon::FileExt.path())
                            .size(px(14.))
                            .text_color(theme::text_muted()),
                    )
                    .child(theme::type_card_heading(
                        div().truncate().child(card.path.display().to_string()),
                    )),
            );
            for (ri, (alg, val)) in card.rows.iter().enumerate() {
                let copy_val = val.clone();
                let alg_label = alg.clone();
                let is_hit = !expected.is_empty() && val.to_ascii_lowercase() == expected;
                c = c.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .px(theme::s_8())
                        .py(px(4.))
                        .rounded(theme::r_row())
                        .when(is_hit, |d| d.bg(theme::signal_wash()))
                        .hover(|d| d.bg(theme::wash()))
                        .child(theme::type_caption(
                            div()
                                .w(px(62.))
                                .flex_none()
                                .text_color(theme::text_muted())
                                .child(alg.clone()),
                        ))
                        .child(theme::type_mono(
                            div().flex_1().min_w_0().truncate().child(val.clone()),
                        ))
                        .child(button(
                            ("copy-hash", ci * 10 + ri),
                            l("copy"),
                            false,
                            cx.listener(move |s, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_val.clone()));
                                s.notice = format!("{} {alg_label}", l("copied"));
                                cx.notify();
                            }),
                        )),
                );
            }
            col = col.child(c);
        }
        col
    }

    fn render_projects(&self) -> gpui::Div {
        let mut manifests = Vec::new();
        let mut status_lines = Vec::new();
        for line in self.body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if Path::new(trimmed).is_absolute() {
                manifests.push(trimmed.to_owned());
            } else {
                status_lines.push(trimmed.to_owned());
            }
        }
        let mut col = div().flex().flex_col().gap(theme::s_12()).pb(theme::s_12());
        if manifests.is_empty() && status_lines.is_empty() {
            return col.child(
                sheet_section().child(
                    div()
                        .text_color(theme::text_muted())
                        .child(l("project_empty")),
                ),
            );
        }
        if !manifests.is_empty() {
            let mut c = sheet_section().child(theme::type_card_heading(
                div().child(l("project_manifests")),
            ));
            for m in manifests {
                c = c.child(theme::type_mono(
                    div()
                        .px(theme::s_8())
                        .py(px(2.))
                        .rounded(theme::r_row())
                        .bg(theme::wash())
                        .child(m),
                ));
            }
            col = col.child(c);
        }
        if !status_lines.is_empty() {
            let mut c =
                sheet_section().child(theme::type_card_heading(div().child(l("project_status"))));
            for s in status_lines.into_iter().take(200) {
                let badge_bg = if s.starts_with("D ") || s.starts_with(" D") {
                    Some(theme::danger_wash(false))
                } else if s.starts_with("M ")
                    || s.starts_with(" M")
                    || s.starts_with("A ")
                    || s.starts_with("??")
                {
                    Some(theme::signal_wash())
                } else {
                    None
                };
                c = c.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .px(theme::s_8())
                        .py(px(2.))
                        .rounded(theme::r_row())
                        .when_some(badge_bg, gpui::Styled::bg)
                        .child(theme::type_mono(div().flex_1().min_w_0().child(s))),
                );
            }
            col = col.child(c);
        }
        col
    }

    fn render_commands(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().flex().flex_col().gap(theme::s_12()).pb(theme::s_12());
        if let Some(input) = &self.cmd_input {
            col = col.child(
                sheet_section()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .child(div().flex_1().min_w_0().child(input.clone()))
                            .child(button(
                                "cmd-add-btn",
                                l("cmd_add"),
                                true,
                                cx.listener(|s, _, _, cx| s.add_manual_command(cx)),
                            )),
                    )
                    .child(theme::type_caption(
                        div()
                            .text_color(theme::text_muted())
                            .child(if self.notice.is_empty() {
                                l("cmd_send_hint")
                            } else {
                                self.notice.clone()
                            }),
                    )),
            );
        }
        let mut list_card = sheet_section();
        if !self.records.is_empty() {
            list_card = list_card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::type_caption(
                        div().text_color(theme::text_muted()).child(format!(
                            "{} {}",
                            self.records.len(),
                            l("history")
                        )),
                    ))
                    .child(button(
                        "cmd-clear-unpinned",
                        l("cmd_clear"),
                        false,
                        cx.listener(|s, _, _, cx| s.update_history(String::new(), "clear", cx)),
                    )),
            );
        }
        if self.records.is_empty() {
            list_card = list_card.child(
                div()
                    .py(theme::s_8())
                    .text_color(theme::text_muted())
                    .child(l("cmd_empty")),
            );
        } else {
            let query = self
                .cmd_input
                .as_ref()
                .map(|input| input.read(cx).text().trim().to_lowercase())
                .unwrap_or_default();
            for (idx, r) in self
                .records
                .iter()
                .filter(|r| r.text.to_lowercase().contains(&query))
                .enumerate()
                .take(500)
            {
                let cmd = r.text.clone();
                let addr_cmd = cmd.clone();
                let pin = cmd.clone();
                let remove = cmd.clone();
                let count = r.count;
                list_card = list_card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_4())
                        .px(theme::s_4())
                        .py(px(2.))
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
                                .child(theme::type_mono(div().child(cmd.clone())))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.send_cmd_to_terminal(cmd.clone(), w, cx);
                                })),
                        )
                        .when_some(r.success, |d, ok| {
                            d.child(theme::type_caption(
                                div().text_color(theme::text_muted()).child(format!(
                                    "{} {} ms",
                                    if ok { "✓" } else { "×" },
                                    r.millis
                                )),
                            ))
                        })
                        .when(count > 1, |d| {
                            d.child(theme::type_caption(
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(theme::r_row())
                                    .bg(theme::signal_wash())
                                    .text_color(theme::signal())
                                    .child(format!("×{count}")),
                            ))
                        })
                        .child(button(
                            ("addr", idx),
                            l("cmd_addr"),
                            false,
                            cx.listener(move |s, _, w, cx| {
                                s.return_to_files(Some(addr_cmd.clone()), w, cx);
                            }),
                        ))
                        .child(button(
                            ("delete", idx),
                            l("remove"),
                            false,
                            cx.listener(move |s, _, _, cx| {
                                s.update_history(remove.clone(), "remove", cx);
                            }),
                        )),
                );
            }
        }
        col.child(list_card)
    }

    fn render_disk(&self, report: &tools::DiskReport, cx: &mut Context<Self>) -> gpui::Div {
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
        let mut col = div().flex().flex_col().gap(theme::s_12()).pb(theme::s_12());
        col = col.child(
            sheet_section().child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .child(theme::type_card_heading(
                        div().child(fmt(report.total_bytes)),
                    ))
                    .child(theme::type_caption(
                        div().text_color(theme::text_muted()).child(format!(
                            "{} {}{}",
                            report.files,
                            l("disk_files"),
                            if report.truncated {
                                format!("  {}", l("disk_truncated"))
                            } else {
                                String::new()
                            }
                        )),
                    )),
            ),
        );
        let mut dirs_card =
            sheet_section().child(theme::type_card_heading(div().child(l("disk_folders"))));
        for (i, (bytes, path)) in report.folders.iter().enumerate() {
            let pct = (*bytes as f64 / total).clamp(0., 1.);
            let target = path.clone();
            let name = path
                .strip_prefix(&self.source)
                .ok()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| l("disk_root_files"));
            dirs_card = dirs_card.child(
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
                        div()
                            .w(px(84.))
                            .text_color(theme::text_muted())
                            .child(fmt(*bytes)),
                    ))
                    .child(theme::type_caption(
                        div()
                            .w(px(48.))
                            .text_color(theme::text_muted())
                            .child(format!("{:.1}%", pct * 100.)),
                    )),
            );
        }
        col = col.child(dirs_card);
        let mut files_card =
            sheet_section().child(theme::type_card_heading(div().child(l("disk_largest"))));
        for (i, (bytes, path)) in report.largest.iter().enumerate() {
            let pct = (*bytes as f64 / total).clamp(0., 1.);
            let parent = path.parent().map(Path::to_owned);
            let label = path
                .strip_prefix(&self.source)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| path.display().to_string());
            files_card = files_card.child(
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
                    .child(theme::type_dense(
                        div().flex_1().min_w_0().truncate().child(label),
                    ))
                    .child(theme::type_caption(
                        div()
                            .w(px(84.))
                            .text_color(theme::text_muted())
                            .child(fmt(*bytes)),
                    ))
                    .child(theme::type_caption(
                        div()
                            .w(px(48.))
                            .text_color(theme::text_muted())
                            .child(format!("{:.1}%", pct * 100.)),
                    )),
            );
        }
        col.child(files_card)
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
            ));
        if !self.notice.is_empty() && self.kind != SheetKind::Commands {
            bar = bar.child(theme::type_caption(
                div().text_color(theme::signal()).child(self.notice.clone()),
            ));
        }
        bar = bar.child(icon(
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
            ));
        }
        let body = match self.kind {
            SheetKind::Files if !self.checksums.is_empty() => self.render_checksums(cx),
            SheetKind::Projects => self.render_projects(),
            SheetKind::Commands => self.render_commands(cx),
            SheetKind::Disk => {
                if let Some(report) = &self.disk {
                    self.render_disk(report, cx)
                } else {
                    sheet_section().child(theme::type_mono(div().child(self.body.clone())))
                }
            }
            SheetKind::Preview | SheetKind::RemoteEdit | SheetKind::Files => sheet_section().child(
                theme::type_mono(div().child(self.body.chars().take(120_000).collect::<String>())),
            ),
        };
        let list = div()
            .id("file-report")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .overflow_x_scroll()
            .child(body);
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
