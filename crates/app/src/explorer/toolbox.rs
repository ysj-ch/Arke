//! Native explorer integration. Indexed results go through the normal selection,
//! sorting, preview and file operation paths.
use super::{AppEvent, Explorer};
use gpui::{Context, Window};
use std::path::{Path, PathBuf};
use std::sync::Arc;
pub(super) fn record(dir: &Path, line: &str, setting_enabled: bool) {
    if !arke_core::remote::is_remote(dir) {
        if setting_enabled {
            let _ = arke_native::history::change(dir, line, "add_setting");
        } else if arke_core::network_policy::active().is_some_and(|p| p.command_history) {
            let _ = arke_native::history::change(dir, line, "add");
        }
    }
}
impl Explorer {
    pub(crate) fn panel_peer(&self) -> Option<&Path> {
        self.pane.peer.as_deref()
    }
    pub(crate) fn panel_selection(&self) -> (Vec<PathBuf>, String) {
        let files = if self.selection.is_empty() {
            vec![]
        } else {
            self.menu_targets()
                .into_iter()
                .take(32)
                .map(|(p, _)| p)
                .collect()
        };
        (files, self.query.chars().take(512).collect())
    }
    pub(crate) fn panel_notice(&self, notice: &str) {
        let _ = self
            .events_tx
            .send(AppEvent::Notice(Err(notice.to_owned())));
    }
    pub(crate) fn fill_command(&mut self, text: String, w: &mut Window, cx: &mut Context<Self>) {
        self.start_edit_path(w, cx);
        self.path_bar.begin_edit(text, cx);
    }
    pub(crate) fn quick_query(
        &mut self,
        root: PathBuf,
        query: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_in_folder(root.clone(), w, cx);
        if query.is_empty() {
            return;
        }
        self.write_query(query.clone(), None, true, w, cx);
        self.search.service.stop();
        if let Some(prev) = self.search.quick_stop.take() {
            prev.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.search.quick_stop = Some(Arc::clone(&stop));
        let generation = self.search.service.current_gen();
        let show_hidden = self.display.show_hidden;
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let paths = arke_native::tools::search(&root, &query, &stop)
                        .map_err(|e| e.to_string())?;
                    let mut hits = vec![];
                    for p in paths {
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        let Ok(rel) = p.strip_prefix(&root) else {
                            continue;
                        };
                        if rel
                            .components()
                            .any(|c| !matches!(c, std::path::Component::Normal(_)))
                            || !arke_native::term::safe_entry(&p)
                        {
                            continue;
                        }
                        let Ok(m) = std::fs::symlink_metadata(&p) else {
                            continue;
                        };
                        #[cfg(not(windows))]
                        let attrs = 0;
                        #[cfg(windows)]
                        let attrs = {
                            use std::os::windows::fs::MetadataExt;
                            m.file_attributes()
                        };
                        let name = p
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        let kind = if m.is_dir() {
                            arke_core::EntryKind::Dir
                        } else {
                            arke_core::EntryKind::File
                        };
                        let entry =
                            arke_core::Entry::new(name, kind, m.len(), m.modified().ok(), attrs);
                        if !entry.concealed(show_hidden) {
                            hits.push(Arc::new(arke_core::SearchHit {
                                rel: rel.to_string_lossy().into_owned().into(),
                                entry,
                                snippet: None,
                            }))
                        }
                    }
                    let n = hits.len();
                    Ok::<_, String>(arke_core::SearchResults {
                        generation,
                        root,
                        hits: Arc::new(hits),
                        matched: n as u32,
                        scanned: n as u64,
                        errors: 0,
                        searching: false,
                        truncated: n >= 1000,
                        contents: query.starts_with("rg:"),
                        read: 0,
                        similar: 0,
                    })
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if generation != v.search.service.current_gen() {
                    return;
                }
                match r {
                    Ok(result) if v.current_path() == Some(result.root.as_path()) => {
                        v.search.mode = true;
                        v.search.global = false;
                        v.search.waiting = None;
                        let results = v.arrange_results(result);
                        v.show_search_results(results);
                        cx.notify();
                    }
                    Err(e) => v.panel_notice(&e),
                    _ => (),
                }
            });
        })
        .detach();
    }
}
