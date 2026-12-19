//! Interactive folder comparison and additive sync panel (Local ↔ Local and Local ↔ SFTP).
//! Never auto-deletes destination extras; respects network policy and skips reparse points.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use arke_core::EntryKind;
use arke_core::remote::{RemoteUrl, Scheme};
use arke_remote::{Remotes, TransferSink};
use gpui::{Context, Entity, FocusHandle, Focusable, WeakEntity, Window, div, prelude::*, px};

use crate::assets::Icon;
use crate::explorer::Explorer;
use crate::native_ui::{button, icon, l};
use crate::theme;
use crate::workspace::Workspace;

const MAX_ITEMS: usize = 50_000;
const MTIME_TOLERANCE: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
struct FileMeta {
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DiffKind {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    SizeDiff,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SyncDir {
    LeftToRight,
    RightToLeft,
    Skip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SyncPreset {
    LeftToRight,
    RightToLeft,
    NewerBoth,
    MissingOnly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SyncFilter {
    All,
    Missing,
    Updates,
}

#[derive(Clone, Debug)]
pub(super) struct SyncRow {
    rel: String,
    kind: DiffKind,
    left: Option<FileMeta>,
    right: Option<FileMeta>,
    dir: SyncDir,
    checked: bool,
}

impl SyncRow {
    fn is_missing(&self) -> bool {
        matches!(self.kind, DiffKind::OnlyLeft | DiffKind::OnlyRight)
    }
    fn applies_preset(&mut self, preset: SyncPreset) {
        self.dir = match preset {
            SyncPreset::LeftToRight => match self.kind {
                DiffKind::OnlyLeft | DiffKind::LeftNewer | DiffKind::SizeDiff => {
                    SyncDir::LeftToRight
                }
                DiffKind::OnlyRight | DiffKind::RightNewer => SyncDir::Skip,
            },
            SyncPreset::RightToLeft => match self.kind {
                DiffKind::OnlyRight | DiffKind::RightNewer | DiffKind::SizeDiff => {
                    SyncDir::RightToLeft
                }
                DiffKind::OnlyLeft | DiffKind::LeftNewer => SyncDir::Skip,
            },
            SyncPreset::NewerBoth => match self.kind {
                DiffKind::OnlyLeft | DiffKind::LeftNewer => SyncDir::LeftToRight,
                DiffKind::OnlyRight | DiffKind::RightNewer => SyncDir::RightToLeft,
                DiffKind::SizeDiff => SyncDir::Skip,
            },
            SyncPreset::MissingOnly => match self.kind {
                DiffKind::OnlyLeft => SyncDir::LeftToRight,
                DiffKind::OnlyRight => SyncDir::RightToLeft,
                DiffKind::LeftNewer | DiffKind::RightNewer | DiffKind::SizeDiff => SyncDir::Skip,
            },
        };
        self.checked = self.dir != SyncDir::Skip;
    }
}

#[derive(Clone)]
enum Endpoint {
    Local(PathBuf),
    Sftp(RemoteUrl),
}

impl Endpoint {
    fn from_path(path: &Path) -> Result<Self, String> {
        if let Some(url) = RemoteUrl::from_path(path) {
            if url.scheme != Scheme::Sftp {
                return Err(l("sync_only_sftp"));
            }
            if !arke_core::network_policy::host_allowed(&url.host) {
                return Err(l("disabled"));
            }
            return Ok(Self::Sftp(url));
        }
        arke_native::term::safe_local(path).map_err(|e| e.to_string())?;
        Ok(Self::Local(path.to_owned()))
    }

    fn scan(&self, hub: &Remotes, stop: &AtomicBool) -> Result<(BTreeMap<String, FileMeta>, bool), String> {
        let mut map = BTreeMap::new();
        let mut truncated = false;
        match self {
            Self::Local(root) => {
                let (rows, t) =
                    arke_native::tools::scan_local(root, MAX_ITEMS, stop).map_err(|e| e.to_string())?;
                truncated = t;
                for (key, size, modified) in rows {
                    map.insert(key, FileMeta { size, modified });
                }
            }
            Self::Sftp(root) => {
                let mut stack = vec![(String::new(), root.clone())];
                while let Some((prefix, url)) = stack.pop() {
                    if stop.load(Ordering::Relaxed) {
                        return Err(l("sync_cancelled"));
                    }
                    let entries = hub.list(&url).map_err(|e| e.to_string())?;
                    for entry in entries {
                        if matches!(entry.name.as_ref(), ".git" | ".svn" | ".env" | ".ssh" | ".aws") {
                            continue;
                        }
                        let rel = if prefix.is_empty() {
                            entry.name.to_string()
                        } else {
                            format!("{prefix}/{}", entry.name)
                        };
                        match entry.kind {
                            EntryKind::Dir => {
                                if stack.len() < 4096 {
                                    stack.push((rel, url.join(&entry.name)));
                                }
                            }
                            EntryKind::File => {
                                if map.len() >= MAX_ITEMS {
                                    truncated = true;
                                    break;
                                }
                                map.insert(
                                    rel,
                                    FileMeta {
                                        size: entry.size,
                                        modified: entry.modified,
                                    },
                                );
                            }
                            EntryKind::Link { .. } => {}
                        }
                    }
                    if truncated {
                        break;
                    }
                }
            }
        }
        Ok((map, truncated))
    }
}

fn diff_maps(left: &BTreeMap<String, FileMeta>, right: &BTreeMap<String, FileMeta>) -> Vec<SyncRow> {
    let mut out = Vec::new();
    for (rel, lm) in left {
        match right.get(rel) {
            None => out.push(SyncRow {
                rel: rel.clone(),
                kind: DiffKind::OnlyLeft,
                left: Some(lm.clone()),
                right: None,
                dir: SyncDir::LeftToRight,
                checked: true,
            }),
            Some(rm) => {
                if let Some(kind) = compare_meta(lm, rm) {
                    let mut row = SyncRow {
                        rel: rel.clone(),
                        kind,
                        left: Some(lm.clone()),
                        right: Some(rm.clone()),
                        dir: SyncDir::Skip,
                        checked: false,
                    };
                    row.applies_preset(SyncPreset::LeftToRight);
                    out.push(row);
                }
            }
        }
    }
    for (rel, rm) in right {
        if !left.contains_key(rel) {
            out.push(SyncRow {
                rel: rel.clone(),
                kind: DiffKind::OnlyRight,
                left: None,
                right: Some(rm.clone()),
                dir: SyncDir::Skip,
                checked: false,
            });
        }
    }
    out
}

fn compare_meta(l: &FileMeta, r: &FileMeta) -> Option<DiffKind> {
    if l.size == r.size {
        if same_mtime(l.modified, r.modified) {
            return None;
        }
    }
    match (l.modified, r.modified) {
        (Some(lt), Some(rt)) => {
            if lt > rt + MTIME_TOLERANCE {
                Some(DiffKind::LeftNewer)
            } else if rt > lt + MTIME_TOLERANCE {
                Some(DiffKind::RightNewer)
            } else if l.size != r.size {
                Some(DiffKind::SizeDiff)
            } else {
                None
            }
        }
        _ if l.size != r.size => Some(DiffKind::SizeDiff),
        _ => None,
    }
}

fn same_mtime(a: Option<SystemTime>, b: Option<SystemTime>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let d = a.duration_since(b).unwrap_or_else(|e| e.duration());
            d <= MTIME_TOLERANCE
        }
        _ => false,
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    const MB: f64 = KB * 1024.;
    const GB: f64 = MB * 1024.;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1}G", b / GB)
    } else if b >= MB {
        format!("{:.1}M", b / MB)
    } else if b >= KB {
        format!("{:.1}K", b / KB)
    } else {
        format!("{bytes}B")
    }
}

struct AtomicSink {
    stop: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
}
impl TransferSink for AtomicSink {
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    fn add_bytes(&self, n: u64) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
    }
}

