//! Nitor — керування RGB-прожекторами через uDMX та інші DMX-інтерфейси.
//!
//! `nitor [--config шлях] [--check] [--reset-pin] [-v]`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod already;
mod app;
mod art;
mod audio;
mod core;
mod dialogs;
mod hotkeys;

mod logging;
mod menus;
mod midi;
mod os2l;
mod paths;
mod remote;
mod screen;
mod splash;

mod ui_main;
mod update;

mod winshell;

use std::path::PathBuf;
use std::time::Duration;

use app::{Act, App, TextOp};

struct Args {
    config: PathBuf,
    check: bool,
    reset_pin: bool,
    install_winusb: bool,
    verbose: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a =
        Args { config: paths::config_path(), check: false, reset_pin: false, install_winusb: false, verbose: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => a.config = it.next().map(PathBuf::from).ok_or("--config потребує шляху")?,
            "--check" => a.check = true,
            "--reset-pin" => a.reset_pin = true,
            // запускає сама програма з правами адміністратора (кнопка «Встановити драйвер»)
            "--install-winusb" => a.install_winusb = true,
            "-v" | "--verbose" => a.verbose = true,
            "-h" | "--help" => {
                return Err("Nitor — керування RGB-прожекторами через DMX\n\n\
                     nitor [--config шлях/до/config.json] [--check] [--reset-pin] [-v]\n\n  \
                     --config  файл налаштувань (типово %LOCALAPPDATA%\\Nitor\\config.json)\n  \
                     --check   перевірити підключення uDMX\n  \
                     --reset-pin  скинути PIN і вийти з режиму оператора\n  \
                     -v        докладний журнал"
                    .into());
            }
            other => return Err(format!("невідомий параметр {other}")),
        }
    }
    Ok(a)
}

