//! Native per-user setup, settings and Explorer recovery entry points.
use crate::{
    native_ui::{button, l},
    text_input::TextInput,
    theme,
};
use arke_native::{
    MODES,
    install::{self, Options},
};
use gpui::{AnyElement, App, Context, Entity, Window, div, prelude::*, px, size};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
use windows::Win32::{System::Com::*, UI::Shell::*};
use windows::core::{HSTRING, Interface, PCWSTR};
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Install,
    Settings,
    Uninstall,
    Restore,
}
fn link(dir: &Path, name: &str, target: &Path, args: &str) -> windows::core::Result<()> {
    // A COM apartment is initialized by the installation thread.
    unsafe {
        let obj: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let path = HSTRING::from(target.as_os_str());
        let arg = HSTRING::from(args);
        obj.SetPath(PCWSTR(path.as_ptr()))?;
        obj.SetArguments(PCWSTR(arg.as_ptr()))?;
        let out = HSTRING::from(dir.join(name).as_os_str());
        let store: IPersistFile = obj.cast()?;
        store.Save(PCWSTR(out.as_ptr()), true)?;
    }
    Ok(())
}
fn known(id: &windows::core::GUID) -> windows::core::Result<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = p.to_string();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(PathBuf::from(path?))
    }
}
fn registration(o: &Options, remove: bool) -> anyhow::Result<()> {
    let dir = install::app()?;
    let menu = known(&FOLDERID_Programs)?;
    let desk = known(&FOLDERID_Desktop)?;
    let targets = [
        dir.join("arke.exe"),
        dir.join("ArkeSettings.exe"),
        install::programs()?.join("Arke-YSJ-Recovery/Recovery.exe"),
    ];
    let paths = [
        menu.join(install::LINKS[0]),
        menu.join(install::LINKS[1]),
        menu.join(install::LINKS[2]),
        desk.join(install::LINKS[0]),
    ];
    let backup = paths.iter().map(fs::read).collect::<Vec<_>>();
    let result = (|| {
        if remove {
            for p in &paths {
                if p.is_file() {
                    fs::remove_file(p)?
                }
            }
        } else {
            fs::create_dir_all(&menu)?;
            for (i, target) in targets.iter().enumerate() {
                link(
                    &menu,
                    install::LINKS[i],
                    target,
                    if i == 2 { "--restore" } else { "" },
                )?
            }
            if o.flags[4] {
                link(&desk, install::LINKS[0], &targets[0], "")?
            }
        }
        install::registry(remove)
    })();
    if result.is_err() {
        for (p, old) in paths.iter().zip(backup) {
            match old {
                Ok(data) => {
                    let _ = arke_native::atomic(p, &data);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let _ = fs::remove_file(p);
                }
                _ => (),
            }
        }
    }
    result
}
fn perform(mode: Mode, o: &Options) -> anyhow::Result<()> {
    let _cfg = o.config()?;
    let exe = install::app()?.join("arke.exe");
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    com.ok()?;
    let result = (|| {
        match mode {
            Mode::Install => {
                let bytes = install::unpack(&std::env::current_exe()?)?;
                install::stop()?;
                install::install(&install::programs()?, &bytes, o, || registration(o, false))?;
                Command::new(exe).spawn()?;
            }
            Mode::Settings => {
                install::stop()?;
                install::change(o)?;
                Command::new(exe).spawn()?;
            }
            Mode::Uninstall => {
                install::stop()?;
                install::restore()?;
                install::uninstall(&install::programs()?)?;
                registration(o, true)?;
            }
            Mode::Restore => install::restore()?,
        }
        Ok(())
    })();
    unsafe { CoUninitialize() };
    result
}
fn verify(exe: &Path, target: &Path, default: usize) -> anyhow::Result<()> {
    let bytes = install::unpack(exe)?;
    fs::create_dir(target)?;
    let o = Options::load(None, default);
    install::install(target, &bytes, &o, || Ok(()))?;
    fs::write(
        target.join("verified.txt"),
        format!("{} {}", install::VERSION, MODES[default]),
    )?;
    Ok(())
}
pub(crate) fn entry(args: &[String]) -> Option<ExitCode> {
    let path = std::env::current_exe().ok()?;
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let root = install::programs().ok()?;
    let recovery = root.join("Arke-YSJ-Recovery");
    let in_recovery = path.parent() == Some(recovery.as_path());
    let status = |ok| {
        if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    };
    if in_recovery && name == "arke.exe" {
        return Some(status(install::launch(args).is_ok()));
    }
    let cap = install::trailer(&path);
    let mode = if let Some(default) = cap {
        if args.get(1).is_some_and(|a| a == "--verify") {
            return Some(status(
                args.len() == 3 && verify(&path, Path::new(&args[2]), default).is_ok(),
            ));
        }
        Mode::Install
    } else if name == "arkesettings.exe" && path.parent() == Some(root.join("Arke-YSJ").as_path()) {
        Mode::Settings
    } else if name == "recovery.exe" && in_recovery {
        if args.get(1).is_some_and(|a| a == "--uninstall") {
            Mode::Uninstall
        } else {
            Mode::Restore
        }
    } else {
        return None;
    };
    let file = root.join("Arke-YSJ/network.ini");
    let raw = fs::read_to_string(file).ok();
    let opts = Options::load(raw.as_deref(), cap.unwrap_or(install::max()));
    rust_i18n::set_locale("zh-CN");
    let app = gpui_platform::application().with_assets(crate::assets::Assets);
    app.run(move |cx| {
        crate::platform::sys::sync_ui_settings(cx);
        crate::text_input::bind_keys(cx);
        let bounds = gpui::Bounds::centered(
            None,
            size(
                px(680.),
                px(if matches!(mode, Mode::Restore | Mode::Uninstall) {
                    290.
                } else {
                    655.
                }),
            ),
            cx,
        );
        let opened = cx.open_window(
            gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Arke".into()),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(440.), px(220.))),
                ..Default::default()
            },
            move |w, cx| {
                w.activate_window();
                cx.new(|cx| Wizard::new(opts, mode, cx))
            },
        );
        if opened.is_err() {
            cx.quit()
        }
    });
    Some(ExitCode::SUCCESS)
}
struct Wizard {
    opts: Options,
    mode: Mode,
    trusted: Entity<TextInput>,
    busy: bool,
    note: String,
    done: bool,
}
impl Wizard {
    fn new(opts: Options, mode: Mode, cx: &mut Context<Self>) -> Self {
        let trusted = cx.new(|cx| {
            let mut field = TextInput::new("CIDR", cx).key_stop();
            field.set_text(opts.trusted.clone(), cx);
            field
        });
        Self {
            opts,
            mode,
            trusted,
            busy: false,
            note: String::new(),
            done: false,
        }
    }
    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.done {
            w.remove_window();
            cx.quit();
            return;
        }
        self.opts.trusted = self.trusted.read(cx).text().trim().to_owned();
        let opts = self.opts.clone();
        let mode = self.mode;
        self.busy = true;
        self.note = l("loading");
        cx.notify();
        cx.spawn(async move |s, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { perform(mode, &opts).map_err(|e| format!("{e:#}")) })
                .await;
            let _ = s.update(cx, |s, cx| {
                s.busy = false;
                match outcome {
                    Ok(()) => {
                        s.done = true;
                        s.note = l("done")
                    }
                    Err(e) => s.note = e,
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn mark(
        &self,
        id: &'static str,
        active: bool,
        cb: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        button(
            id,
            format!("{}   {}", if active { "✓" } else { "○" }, l(id)),
            active,
            cb,
        )
    }
    fn choices(&self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap(theme::s_8());
        let mut modes = div().flex().flex_wrap().gap(theme::s_4());
        for (i, key) in MODES.iter().copied().enumerate().take(install::max() + 1) {
            modes = modes.child(button(
                key,
                l(key),
                self.opts.mode == i,
                cx.listener(move |s, _, _, cx| {
                    if !s.busy {
                        s.opts.mode = i;
                        cx.notify()
                    }
                }),
            ));
        }
        col = col
            .child(theme::type_card_heading(div().child(l("network"))))
            .child(modes)
            .child(theme::type_caption(
                div()
                    .text_color(theme::text_muted())
                    .child(l(["offtip", "lantip", "manualtip"][self.opts.mode])),
            ));
        if self.opts.mode == 1 {
            col = col.child(crate::net_dialog::field(&self.trusted, w, cx))
        }
        let mut features = div().flex().flex_wrap().gap(theme::s_4());
        for key in [
            "search", "files", "preview", "projects", "disk", "sync", "commands", "remote",
            "serial", "resource",
        ] {
            if key == "remote" && self.opts.mode != 2 {
                continue;
            }
            features = features.child(self.mark(
                key,
                self.opts.has(key),
                cx.listener(move |s, _, _, cx| {
                    if !s.busy {
                        s.opts.toggle(key);
                        cx.notify()
                    }
                }),
            ));
        }
        col = col
            .child(theme::type_card_heading(div().child(l("components"))))
            .child(features);
        let mut flags = div().flex().flex_wrap().gap(theme::s_4());
        for (i, key) in ["api", "warm", "admin", "remember", "desktop"]
            .into_iter()
            .enumerate()
        {
            if i == 4 && self.mode != Mode::Install
                || i == 3 && !self.opts.has("commands")
                || i == 1 && self.opts.mode != 2
            {
                continue;
            }
            flags = flags.child(self.mark(
                key,
                self.opts.flags[i],
                cx.listener(move |s, _, _, cx| {
                    if !s.busy {
                        s.opts.flags[i] = !s.opts.flags[i];
                        cx.notify()
                    }
                }),
            ));
        }
        col = col
            .child(theme::type_card_heading(div().child(l("options"))))
            .child(flags);
        let mut assoc = div().flex().flex_wrap().gap(theme::s_4());
        for (i, key) in ["explorer", "takeover", "win_e", "keep"]
            .into_iter()
            .enumerate()
        {
            if i == 3 && !self.opts.upgrade {
                continue;
            }
            assoc = assoc.child(button(
                key,
                l(key),
                self.opts.folders == i,
                cx.listener(move |s, _, _, cx| {
                    if !s.busy {
                        s.opts.folders = i;
                        cx.notify()
                    }
                }),
            ))
        }
        col.child(theme::type_card_heading(div().child(l("folders"))))
            .child(assoc)
            .child(theme::type_caption(
                div().text_color(theme::text_muted()).child(l("tip")),
            ))
            .into_any_element()
    }
}
impl Render for Wizard {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, button_label) = match self.mode {
            Mode::Install => ("install", "start"),
            Mode::Settings => ("options", "restart"),
            Mode::Uninstall => ("uninstall", "uninstall"),
            Mode::Restore => ("restore", "restore"),
        };
        let mut page = div()
            .id("settings-page")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0();
        if matches!(self.mode, Mode::Restore | Mode::Uninstall) {
            page = page.child(l("restore_info"))
        } else {
            page = page.child(self.choices(w, cx))
        }
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_8())
            .child(div().flex_1())
            .when(!self.busy && !self.done, |d| {
                d.child(button("cancel", l("cancel"), false, |_, _, cx| cx.quit()))
            })
            .child(button(
                "submit",
                l(if self.done { "close" } else { button_label }),
                true,
                cx.listener(|s, _, w, cx| s.submit(w, cx)),
            ));
        use crate::theme::UiFont as _;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::paper())
            .text_color(theme::text())
            .ui_font()
            .p(theme::s_16())
            .gap(theme::s_12())
            .child(theme::type_page_title(div().child(format!(
                "{}   ·   {}",
                l(title),
                install::VERSION
            ))))
            .child(page)
            .when(!self.note.is_empty(), |d| {
                d.child(theme::type_caption(
                    div()
                        .text_color(if self.done || self.busy {
                            theme::signal()
                        } else {
                            theme::danger()
                        })
                        .child(self.note.clone()),
                ))
            })
            .child(bar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn render_setup_and_apply_choices_without_installing(cx: &mut gpui::TestAppContext) {
        rust_i18n::set_locale("en");
        cx.update(crate::text_input::bind_keys);
        let (view, cx) =
            cx.add_window_view(|_, cx| Wizard::new(Options::load(None, 2), Mode::Install, cx));
        cx.run_until_parked();
        for mode in 0..=install::max() {
            view.update(cx, |s, cx| {
                s.opts.mode = mode;
                s.opts.toggle("remote");
                s.opts.toggle("serial");
                cx.notify()
            });
            cx.run_until_parked();
        }
        for mode in [Mode::Restore, Mode::Uninstall, Mode::Settings] {
            view.update(cx, |s, cx| {
                s.mode = mode;
                cx.notify()
            });
            cx.run_until_parked();
        }
    }
}