fn copy_local_atomic(src: &Path, dst: &Path, stop: &AtomicBool, bytes: &AtomicU64) -> Result<(), String> {
    arke_native::tools::copy_atomic(src, dst, stop, bytes).map_err(|e| e.to_string())
}

fn sftp_join(root: &RemoteUrl, rel: &str) -> RemoteUrl {
    rel.split('/').fold(root.clone(), |acc, seg| acc.join(seg))
}

fn ensure_sftp_parents(
    hub: &Remotes,
    root: &RemoteUrl,
    rel: &str,
    created: &mut HashSet<String>,
) -> Result<(), String> {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() <= 1 {
        return Ok(());
    }
    let mut cur = String::new();
    let mut url = root.clone();
    for seg in &parts[..parts.len() - 1] {
        cur = if cur.is_empty() {
            (*seg).to_owned()
        } else {
            format!("{cur}/{seg}")
        };
        url = url.join(seg);
        if created.insert(cur.clone()) {
            let _ = hub.mkdir(&url);
        }
    }
    Ok(())
}

fn transfer_one(
    hub: &Remotes,
    from: &Endpoint,
    to: &Endpoint,
    rel: &str,
    sink: &AtomicSink,
) -> Result<(), String> {
    if sink.cancelled() {
        return Err(l("sync_cancelled"));
    }
    match (from, to) {
        (Endpoint::Local(a), Endpoint::Local(b)) => {
            let rel_path = Path::new(rel);
            copy_local_atomic(&a.join(rel_path), &b.join(rel_path), &sink.stop, &sink.bytes)
        }
        (Endpoint::Local(a), Endpoint::Sftp(b)) => {
            let src = a.join(rel);
            let mut file = File::open(&src).map_err(|e| e.to_string())?;
            let len = file.metadata().map_err(|e| e.to_string())?.len();
            let dst = sftp_join(b, rel);
            hub.upload_file(&src, &dst, &mut file, len, sink)
                .map_err(|e| e.to_string())
        }
        (Endpoint::Sftp(a), Endpoint::Local(b)) => {
            let dst = b.join(rel);
            let parent = dst.parent().ok_or_else(|| l("sync_invalid_dest"))?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            arke_native::term::safe_local(parent).map_err(|e| e.to_string())?;
            let src = sftp_join(a, rel);
            hub.download_file(&src, &dst, sink)
                .map_err(|e| e.to_string())
        }
        (Endpoint::Sftp(_), Endpoint::Sftp(_)) => Err(l("sync_no_sftp_pair")),
    }
}

