//! Interactive folder comparison and additive sync panel (Local ↔ Local and Local ↔ SFTP).
//! Never auto-deletes destination extras; respects network policy and skips reparse points.

use std::collections::BTreeMap;
use std::fs::File;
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
const PAGE_ROWS: usize = 500;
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
    fn planned(&self) -> Option<(String, String, SyncDir, FileMeta)> {
        if !self.checked || self.dir == SyncDir::Skip {
            return None;
        }
        let meta = match self.dir {
            SyncDir::LeftToRight => self.left.clone()?,
            SyncDir::RightToLeft => self.right.clone()?,
            SyncDir::Skip => return None,
        };
        let target = if self.is_missing() {
            self.rel.clone()
        } else {
            format!("{}.arke-copy", self.rel)
        };
        Some((self.rel.clone(), target, self.dir, meta))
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
        self.checked = self.is_missing() && self.dir != SyncDir::Skip;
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

    fn scan(
        &self,
        hub: &Remotes,
        stop: &AtomicBool,
    ) -> Result<(BTreeMap<String, FileMeta>, bool), String> {
        let mut map = BTreeMap::new();
        let mut truncated = false;
        match self {
            Self::Local(root) => {
                let (rows, t) = arke_native::tools::scan_local(root, MAX_ITEMS, stop)
                    .map_err(|e| e.to_string())?;
                truncated = t;
                for (key, size, modified) in rows {
                    map.insert(key, FileMeta { size, modified });
                }
            }
            Self::Sftp(root) => {
                if !arke_native::enabled("remote", true) {
                    return Err(l("disabled"));
                }
                let mut stack = vec![(String::new(), root.clone())];
                while let Some((prefix, url)) = stack.pop() {
                    if stop.load(Ordering::Relaxed) {
                        return Err(l("sync_cancelled"));
                    }
                    let entries = hub.list(&url).map_err(|e| e.to_string())?;
                    for entry in entries {
                        if matches!(
                            entry.name.as_ref(),
                            ".git" | ".svn" | ".env" | ".ssh" | ".aws"
                        ) {
                            continue;
                        }
                        if !valid_segment(entry.name.as_ref()) {
                            continue;
                        }
                        let rel = if prefix.is_empty() {
                            entry.name.to_string()
                        } else {
                            format!("{prefix}/{}", entry.name)
                        };
                        match entry.kind {
                            EntryKind::Dir => {
                                if stack.len() >= 4096 || rel.split('/').count() > 80 {
                                    truncated = true;
                                    break;
                                }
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

fn diff_maps(
    left: &BTreeMap<String, FileMeta>,
    right: &BTreeMap<String, FileMeta>,
) -> Vec<SyncRow> {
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

fn copy_local_atomic(
    src: &Path,
    dst: &Path,
    stop: &AtomicBool,
    bytes: &AtomicU64,
) -> Result<(), String> {
    arke_native::tools::copy_atomic(src, dst, stop, bytes).map_err(|e| e.to_string())
}

fn sftp_join(root: &RemoteUrl, rel: &str) -> RemoteUrl {
    rel.split('/').fold(root.clone(), |acc, seg| acc.join(seg))
}

fn valid_segment(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with(['.', ' '])
        || s.chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return false;
    }
    let base = s.split('.').next().unwrap_or("").to_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !((base.starts_with("COM") || base.starts_with("LPT"))
        && base.len() == 4
        && base.as_bytes()[3].is_ascii_digit())
}
fn check_parents(hub: &Remotes, root: &RemoteUrl, rel: &str, create: bool) -> Result<(), String> {
    let mut current = root.clone();
    let mut parts = rel.split('/').peekable();
    while let Some(p) = parts.next() {
        if parts.peek().is_none() {
            break;
        }
        current = current.join(p);
        let item = match hub.stat(&current) {
            Err(arke_remote::RemoteError::NotFound) if create => {
                hub.mkdir(&current).map_err(|e| e.to_string())?;
                hub.stat(&current)
            }
            other => other,
        }
        .map_err(|e| e.to_string())?;
        if !matches!(item.kind, EntryKind::Dir) {
            return Err(l("sync_invalid_dest"));
        }
    }
    Ok(())
}
fn transfer_one(
    hub: &Remotes,
    from: &Endpoint,
    to: &Endpoint,
    rel: &str,
    target: &str,
    expected: &FileMeta,
    sink: &AtomicSink,
) -> Result<(), String> {
    if sink.cancelled() {
        return Err(l("sync_cancelled"));
    }
    if ![rel, target]
        .iter()
        .all(|s| s.split('/').all(valid_segment))
    {
        return Err(l("sync_invalid_dest"));
    }
    let (len, modified) = match from {
        Endpoint::Local(a) => {
            let p = a.join(rel);
            arke_native::term::safe_local(&p).map_err(|e| e.to_string())?;
            let m = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
            if !m.is_file() {
                return Err(l("sync_invalid_dest"));
            }
            (m.len(), m.modified().ok())
        }
        Endpoint::Sftp(a) => {
            check_parents(hub, a, rel, false)?;
            let m = hub.stat(&sftp_join(a, rel)).map_err(|e| e.to_string())?;
            if !matches!(m.kind, EntryKind::File) {
                return Err(l("sync_invalid_dest"));
            }
            (m.size, m.modified)
        }
    };
    if len != expected.size || modified != expected.modified {
        return Err(l("changed_rescan"));
    }
    match (from, to) {
        (Endpoint::Local(a), Endpoint::Local(b)) => {
            copy_local_atomic(&a.join(rel), &b.join(target), &sink.stop, &sink.bytes)
        }
        (Endpoint::Local(a), Endpoint::Sftp(b)) => {
            check_parents(hub, b, target, true)?;
            let src = a.join(rel);
            let mut f = File::open(&src).map_err(|e| e.to_string())?;
            hub.upload_file(&src, &sftp_join(b, target), &mut f, len, sink)
                .map_err(|e| e.to_string())
        }
        (Endpoint::Sftp(a), Endpoint::Local(b)) => {
            arke_native::tools::download_new(&b.join(target), len, &sink.stop, |file| {
                hub.download_to(&sftp_join(a, rel), file, sink)?;
                Ok(())
            })
            .map_err(|e| e.to_string())
        }
        _ => Err(l("sync_no_sftp_pair")),
    }
}
fn page_indices(rows: &[SyncRow], filter: SyncFilter, page: usize) -> (Vec<usize>, usize) {
    let mut count = 0;
    let mut shown = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if match filter {
            SyncFilter::All => true,
            SyncFilter::Missing => row.is_missing(),
            SyncFilter::Updates => !row.is_missing(),
        } {
            if count / PAGE_ROWS == page {
                shown.push(i);
            }
            count += 1;
        }
    }
    (shown, count.div_ceil(PAGE_ROWS).max(1))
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
    page: usize,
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
            page: 0,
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

    pub(super) fn belongs_to(&self, ws: &Workspace, cx: &gpui::App) -> bool {
        let Some(tab) = ws.tabs.get(ws.active) else {
            return false;
        };
        let view_present = |view: &Entity<Explorer>| {
            tab.panes
                .iter()
                .any(|p| p.view.entity_id() == view.entity_id())
        };
        if !view_present(&self.left_view) {
            return false;
        }
        if let Some(right) = &self.right_view {
            return view_present(right)
                && self.left_view.read(cx).current_path() == Some(self.left_path.as_path())
                && right.read(cx).current_path() == Some(self.right_path.as_path());
        }
        true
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
        self.rows.clear();
        self.page = 0;
        let current = stop.clone();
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
                        let ac = a
                            .canonicalize()
                            .map_err(|e| e.to_string())?
                            .to_string_lossy()
                            .to_lowercase();
                        let bc = b
                            .canonicalize()
                            .map_err(|e| e.to_string())?
                            .to_string_lossy()
                            .to_lowercase();
                        if Path::new(&ac).starts_with(&bc) || Path::new(&bc).starts_with(&ac) {
                            return Err(l("sync_separate_roots"));
                        }
                    }
                    let (lm, lt) = l_ep.scan(&hub, &stop)?;
                    let (rm, rt) = r_ep.scan(&hub, &stop)?;
                    let rows = diff_maps(&lm, &rm);
                    Ok::<_, String>((rows, lt || rt))
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                if !Arc::ptr_eq(&s.stop, &current) {
                    return;
                }
                s.scanning = false;
                if current.load(Ordering::Relaxed) {
                    s.status = l("sync_cancelled");
                    s.rows.clear();
                    cx.notify();
                    return;
                }
                match res {
                    Ok((mut rows, truncated)) => {
                        for r in &mut rows {
                            r.applies_preset(s.preset);
                        }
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
        if self.running {
            return;
        }
        self.preset = preset;
        self.page = 0;
        for row in &mut self.rows {
            row.applies_preset(preset);
        }
        cx.notify();
    }

    fn execute(&mut self, cx: &mut Context<Self>) {
        if self.running || self.scanning || self.truncated {
            return;
        }
        let (shown, _) = page_indices(&self.rows, self.filter, self.page);
        let plan: Vec<_> = shown
            .iter()
            .filter_map(|i| self.rows[*i].planned())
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
        let progress_stop = stop.clone();
        cx.spawn(async move |_, cx| {
            while let Ok((done, name)) = prog_rx.recv_async().await {
                if weak_prog
                    .update(cx, |s, cx| {
                        if !s.running || !Arc::ptr_eq(&s.stop, &progress_stop) {
                            return;
                        }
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

                    let mut ok = 0usize;
                    let mut errs = Vec::new();
                    for (idx, (rel, target, dir, expected)) in plan.into_iter().enumerate() {
                        if stop.load(Ordering::Relaxed) {
                            errs.push(l("sync_cancelled"));
                            break;
                        }
                        let (src, dst) = if dir == SyncDir::LeftToRight {
                            (&l_ep, &r_ep)
                        } else {
                            (&r_ep, &l_ep)
                        };
                        match transfer_one(&hub, src, dst, &rel, &target, &expected, &sink) {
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
                        for r in &mut s.rows {
                            r.checked = false;
                        }
                    }
                    Ok((ok, errs)) => {
                        s.status = format!(
                            "{} {ok} · {} {}: {}",
                            l("sync_done"),
                            l("sync_failed"),
                            errs.len(),
                            errs[0]
                        );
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
        let (visible, pages) = page_indices(&self.rows, self.filter, self.page);
        let selected_count = visible
            .iter()
            .filter(|i| self.rows[**i].planned().is_some())
            .count();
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
                selected_count > 0 && !self.running && !self.scanning && !self.truncated,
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
                    if s.running {
                        return;
                    }
                    s.page = 0;
                    s.filter = SyncFilter::All;
                    cx.notify();
                }),
            ))
            .child(button(
                "flt-miss",
                l("sync_flt_missing"),
                self.filter == SyncFilter::Missing,
                cx.listener(|s, _, _, cx| {
                    if s.running {
                        return;
                    }
                    s.page = 0;
                    s.filter = SyncFilter::Missing;
                    cx.notify();
                }),
            ))
            .child(button(
                "flt-upd",
                l("sync_flt_updates"),
                self.filter == SyncFilter::Updates,
                cx.listener(|s, _, _, cx| {
                    if s.running {
                        return;
                    }
                    s.page = 0;
                    s.filter = SyncFilter::Updates;
                    cx.notify();
                }),
            ))
            .when(pages > 1, |d| {
                d.child(button(
                    "page-prev",
                    "‹",
                    false,
                    cx.listener(|s, _, _, cx| {
                        if !s.running {
                            s.page = s.page.saturating_sub(1);
                            cx.notify()
                        }
                    }),
                ))
                .child(format!("{}/{}", self.page + 1, pages))
                .child(button(
                    "page-next",
                    "›",
                    false,
                    cx.listener(move |s, _, _, cx| {
                        if !s.running {
                            s.page = (s.page + 1).min(pages - 1);
                            cx.notify()
                        }
                    }),
                ))
            })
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
            for idx in visible {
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
                                if s.running {
                                    return;
                                }
                                let Some(r) = s.rows.get_mut(idx) else {
                                    return;
                                };
                                if r.dir == SyncDir::Skip {
                                    r.dir = if r.left.is_some() {
                                        SyncDir::LeftToRight
                                    } else {
                                        SyncDir::RightToLeft
                                    };
                                    r.checked = true;
                                } else {
                                    r.checked = !r.checked;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(theme::type_dense(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(if row.is_missing() {
                                    row.rel.clone()
                                } else {
                                    format!("{} · {}.arke-copy", row.rel, l("copy_as"))
                                }),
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
                                if s.running {
                                    return;
                                }
                                let Some(r) = s.rows.get_mut(idx) else {
                                    return;
                                };
                                r.dir = match r.dir {
                                    SyncDir::LeftToRight if r.right.is_some() => {
                                        SyncDir::RightToLeft
                                    }
                                    SyncDir::Skip if r.left.is_none() => SyncDir::RightToLeft,
                                    SyncDir::Skip => SyncDir::LeftToRight,
                                    _ => SyncDir::Skip,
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
    fn execute_matches_filtered_page() {
        let mut left = BTreeMap::new();
        let mut right = BTreeMap::new();
        for n in 0..501 {
            left.insert(
                format!("f{n}"),
                FileMeta {
                    size: 1,
                    modified: None,
                },
            );
        }
        right.insert(
            "f1".into(),
            FileMeta {
                size: 3,
                modified: None,
            },
        );
        let mut r = diff_maps(&left, &right);
        for row in &mut r {
            row.applies_preset(SyncPreset::LeftToRight)
        }
        assert_eq!(page_indices(&r, SyncFilter::All, 0).0.len(), 500);
        assert_eq!(page_indices(&r, SyncFilter::All, 1).0.len(), 1);
        let update = page_indices(&r, SyncFilter::Updates, 0).0[0];
        assert!(r[update].planned().is_none());
        r[update].checked = true;
        assert_eq!(r[update].planned().unwrap().1, "f1.arke-copy");
        assert!(!page_indices(&r, SyncFilter::Missing, 0).0.contains(&update));
        assert!(!valid_segment("..") && !valid_segment("a:b") && !valid_segment("NUL"));
    }
    #[test]
    fn diff_detects_missing_and_newer() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let t1 = t0 + Duration::from_secs(60);
        let mut l = BTreeMap::new();
        let mut r = BTreeMap::new();
        l.insert(
            "only_l.txt".into(),
            FileMeta {
                size: 10,
                modified: Some(t0),
            },
        );
        l.insert(
            "same.txt".into(),
            FileMeta {
                size: 5,
                modified: Some(t0),
            },
        );
        r.insert(
            "same.txt".into(),
            FileMeta {
                size: 5,
                modified: Some(t0),
            },
        );
        l.insert(
            "upd.txt".into(),
            FileMeta {
                size: 8,
                modified: Some(t1),
            },
        );
        r.insert(
            "upd.txt".into(),
            FileMeta {
                size: 8,
                modified: Some(t0),
            },
        );
        r.insert(
            "only_r.txt".into(),
            FileMeta {
                size: 3,
                modified: Some(t0),
            },
        );
        let rows = diff_maps(&l, &r);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter().find(|x| x.rel == "only_l.txt").unwrap().kind,
            DiffKind::OnlyLeft
        );
        assert_eq!(
            rows.iter().find(|x| x.rel == "upd.txt").unwrap().kind,
            DiffKind::LeftNewer
        );
        assert_eq!(
            rows.iter().find(|x| x.rel == "only_r.txt").unwrap().kind,
            DiffKind::OnlyRight
        );
    }
}