#[cfg(windows)]
fn attach_console() {
    // програма без консолі; для --check і --help показуємо текст у консолі, з якої її запустили
    unsafe extern "system" {
        fn AttachConsole(pid: u32) -> i32;
    }
    unsafe {
        AttachConsole(u32::MAX);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(text) => {
            attach_console();
            println!("{text}");
            std::process::exit(2);
        }
    };
    if args.check {
        attach_console();
        let (lines, code) = nitor_core::outputs::check_udmx();
        for l in lines {
            println!("{l}");
        }
        std::process::exit(code);
    }
    if args.install_winusb {
        logging::init(paths::log_path(), args.verbose);
        match winshell::install_winusb() {
            Ok(()) => log::info!("Драйвер WinUSB для uDMX встановлено"),
            Err(e) => {
                log::error!("Драйвер WinUSB не встановлено: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.reset_pin {
        attach_console();
        // запущена програма перезаписала б файл своїми налаштуваннями
        let Some(_guard) = winshell::single_instance() else {
            println!("Спершу закрийте Nitor, потім повторіть команду.");
            std::process::exit(1);
        };
        let mut e = nitor_core::Engine::load(&args.config);
        e.pin = None;
        e.operator = false;
        match e.save(0.0) {
            Ok(()) => println!("PIN скинуто, режим оператора вимкнено."),
            Err(err) => {
                println!("Не вдалося зберегти налаштування: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    // попередження про другу копію — окремо, для знімка екрана в CI
    if std::env::var_os("NITOR_SCREENSHOT_ALREADY").is_some() {
        already::run();
        return;
    }
    // одна копія програми: друга показує попередження
    let Some(_guard) = winshell::single_instance() else {
        winshell::set_app_id();
        already::run();
        return;
    };
    winshell::set_app_id();
    let t0 = std::time::Instant::now();
    // перевірка оновлень — якнайраніше: від неї залежить, яким буде перше вікно
    let updater = update::Updater::new();
    // вікно запуску потрібне лише тоді, коли є оновлення; у режимі знімка екрана — одразу вікно програми
    let with_splash = (std::env::var_os("NITOR_SCREENSHOT").is_none()
        || std::env::var_os("NITOR_SCREENSHOT_SPLASH").is_some())
        && std::env::var_os("NITOR_NO_SPLASH").is_none();
    logging::init(paths::log_path(), args.verbose);
    log::info!("Nitor {} запускається, налаштування: {}", nitor_core::VERSION, args.config.display());
    std::panic::set_hook(Box::new(|info| log::error!("Збій: {info}")));
    updater.start();

    let engine = nitor_core::Engine::load(&args.config);
    let core = core::Core::start(engine);
    // Розмір вікна не змінюється після появи: Windows на мить розтягує старий кадр на новий
    // розмір. Тому вікно одразу створюється таким, яким воно буде: головним або вікном запуску
    // (якщо вже відомо, що є оновлення). Недовго чекаємо на перевірку тут; решту очікування
    // бере перший кадр, поки вікно ще приховане (див. `App::boot_gate`).
    let area = winshell::work_area();
    let main_size = splash::main_size(area.map(|r| r.size()));
    let mut splash_now = false;
    if with_splash {
        while !updater.info().checked && t0.elapsed() < Duration::from_millis(600) {
            std::thread::sleep(Duration::from_millis(15));
        }
        let u = updater.info();
        splash_now = u.checked && update::decide(&u, f64::MAX, false) != update::SplashPhase::Open;
    }

    let icon = image::load_from_memory(include_bytes!("../../../assets/icon.ico"))
        .ok()
        .map(|i| i.into_rgba8())
        .map(|i| egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() });
    let mut viewport = egui::ViewportBuilder::default().with_title("Nitor").with_app_id("Nitor");
    let splash_h = splash::splash_height(&updater.info());
    viewport = if splash_now {
        viewport.with_inner_size([splash::WIDTH, splash_h]).with_decorations(false).with_resizable(false)
    } else {
        // своя панель вікна (як у вікні запуску й інсталятора); одразу на весь екран.
        // Не `with_maximized`: розгортання під час створення показує вікно ще до першого кадру (білий
        // спалах на весь екран) і з анімацією розгортання. Тому вікно одразу займає всю робочу область,
        // eframe показує його вже намальованим, а «розгорнуто» стає після появи — без зміни розміру
        let v = viewport
            .with_min_inner_size([900.0_f32.min(main_size.x), 600.0_f32.min(main_size.y)])
            .with_decorations(false);
        match area {
            Some(r) => v.with_inner_size(r.size()).with_position(r.min),
            None => v.with_inner_size(main_size).with_maximized(true),
        }
    };
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    // по центру — лише вікно запуску чи вікно без відомої робочої області; головне вже стоїть на своєму місці
    let centered = splash_now || area.is_none();
    let mut options = eframe::NativeOptions { viewport, persist_window: false, centered, ..Default::default() };
    nitor_ui::render::set_renderer(&mut options);
    let core2 = core.clone();
    let updater2 = updater.clone();
    let result = eframe::run_native(
        "Nitor",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            nitor_ui::theme::install_fonts(&cc.egui_ctx);
            nitor_ui::theme::apply(&cc.egui_ctx);
            let mut app = App::new(core2, updater2);
            if splash_now {
                app.splash = Some(splash::Splash::new(t0, splash_h));
            } else if with_splash {
                app.boot = Some(t0);
            }
            if !splash_now && area.is_some() {
                app.maximize_later = Some(main_size);
            }
            winshell::listen_show(app.show_request.clone(), cc.egui_ctx.clone());
            winshell::listen_quit(app.quit_request.clone(), cc.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        log::error!("Не вдалося відкрити вікно: {e}");
    }
    // програма завершується: світло гасне (крім перезапуску для оновлення)
    let updating = updater.info().status == update::Status::Restarting;
    core.shutdown(!updating);
    log::info!("Nitor завершено");
}

/// Скільки секунд після попереднього Esc (знятий вибір, закрите вікно) Esc не питає про кінець редагування вигляду.
const ESC_REPEAT_DELAY: f64 = 0.6;

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.refresh();
        // «Зменшити рух»: вбудовані анімації egui (поява вікон, списків) теж миттєві
        let want = if self.reduce_motion() { 0.0 } else { nitor_ui::theme::ANIMATION_TIME };
        if ctx.style().animation_time != want {
            ctx.style_mut(|s| s.animation_time = want);
        }
        // згорнуте вікно чи нова розкладка (відновили, змінили розмір): елементи одразу на нових місцях.
        // Інакше після згортання підсвітки, плитки й повідомлення «доїжджали» з місць крихітного вікна
        let size = ctx.screen_rect().size();
        let snap = ctx.input(|i| i.viewport().minimized == Some(true)) || self.last_size != size;
        self.last_size = size;
        nitor_ui::anim::set_snap(snap);
        if snap {
            ctx.clear_animations();
        }
        self.flash_release(ctx);
        self.audio_tick();
        self.screen_tick();
        self.midi_tick(ctx);
        self.os2l_tick();
        self.remote_tick();
        self.pending_menu = None;

        // інсталятор оновлення запущено — програма завершується, світло не гасне
        if self.updater.info().status == update::Status::Restarting && !self.quitting {
            log::info!("Оновлення: перезапуск");
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.quit_request.swap(false, std::sync::atomic::Ordering::Relaxed) {
            log::info!("Інсталятор просить завершити роботу");
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.show_request.swap(false, std::sync::atomic::Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if !self.boot_gate(ctx) {
            return;
        }
        self.maximize_after_show(ctx, frame);
        if self.splash.is_some() {
            if !self.splash_frame(ctx) {
                self.screenshot(ctx);
                return;
            }
            self.splash = None;
            self.open_main_window(ctx);
        }
        if !self.main_window_ready(ctx) {
            return;
        }
        // масштаб із «Доступності»; Ctrl+«+»/«−» egui вимкнено, щоб масштаб був лише один
        let zoom = if self.v.prefs.zoom == 0.0 { 1.0 } else { self.v.prefs.zoom };
        if (ctx.zoom_factor() - zoom).abs() > 1e-3 {
            ctx.options_mut(|o| o.zoom_with_keyboard = false);
            ctx.set_zoom_factor(zoom);
        }

        // закриття вікна (хрестик, Alt+F4) — лише після підтвердження
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_close();
        }

        self.text_ops(ctx);
        self.window_edges(ctx);
        self.title_bar(ctx);
        if self.v.operator {
            self.operator_layout(ctx);
        } else {
            self.main_layout(ctx);
        }
        self.os2l_lan_question();
        self.dialogs(ctx);
        // вікно закрилося — фокус назад на елемент, з якого його відкрили (для роботи з клавіатури)
        let open = self.any_dialog();
        if !open {
            if self.dialog_was {
                if let Some(id) = self.focus_back.take() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            } else {
                self.focus_back = ctx.memory(|m| m.focused());
            }
        }
        self.dialog_was = open;
        self.hotkeys(ctx);
        // права кнопка на знаку «?» — його меню, а не меню розділу під ним
        if ctx.data_mut(|d| d.remove_temp::<bool>(nitor_ui::widgets::help_menu_id())).is_some() {
            self.pending_menu = None;
            self.want_menu(menus::help_menu());
        }
        if let Some(items) = self.pending_menu.take() {
            if !items.is_empty() {
                let pos = ctx.input(|i| i.pointer.interact_pos()).unwrap_or_default();
                self.menu = Some(menus::MenuState { pos, items, opened: ctx.input(|i| i.time) });
            }
        }
        self.show_menu(ctx);
        self.flash_popup(ctx);
        self.show_toast(ctx);
        self.screenshot(ctx);
        // живі кольори приладів і DMX-монітор — ~15 разів на секунду; згорнуте вікно малювати
        // нема чого (світло рахує потік рушія), лише раз на секунду перевіряємо стан
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        ctx.request_repaint_after(Duration::from_millis(if minimized { 1000 } else { 66 }));
    }
}

impl App {
    /// Вікно створено на всю робочу область, але не розгорнутим (див. `main`). Коли воно вже показане
    /// (eframe показує його після першого кадру), робимо його розгорнутим: розмір той самий, тож нічого
    /// не смикається; потім повертаємо розмір для «Відновити» (1400×900, а не весь екран).
    fn maximize_after_show(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(size) = self.maximize_later else { return };
        if self.splash.is_some() {
            self.maximize_later = None; // вікно стало вікном запуску; розгорне `open_main_window`
            return;
        }
        if ctx.cumulative_frame_nr() < 2 {
            return;
        }
        if ctx.input(|i| i.viewport().maximized) != Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            ctx.request_repaint();
            return;
        }
        self.maximize_later = None;
        use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = frame.window_handle() {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                winshell::set_restore_size(w.hwnd.get(), size);
            }
        }
    }

    /// Операції з текстом із контекстного меню поля вводу (через події egui).
    fn text_ops(&mut self, ctx: &egui::Context) {
        let Some((id, op, wait)) = self.pending_text_op.take() else { return };
        if wait > 0 {
            ctx.memory_mut(|m| m.request_focus(id));
            self.pending_text_op = Some((id, op, wait - 1));
            ctx.request_repaint();
            return;
        }
        let ev = match op {
            TextOp::Cut => egui::Event::Cut,
            TextOp::Copy => egui::Event::Copy,
            TextOp::Paste => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(t) => egui::Event::Paste(t),
                Err(_) => {
                    self.toast("Немає доступу до буфера обміну", false);
                    return;
                }
            },
            TextOp::SelectAll => egui::Event::Key {
                key: egui::Key::A,
                physical_key: Some(egui::Key::A),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
        };
        ctx.input_mut(|i| i.events.push(ev));
    }

    fn hotkeys(&mut self, ctx: &egui::Context) {
        if self.settings.as_ref().is_some_and(|s| s.capturing.is_some()) {
            return;
        }
        let now = ctx.input(|i| i.time);
        // у полях введення — своє скасування й виділення
        if ctx.wants_keyboard_input() || self.any_dialog() || self.menu.is_some() {
            self.esc_t = now; // Esc, що закрив вікно чи меню, не просить одразу закінчити редагування вигляду
            return;
        }
        let events: Vec<(egui::Key, egui::Modifiers, bool)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers } => {
                        Some((physical_key.unwrap_or(*key), *modifiers, *repeat))
                    }
                    _ => None,
                })
                .collect()
        });
        for (key, mods, repeat) in events {
            let Some(combo) = hotkeys::combo(key, mods) else { continue };
            let Some(action) = hotkeys::action_for(&self.v.hotkeys, &combo) else {
                // стрілки без прив'язки — перехід між приладами (коли фокус ні на чому: плитка плану й
                // палітра мають на стрілки свої дії)
                if mods.is_none() && ctx.memory(|m| m.focused().is_none()) {
                    self.arrow_select(key);
                }
                continue;
            };
            if repeat && action != "undo" && action != "redo" {
                continue;
            }
            if action == "flash" {
                self.flash_color(app::FLASH_WHITE, app::FlashHold::Key(key));
                continue;
            }
            // Esc під час редагування вигляду — закінчити його (змінений вигляд — з питанням, чи зберегти), але не одразу після
            // іншого Esc: затиснута чи двічі натиснута клавіша не відкриває питання випадково. Програму Esc
            // не закриває (для цього хрестик чи Alt+F4): Esc і Enter підряд не мають гасити світло на виступі.
            if action == "selectNone" {
                let calm = now - self.esc_t > ESC_REPEAT_DELAY;
                self.esc_t = now;
                if self.layout_edit {
                    if calm {
                        self.act(ctx, Act::AskEndLayoutEdit);
                    }
                    continue;
                }
                // Esc на плані — назад до звичайного вигляду (сітка, колір, ефекти)
                if self.v.prefs.plan {
                    if calm {
                        self.set_prefs(|p| p.plan = false);
                    }
                    continue;
                }
            }
            self.run_hotkey(ctx, &action);
        }
    }
}