pub(crate) struct SyncPanel {
    owner: WeakEntity<Workspace>,
    hub: Arc<Remotes>,
    left_view: Entity<Explorer>,
    right_view: Option<Entity<Explorer>>,
    left_path: PathBuf,
    right_path: PathBuf,
    rows: Vec<SyncRow>,
    preset: SyncPreset,
    filter: SyncFilter,
    scanning: bool,
    running: bool,
    truncated: bool,
    done_count: usize,
    total_count: usize,
    moved_bytes: Arc<AtomicU64>,
    status: String,
    focus: FocusHandle,
    stop: Arc<AtomicBool>,
}

impl Drop for SyncPanel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl SyncPanel {
    pub(super) fn new(
        owner: WeakEntity<Workspace>,
        hub: Arc<Remotes>,
        left_view: Entity<Explorer>,
        right_view: Option<Entity<Explorer>>,
        left_path: PathBuf,
        right_path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self {
            owner,
            hub,
            left_view,
            right_view,
            left_path,
            right_path,
            rows: Vec::new(),
            preset: SyncPreset::LeftToRight,
            filter: SyncFilter::All,
            scanning: false,
            running: false,
            truncated: false,
            done_count: 0,
            total_count: 0,
            moved_bytes: Arc::new(AtomicU64::new(0)),
            status: l("loading"),
            focus: cx.focus_handle(),
            stop: Arc::new(AtomicBool::new(false)),
        };
        panel.rescan(cx);
        panel
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Arc::clone(&stop);
        self.scanning = true;
        self.truncated = false;
        self.status = l("sync_scanning");
        let left_path = self.left_path.clone();
        let right_path = self.right_path.clone();
        let hub = Arc::clone(&self.hub);
        let preset = self.preset;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let l_ep = Endpoint::from_path(&left_path)?;
                    let r_ep = Endpoint::from_path(&right_path)?;
                    if matches!((&l_ep, &r_ep), (Endpoint::Sftp(_), Endpoint::Sftp(_))) {
                        return Err(l("sync_no_sftp_pair"));
                    }
                    if let (Endpoint::Local(a), Endpoint::Local(b)) = (&l_ep, &r_ep) {
                        let ac = a.canonicalize().map_err(|e| e.to_string())?.to_string_lossy().to_lowercase();
                        let bc = b.canonicalize().map_err(|e| e.to_string())?.to_string_lossy().to_lowercase();
                        if Path::new(&ac).starts_with(&bc) || Path::new(&bc).starts_with(&ac) {
                            return Err(l("sync_separate_roots"));
                        }
                    }
                    let (lm, lt) = l_ep.scan(&hub, &stop)?;
                    let (rm, rt) = r_ep.scan(&hub, &stop)?;
                    let mut rows = diff_maps(&lm, &rm);
                    for row in &mut rows {
                        row.applies_preset(preset);
                    }
                    Ok::<_, String>((rows, lt || rt))
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                s.scanning = false;
                match res {
                    Ok((rows, truncated)) => {
                        s.truncated = truncated;
                        let count = rows.len();
                        s.rows = rows;
                        s.status = if count == 0 {
                            l("sync_identical")
                        } else if truncated {
                            format!("{count} {} {}", l("sync_diffs"), l("sync_truncated"))
                        } else {
                            format!("{count} {}", l("sync_diffs"))
                        };
                    }
                    Err(e) => {
                        s.rows.clear();
                        s.status = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_preset(&mut self, preset: SyncPreset, cx: &mut Context<Self>) {
        self.preset = preset;
        for row in &mut self.rows {
            row.applies_preset(preset);
        }
        cx.notify();
    }

    fn visible_indices(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| match self.filter {
                SyncFilter::All => true,
                SyncFilter::Missing => r.is_missing(),
                SyncFilter::Updates => !r.is_missing(),
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn execute(&mut self, cx: &mut Context<Self>) {
        if self.running || self.scanning {
            return;
        }
        let plan: Vec<(String, SyncDir)> = self
            .rows
            .iter()
            .filter(|r| r.checked && r.dir != SyncDir::Skip)
            .map(|r| (r.rel.clone(), r.dir))
            .collect();
        if plan.is_empty() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Arc::clone(&stop);
        let bytes = Arc::new(AtomicU64::new(0));
        self.moved_bytes = Arc::clone(&bytes);
        self.running = true;
        self.done_count = 0;
        self.total_count = plan.len();
        self.status = format!("{} 0/{}…", l("sync_running"), plan.len());
        let left_path = self.left_path.clone();
        let right_path = self.right_path.clone();
        let hub = Arc::clone(&self.hub);
        cx.notify();

        let (prog_tx, prog_rx) = flume::bounded::<(usize, String)>(32);
        let weak_prog = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            while let Ok((done, name)) = prog_rx.recv_async().await {
                if weak_prog
                    .update(cx, |s, cx| {
                        s.done_count = done;
                        s.status = format!(
                            "{} {}/{}  ·  {}  ·  {}",
                            l("sync_running"),
                            done,
                            s.total_count,
                            format_size(s.moved_bytes.load(Ordering::Relaxed)),
                            name
                        );
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let l_ep = Endpoint::from_path(&left_path)?;
                    let r_ep = Endpoint::from_path(&right_path)?;
                    let sink = AtomicSink {
                        stop: Arc::clone(&stop),
                        bytes,
                    };
                    let mut created_l = HashSet::new();
                    let mut created_r = HashSet::new();
                    let mut ok = 0usize;
                    let mut errs = Vec::new();
                    for (idx, (rel, dir)) in plan.into_iter().enumerate() {
                        if stop.load(Ordering::Relaxed) {
                            errs.push(l("sync_cancelled"));
                            break;
                        }
                        let (src, dst, created) = match dir {
                            SyncDir::LeftToRight => (&l_ep, &r_ep, &mut created_r),
                            SyncDir::RightToLeft => (&r_ep, &l_ep, &mut created_l),
                            SyncDir::Skip => continue,
                        };
                        if let Endpoint::Sftp(u) = dst {
                            let _ = ensure_sftp_parents(&hub, u, &rel, created);
                        }
                        match transfer_one(&hub, src, dst, &rel, &sink) {
                            Ok(()) => ok += 1,
                            Err(e) => errs.push(format!("{rel}: {e}")),
                        }
                        let _ = prog_tx.try_send((idx + 1, rel));
                    }
                    Ok::<_, String>((ok, errs))
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                s.running = false;
                let left_v = s.left_view.clone();
                let left_p = s.left_path.clone();
                left_v.update(cx, |v, cx| v.reload_if_showing(&left_p, cx));
                if let Some(rv) = s.right_view.clone() {
                    let right_p = s.right_path.clone();
                    rv.update(cx, |v, cx| v.reload_if_showing(&right_p, cx));
                }
                match outcome {
                    Ok((ok, errs)) if errs.is_empty() => {
                        s.status = format!("{} {ok}", l("sync_done"));
                        s.rescan(cx);
                    }
                    Ok((ok, errs)) => {
                        s.status = format!("{} {ok} · {} {}: {}", l("sync_done"), l("sync_failed"), errs.len(), errs[0]);
                    }
                    Err(e) => s.status = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&self, w: &mut Window, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.owner.update(cx, |ws, cx| {
            ws.dock.sync = None;
            ws.active_view().read(cx).focus_handle(cx).focus(w, cx);
            cx.notify();
        });
    }
}

impl Render for SyncPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_count = self
            .rows
            .iter()
            .filter(|r| r.checked && r.dir != SyncDir::Skip)
            .count();
        let visible = self.visible_indices();

        let header = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .h(theme::h_ctx())
            .px(theme::s_8())
            .border_b_1()
            .border_color(theme::line())
            .child(theme::type_card_heading(div().child(l("sync"))))
            .child(theme::type_caption(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(format!(
                        "{}  ↔  {}",
                        self.left_path.display(),
                        self.right_path.display()
                    )),
            ))
            .child(button(
                "sync-rescan",
                "↻",
                false,
                cx.listener(|s, _, _, cx| s.rescan(cx)),
            ))
            .when(self.running || self.scanning, |d| {
                d.child(button(
                    "sync-stop",
                    l("cancel"),
                    false,
                    cx.listener(|s, _, _, cx| {
                        s.stop.store(true, Ordering::Relaxed);
                        cx.notify();
                    }),
                ))
            })
            .child(button(
                "sync-exec",
                format!("{} {selected_count}", l("sync_apply")),
                selected_count > 0 && !self.running && !self.scanning,
                cx.listener(|s, _, _, cx| s.execute(cx)),
            ))
            .child(icon(
                "sync-close",
                Icon::Close,
                l("close"),
                cx.listener(|s, _, w, cx| s.close(w, cx)),
            ));

        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_8())
            .py(theme::s_4())
            .border_b_1()
            .border_color(theme::line())
            .child(button(
                "preset-lr",
                l("sync_lr"),
                self.preset == SyncPreset::LeftToRight,
                cx.listener(|s, _, _, cx| s.apply_preset(SyncPreset::LeftToRight, cx)),
            ))
            .child(button(
                "preset-rl",
                l("sync_rl"),
                self.preset == SyncPreset::RightToLeft,
                cx.listener(|s, _, _, cx| s.apply_preset(SyncPreset::RightToLeft, cx)),
            ))
            .child(button(
                "preset-newer",
                l("sync_newer"),
                self.preset == SyncPreset::NewerBoth,
                cx.listener(|s, _, _, cx| s.apply_preset(SyncPreset::NewerBoth, cx)),
            ))
            .child(button(
                "preset-miss",
                l("sync_missing"),
                self.preset == SyncPreset::MissingOnly,
                cx.listener(|s, _, _, cx| s.apply_preset(SyncPreset::MissingOnly, cx)),
            ))
            .child(div().w(theme::s_8()))
            .child(button(
                "flt-all",
                l("sync_all"),
                self.filter == SyncFilter::All,
                cx.listener(|s, _, _, cx| {
                    s.filter = SyncFilter::All;
                    cx.notify();
                }),
            ))
            .child(button(
                "flt-miss",
                l("sync_flt_missing"),
                self.filter == SyncFilter::Missing,
                cx.listener(|s, _, _, cx| {
                    s.filter = SyncFilter::Missing;
                    cx.notify();
                }),
            ))
            .child(button(
                "flt-upd",
                l("sync_flt_updates"),
                self.filter == SyncFilter::Updates,
                cx.listener(|s, _, _, cx| {
                    s.filter = SyncFilter::Updates;
                    cx.notify();
                }),
            ))
            .child(div().flex_1())
            .child(theme::type_caption(
                div()
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(self.status.clone()),
            ));

        let mut list = div()
            .id("sync-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(theme::s_8());

        if visible.is_empty() {
            list = list.child(
                div()
                    .py(theme::s_12())
                    .text_color(theme::text_muted())
                    .child(if self.scanning {
                        l("sync_scanning")
                    } else {
                        l("sync_empty")
                    }),
            );
        } else {
            for idx in visible.into_iter().take(500) {
                let row = &self.rows[idx];
                let check_label = if row.checked && row.dir != SyncDir::Skip {
                    "☑"
                } else {
                    "☐"
                };
                let dir_label = match row.dir {
                    SyncDir::LeftToRight => "→",
                    SyncDir::RightToLeft => "←",
                    SyncDir::Skip => "·",
                };
                let kind_label = match row.kind {
                    DiffKind::OnlyLeft => l("sync_only_l"),
                    DiffKind::OnlyRight => l("sync_only_r"),
                    DiffKind::LeftNewer => l("sync_l_new"),
                    DiffKind::RightNewer => l("sync_r_new"),
                    DiffKind::SizeDiff => l("sync_size_diff"),
                };
                let l_info = row
                    .left
                    .as_ref()
                    .map(|m| format_size(m.size))
                    .unwrap_or_else(|| "—".into());
                let r_info = row
                    .right
                    .as_ref()
                    .map(|m| format_size(m.size))
                    .unwrap_or_else(|| "—".into());
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .h(px(26.))
                        .px(theme::s_4())
                        .rounded(theme::r_row())
                        .hover(|d| d.bg(theme::wash()))
                        .child(button(
                            ("sync-chk", idx),
                            check_label,
                            row.checked && row.dir != SyncDir::Skip,
                            cx.listener(move |s, _, _, cx| {
                                let r = &mut s.rows[idx];
                                if r.dir == SyncDir::Skip {
                                    r.dir = SyncDir::LeftToRight;
                                    r.checked = true;
                                } else {
                                    r.checked = !r.checked;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(theme::type_dense(
                            div().flex_1().min_w_0().truncate().child(row.rel.clone()),
                        ))
                        .child(theme::type_caption(
                            div()
                                .w(px(64.))
                                .text_color(theme::text_muted())
                                .child(l_info),
                        ))
                        .child(button(
                            ("sync-dir", idx),
                            dir_label,
                            row.dir != SyncDir::Skip,
                            cx.listener(move |s, _, _, cx| {
                                let r = &mut s.rows[idx];
                                r.dir = match r.dir {
                                    SyncDir::LeftToRight => SyncDir::RightToLeft,
                                    SyncDir::RightToLeft => SyncDir::Skip,
                                    SyncDir::Skip => SyncDir::LeftToRight,
                                };
                                r.checked = r.dir != SyncDir::Skip;
                                cx.notify();
                            }),
                        ))
                        .child(theme::type_caption(
                            div()
                                .w(px(64.))
                                .text_color(theme::text_muted())
                                .child(r_info),
                        ))
                        .child(theme::type_caption(
                            div()
                                .w(px(40.))
                                .text_color(theme::signal())
                                .child(kind_label),
                        )),
                );
            }
        }

        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::paper())
            .text_color(theme::text())
            .border_t_1()
            .border_color(theme::line())
            .child(header)
            .child(toolbar)
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diff_detects_missing_and_newer() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let t1 = t0 + Duration::from_secs(60);
        let mut l = BTreeMap::new();
        let mut r = BTreeMap::new();
        l.insert("only_l.txt".into(), FileMeta { size: 10, modified: Some(t0) });
        l.insert("same.txt".into(), FileMeta { size: 5, modified: Some(t0) });
        r.insert("same.txt".into(), FileMeta { size: 5, modified: Some(t0) });
        l.insert("upd.txt".into(), FileMeta { size: 8, modified: Some(t1) });
        r.insert("upd.txt".into(), FileMeta { size: 8, modified: Some(t0) });
        r.insert("only_r.txt".into(), FileMeta { size: 3, modified: Some(t0) });
        let rows = diff_maps(&l, &r);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.iter().find(|x| x.rel == "only_l.txt").unwrap().kind, DiffKind::OnlyLeft);
        assert_eq!(rows.iter().find(|x| x.rel == "upd.txt").unwrap().kind, DiffKind::LeftNewer);
        assert_eq!(rows.iter().find(|x| x.rel == "only_r.txt").unwrap().kind, DiffKind::OnlyRight);
    }
}
