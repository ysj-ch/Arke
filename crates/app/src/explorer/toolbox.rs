//! Start the optional local toolbox outside the file manager process. No shell
//! command is constructed here. History is sent on a private stdin pipe only.
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rust_i18n::t;

use super::{AppEvent, Explorer, spawn_thread};

fn helper(dir: &Path) -> std::io::Result<Command> {
    arke_core::network_policy::check(dir)?;
    let exe = std::env::current_exe()?.with_file_name("ArkeTools.exe");
    let mut command = Command::new(&exe);
    if let Some(base) = exe.parent() {
        command.current_dir(base);
    }
    Ok(command)
}

pub(super) fn record(dir: &Path, line: &str) {
    if !arke_core::network_policy::active().is_some_and(|p| p.command_history)
        || line.len() > 2048
        || arke_core::remote::is_remote(dir)
    {
        return;
    }
    let Ok(mut cmd) = helper(dir) else { return };
    if let Ok(mut child) = cmd.arg("--record").arg(dir).stdin(Stdio::piped()).spawn() {
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(line.as_bytes());
        }
        let _ = child.wait();
    }
}

impl Explorer {
    pub(crate) fn panel_peer(&self) -> Option<&Path> {
        self.pane.peer.as_deref()
    }
    pub(crate) fn panel_selection(&self) -> (Vec<PathBuf>, String) {
        let files = if self.selection.is_empty() || self.on_remote() {
            Vec::new()
        } else {
            self.menu_targets()
                .into_iter()
                .take(32)
                .map(|(p, _)| p)
                .collect()
        };
        (files, self.query.chars().take(512).collect())
    }
    pub(crate) fn panel_obscured(&self) -> bool {
        self.context_menu.open.is_some()
    }
    pub(crate) fn panel_notice(&self, notice: &str) {
        let _ = self
            .events_tx
            .send(AppEvent::Notice(Err(notice.to_owned())));
    }

    pub(super) fn open_tools(&self, targets: &[(PathBuf, bool)], history: bool) {
        let fail = || AppEvent::Notice(Err(t!("error.tools_unavailable").into_owned()));
        let dir = match (history, targets) {
            (false, [(folder, true)]) => Some(folder.as_path()),
            _ => self.current_path().or_else(|| targets.first()?.0.parent()),
        };
        let Some(dir) = dir.filter(|d| {
            !arke_core::remote::is_remote(d)
                && arke_core::network_policy::active().is_some_and(|p| p.tools)
        }) else {
            let _ = self.events_tx.send(fail());
            return;
        };
        let dir = dir.to_path_buf();
        let paths: Vec<_> = targets.iter().take(32).map(|(p, _)| p.clone()).collect();
        let tx = self.events_tx.clone();
        spawn_thread("local-tools", move || {
            let launch = || {
                let mut cmd = helper(&dir)?;
                cmd.arg(if history { "--history" } else { "--open" })
                    .arg(&dir);
                for path in paths {
                    arke_core::network_policy::check(&path)?;
                    cmd.arg(path);
                }
                cmd.spawn()
            };
            if launch().is_err() {
                let _ = tx.send(fail());
            }
        });
    }
}