impl App {
    /// Знімок вікна для перевірки (NITOR_SCREENSHOT=файл.png [NITOR_SCREENSHOT_ACTS=дії]): після кількох
    /// кадрів зберігає вікно у PNG і закривається. Використовується в CI на Windows.
    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = std::env::var_os("NITOR_SCREENSHOT") else { return };
        let frame = ctx.cumulative_frame_nr();
        if frame == 5 {
            if let Ok(acts) = std::env::var("NITOR_SCREENSHOT_ACTS") {
                for a in acts.split(',') {
                    match a {
                        "selectAll" => self.act(ctx, Act::SelectAll),
                        "settings" => self.open_settings(None),
                        "patch" => self.open_settings(Some(dialogs::Tab::Patch)),
                        "keys" => self.open_settings(Some(dialogs::Tab::Keys)),
                        "midi" => self.open_settings(Some(dialogs::Tab::Midi)),
                        "vdj" => self.open_settings(Some(dialogs::Tab::Os2l)),
                        "remote" => self.open_settings(Some(dialogs::Tab::Remote)),
                        "screen" => self.open_settings(Some(dialogs::Tab::Screen)),
                        "libtab" => self.open_settings(Some(dialogs::Tab::Library)),
                        "schedule" => self.open_settings(Some(dialogs::Tab::Schedule)),
                        "about" => self.open_settings(Some(dialogs::Tab::About)),
                        "edit" => self.act(ctx, Act::StartLayoutEdit),
                        "output" => self.open_settings(Some(dialogs::Tab::Output)),
                        "access" => self.open_settings(Some(dialogs::Tab::Access)),
                        "add" => self.open_add(),
                        "library" => {
                            self.open_add();
                            self.lib = Some(dialogs::LibState::new(false));
                        }
                        "props" => {
                            if let Some(f) = self.v.show.fixtures.first() {
                                let id = f.id.clone();
                                self.open_props(&id);
                            }
                        }
                        "close" => self.request_close(),
                        "delete" => self.act(ctx, Act::DeleteSelected),
                        "undo" => self.undo(false),
                        "scene" => {
                            if let Some(name) = self.v.show.scenes.keys().next().cloned() {
                                self.send(nitor_core::Command::RecallScene { name, fade: 0.0 });
                            }
                        }
                        "flash" => {
                            let w = ctx.screen_rect().width();
                            self.flash_cfg =
                                Some(egui::Rect::from_min_size(egui::pos2(w * 0.55, 8.0), egui::vec2(34.0, 34.0)));
                        }
                        "flashmenu" => {
                            let items = self.light_button_menu("flash", "Спалах", egui::Rect::NOTHING);
                            self.menu = Some(menus::MenuState { pos: egui::pos2(500.0, 60.0), items, opened: 0.0 });
                        }
                        "monitor" => self.monitor_open = true,
                        "menu" => {
                            let items = self.general_menu();
                            self.menu = Some(menus::MenuState { pos: egui::pos2(500.0, 300.0), items, opened: 0.0 });
                        }
                        _ => {}
                    }
                }
            }
        }
        // вікно запуску знімаємо, коли перевірка оновлень завершилась (або за 25 с)
        let waiting = self
            .splash
            .as_ref()
            .is_some_and(|s| !self.updater.info().checked && s.t0.elapsed() < std::time::Duration::from_secs(25));
        if waiting {
            self.shot_frame = None;
        } else if self.shot_frame.is_none() {
            self.shot_frame = Some((frame + 20).max(40));
        }
        if frame >= 40 && self.shot_frame == Some(frame) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                let _ = buf.save(std::path::PathBuf::from(&path));
            }
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nitor_core::{Command, Engine};

    #[test]
    fn operator_keys_do_not_edit() {
        let mut e = Engine::new();
        e.output_cfg = nitor_core::outputs::OutputConfig::None;
        let spec = nitor_core::engine::ProfileSpec::named("RGB (3 кан.)");
        e.handle(Command::AddFixture { spec, name: "".into(), address: 1, count: 3 }, 0.0).unwrap();
        e.operator = true;
        let mut app = App::new(core::Core::start(e), update::Updater::new());
        let ctx = egui::Context::default();
        let press = |app: &mut App, key, modifiers| {
            // і відпускання: без нього egui вважає друге натискання автоповтором
            let events = [true, false].map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            });
            let _ = ctx.run(egui::RawInput { events: events.into(), ..Default::default() }, |ctx| app.hotkeys(ctx));
        };
        use egui::{Key, Modifiers};

        press(&mut app, Key::A, Modifiers::COMMAND);
        assert_eq!(app.sel.len(), 3, "вибір оператору лишається");
        press(&mut app, Key::Delete, Modifiers::NONE);
        assert_eq!(app.v.show.fixtures.len(), 3);
        // ці самі дії може викликати й MIDI-контролер
        for id in ["deleteFixtures", "undo", "redo", "settings"] {
            app.run_hotkey(&ctx, id);
            assert_eq!(app.v.show.fixtures.len(), 3, "{id}");
        }
        assert!(app.settings.is_none());
        press(&mut app, Key::B, Modifiers::NONE);
        assert!(app.v.show.blackout, "Blackout оператору лишається");

        assert!(app.send(Command::Operator { on: false, pin: String::new() }));
        press(&mut app, Key::Delete, Modifiers::NONE);
        assert!(app.v.show.fixtures.is_empty());
        app.core.shutdown(false);
    }
}
