//! Nitor-Setup.exe — встановлення й видалення Nitor (права адміністратора не потрібні).
//!
//! * без параметрів — вікно встановлення (ярлики на вибір);
//! * `/S` — тихе встановлення (обидва ярлики; `--no-desktop`, `--no-start-menu`, `--dir <тека>`);
//! * `/update --wait-pid N` — оновлення з програми: дочекатися її завершення, замінити файли, запустити;
//! * `Uninstall.exe` (копія інсталятора в теці програми) або `/uninstall` — вікно видалення;
//!   `/S` — повне видалення без запитань.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod install;
mod sys;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Align, Layout, RichText, Sense, Stroke, vec2};
use install::{APP_EXE, Removal, UNINSTALL_EXE};
use nitor_core::i18n::{self, Lang};
use nitor_core::userdata::Part;
use nitor_core::{Error, t};
use nitor_ui::theme::*;
use nitor_ui::widgets::{self, Kind, btn, icon_btn};

const VERSION: &str = nitor_core::VERSION;

#[derive(Default, Clone)]
struct Args {
    silent: bool,
    update: bool,
    uninstall: bool,
    /// запущено з тимчасової копії деінсталятора
    temp_copy: bool,
    wait_pid: Option<u32>,
    app_dir: Option<PathBuf>,
    no_desktop: bool,
    no_start_menu: bool,
    /// тека встановлення (`--dir`)
    dir: Option<PathBuf>,
    /// тихе видалення: які дані видалити (`scenes,fixtures,profiles,colors,settings`; порожньо — лише програму)
    parts: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.to_ascii_lowercase().as_str() {
            "/s" | "--silent" => a.silent = true,
            "/update" | "--update" => a.update = true,
            "/uninstall" | "--uninstall" => a.uninstall = true,
            "/uninstall-temp" => {
                a.uninstall = true;
                a.temp_copy = true;
            }
            "--wait-pid" => a.wait_pid = it.next().and_then(|p| p.parse().ok()),
            "--app-dir" => a.app_dir = it.next().map(PathBuf::from),
            "--no-desktop" => a.no_desktop = true,
            "--no-start-menu" => a.no_start_menu = true,
            "--dir" => a.dir = it.next().map(PathBuf::from),
            "--parts" => a.parts = Some(it.next().unwrap_or_default()),
            _ => {}
        }
    }
    // копія інсталятора в теці програми — деінсталятор
    let me = std::env::current_exe().ok();
    if me.as_ref().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case(UNINSTALL_EXE)) {
        a.uninstall = true;
    }
    a
}

// --------------------------------------------------------------------- журнал --
fn log_path() -> PathBuf {
    std::env::temp_dir().join("Nitor-install.log")
}

#[derive(Default)]
struct Job {
    heading: String,
    status: String,
    pct: f32,
    log: Vec<String>,
    /// `Some(Ok(текст))` — готово; `Some(Err(текст))` — помилка
    done: Option<Result<String, String>>,
}

type Shared = Arc<Mutex<Job>>;

fn note(job: &Shared, line: impl Into<String>) {
    let line = line.into();
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
        .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
    job.lock().unwrap().log.push(line);
}

/// Крок роботи: `log` — англійською в журнал, `status` — мовою вікна.
fn step(job: &Shared, log: &str, status: &str, pct: f32) {
    note(job, log);
    let mut j = job.lock().unwrap();
    j.status = status.into();
    j.pct = pct;
}

// ---------------------------------------------------------------- встановлення --
#[derive(Clone, Copy)]
struct Shortcuts {
    desktop: bool,
    start_menu: bool,
}

/// `lang` — мова, вибрана у вікні: записується в налаштування програми.
fn run_install(job: &Shared, sc: Shortcuts, app_dir: &Path, lang: Option<Lang>) -> nitor_core::Result<String> {
    note(job, format!("Nitor {VERSION}: installing to {}", app_dir.display()));
    if !install::dir_usable(app_dir) {
        return Err(Error::new(|| {
            t!(
                "У теці {dir} уже є інші файли. Виберіть порожню теку або теку, де вже встановлено Nitor.",
                dir = app_dir.display()
            )
        }));
    }
    let app = install::payload()?;
    let setup = std::fs::read(std::env::current_exe()?)?;
    step(job, "Closing Nitor", t!("Закриття Nitor"), 0.1);
    if !sys::close_app(20) {
        return Err(Error::new(|| t!("Не вдалося закрити Nitor. Закрийте програму й спробуйте ще раз.").into()));
    }
    step(job, "Copying files", t!("Копіювання файлів"), 0.5);
    // інша тека, ніж минулого разу: старі файли програми прибираємо, дані лишаються
    if let Some(old) = sys::installed_dir().filter(|o| o != app_dir && o.join(APP_EXE).exists()) {
        install::remove_program(&old, None);
    }
    install::install_files(app_dir, &app, &setup)?;
    if let Some(l) = lang {
        if let Err(e) = install::write_language(&sys::app_dir(), l.code()) {
            note(job, format!("Language not saved: {e}"));
        }
    }
    let exe = app_dir.join(APP_EXE);
    step(job, "Shortcuts", t!("Ярлики"), 0.75);
    for (want, link) in [(sc.desktop, sys::desktop_link()), (sc.start_menu, sys::start_menu_link())] {
        let Some(link) = link else { continue };
        if want {
            if let Err(e) = sys::write_shortcut(&link, &exe) {
                note(job, format!("Shortcut {}: {e}", link.display()));
            }
        } else if link.exists() {
            let _ = std::fs::remove_file(&link);
        }
    }
    step(job, "Registering in Settings > Apps", t!("Реєстрація в «Параметри → Програми»"), 0.9);
    sys::register(app_dir, &sys::RegInfo { version: VERSION, size_kb: install::installed_size_kb(&app) })?;
    sys::notify_shell();
    step(job, " ", " ", 1.0);
    Ok(t!("Nitor встановлено").into())
}

/// Оновлення з програми: тихо, без вікна; світло не гасне (програма вже завершилась без блекауту).
fn run_update(job: &Shared, pid: Option<u32>) -> nitor_core::Result<()> {
    let app_dir = sys::install_dir();
    note(job, format!("Nitor {VERSION}: updating in {}", app_dir.display()));
    if let Some(pid) = pid {
        sys::wait_pid(pid, 60);
    }
    if !sys::close_app(20) {
        return Err(Error::new(|| t!("Nitor не закрився").into()));
    }
    let app = install::payload()?;
    let setup = std::fs::read(std::env::current_exe().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    install::install_files(&app_dir, &app, &setup)?;
    sys::register(&app_dir, &sys::RegInfo { version: VERSION, size_kb: install::installed_size_kb(&app) })?;
    sys::launch(&app_dir.join(APP_EXE))?;
    note(job, "Updated, Nitor launched");
    Ok(())
}

// ------------------------------------------------------------------- видалення --
fn run_uninstall(job: &Shared, app_dir: &Path, removal: &Removal) -> nitor_core::Result<String> {
    let data_dir = sys::app_dir();
    note(job, format!("Nitor {VERSION}: uninstalling from {}", app_dir.display()));
    step(job, "Closing Nitor", t!("Закриття Nitor"), 0.1);
    if !sys::close_app(20) {
        return Err(Error::new(|| t!("Не вдалося закрити Nitor. Закрийте програму й спробуйте ще раз.").into()));
    }
    step(job, "Desktop and Start menu shortcuts", t!("Ярлики на робочому столі та в меню «Пуск»"), 0.3);
    for link in [sys::desktop_link(), sys::start_menu_link()].into_iter().flatten() {
        if link.exists() {
            match std::fs::remove_file(&link) {
                Ok(()) => note(job, format!("Deleted {}", link.display())),
                Err(e) => note(job, format!("Could not delete {}: {e}", link.display())),
            }
        }
    }
    step(job, "config.json", "config.json", 0.5);
    let me = std::env::current_exe().ok();
    let r = install::uninstall_files(app_dir, &data_dir, removal, me.as_deref())?;
    step(job, "Registration", t!("Реєстрація"), 0.9);
    sys::unregister();
    sys::notify_shell();
    step(job, " ", " ", 1.0);
    if !r.failed.is_empty() {
        for p in &r.failed {
            note(job, format!("Could not delete {}", p.display()));
        }
        return Err(Error::new(|| {
            t!("Деякі файли не вдалося видалити. Видаліть теку вручну: {dir}", dir = app_dir.display())
        }));
    }
    Ok(if !r.data_kept {
        String::new()
    } else if removal == &Removal::ProgramOnly {
        t!(
            "Збережені дані залишилися в теці {dir}. Після повторного встановлення вони з'являться знову.",
            dir = data_dir.display()
        )
    } else {
        t!("Готово. Дані залишено: {parts}.", parts = install::kept_parts(removal).join(", ").to_lowercase())
    })
}

fn part_key(s: &str) -> Option<Part> {
    Some(match s {
        "scenes" => Part::Scenes,
        "fixtures" => Part::Fixtures,
        "profiles" => Part::Profiles,
        "colors" => Part::Colors,
        "settings" => Part::Settings,
        _ => return None,
    })
}

/// Запущений деінсталятор не може видалити сам себе: працюємо з тимчасової копії.
fn relaunch_from_temp(args: &Args, app_dir: &Path) -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let tmp = std::env::temp_dir().join(format!("Nitor-Uninstall-{}.exe", std::process::id()));
    if std::fs::copy(&me, &tmp).is_err() {
        return false;
    }
    let mut cmd = std::process::Command::new(&tmp);
    cmd.arg("/uninstall-temp").arg("--app-dir").arg(app_dir);
    if args.silent {
        cmd.arg("/S");
    }
    if let Some(p) = &args.parts {
        cmd.arg("--parts").arg(p);
    }
    cmd.spawn().is_ok()
}

/// Тимчасова копія деінсталятора видаляє себе після завершення.
fn schedule_self_delete() {
    #[cfg(windows)]
    if let Ok(me) = std::env::current_exe() {
        use std::os::windows::process::CommandExt;
        let cmd = format!("ping 127.0.0.1 -n 3 > nul & del /f /q \"{}\"", me.display());
        let _ = std::process::Command::new("cmd").args(["/C", &cmd]).creation_flags(0x0800_0000).spawn();
    }
}

fn main() {
    let args = parse_args();
    i18n::set_lang(
        install::read_language(&sys::app_dir()).and_then(|c| Lang::from_code(&c)).unwrap_or_else(sys::system_language),
    );
    if args.uninstall {
        let app_dir = args.app_dir.clone().unwrap_or_else(|| {
            std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(sys::app_dir)
        });
        if !args.temp_copy && cfg!(windows) && relaunch_from_temp(&args, &app_dir) {
            return;
        }
        if args.silent {
            let job: Shared = Default::default();
            let removal = match &args.parts {
                None => Removal::WithData(Part::ALL.into_iter().collect()),
                Some(list) if list.trim().is_empty() => Removal::ProgramOnly,
                Some(list) => Removal::WithData(list.split(',').filter_map(|s| part_key(s.trim())).collect()),
            };
            let code = match run_uninstall(&job, &app_dir, &removal) {
                Ok(_) => 0,
                Err(e) => {
                    note(&job, e.log);
                    1
                }
            };
            let _ = std::fs::remove_dir(&app_dir);
            schedule_self_delete();
            std::process::exit(code);
        }
        let code = gui(Mode::Uninstall { app_dir: app_dir.clone() });
        let _ = std::fs::remove_dir(&app_dir);
        schedule_self_delete();
        std::process::exit(code);
    }
    if args.update {
        let job: Shared = Default::default();
        let code = match run_update(&job, args.wait_pid) {
            Ok(()) => 0,
            Err(e) => {
                note(&job, format!("Update failed: {}", e.log));
                // програма вже закрилася заради оновлення — запускаємо ту версію, що є
                let exe = sys::install_dir().join(APP_EXE);
                if exe.exists() {
                    if let Err(e) = sys::launch(&exe) {
                        note(&job, format!("Could not launch Nitor: {e}"));
                    }
                }
                1
            }
        };
        std::process::exit(code);
    }
    if args.silent {
        let job: Shared = Default::default();
        let sc = Shortcuts { desktop: !args.no_desktop, start_menu: !args.no_start_menu };
        let dir = args.dir.clone().unwrap_or_else(sys::install_dir);
        let code = match run_install(&job, sc, &dir, None) {
            Ok(_) => 0,
            Err(e) => {
                note(&job, e.log);
                1
            }
        };
        std::process::exit(code);
    }
    std::process::exit(gui(Mode::Install));
}

// ------------------------------------------------------------------------ вікно --
enum Mode {
    Install,
    Uninstall { app_dir: PathBuf },
}

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Ask,
    Working,
    Done,
    Failed,
}

/// Вікно завжди одного розміру — у встановленні й видаленні, на кожному кроці
/// (зміна розміру на мить розтягує старий кадр). Висота — за найвищим вмістом: видалення з вибором даних.
const SIZE: egui::Vec2 = egui::vec2(600.0, 600.0);

struct Gui {
    mode: Mode,
    phase: Phase,
    job: Shared,
    desktop: bool,
    start_menu: bool,
    with_data: bool,
    parts: BTreeSet<Part>,
    show_log: bool,
    code: Arc<Mutex<i32>>,
    running: bool,
    /// тека встановлення (можна змінити до початку)
    dir: String,
    /// мова вікна й програми
    lang: Lang,
}

fn title(mode: &Mode) -> String {
    match mode {
        Mode::Install => t!("Nitor {v} — встановлення", v = VERSION),
        Mode::Uninstall { .. } => t!("Nitor {v} — видалення", v = VERSION),
    }
}

/// Вибрана в діалозі тека: програма ставиться в підтеку `Nitor`, щоб не змішатися з іншими файлами.
fn with_nitor(p: PathBuf) -> PathBuf {
    if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Nitor")) { p } else { p.join("Nitor") }
}

fn gui(mode: Mode) -> i32 {
    let code = Arc::new(Mutex::new(1));
    let title = title(&mode);
    let icon = image::load_from_memory(include_bytes!("../../../assets/icon.ico"))
        .ok()
        .map(|i| i.into_rgba8())
        .map(|i| egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(&title)
        .with_inner_size(SIZE)
        .with_decorations(false)
        .with_resizable(false);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions { viewport, centered: true, persist_window: false, ..Default::default() };
    nitor_ui::render::set_renderer(&mut options);
    let c = code.clone();
    let r = eframe::run_native(
        &title,
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            nitor_ui::theme::install_fonts(&cc.egui_ctx);
            nitor_ui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(Gui {
                mode,
                phase: Phase::Ask,
                job: Default::default(),
                desktop: true,
                start_menu: true,
                with_data: false,
                parts: Part::ALL.into_iter().collect(),
                show_log: false,
                code: c,
                running: sys::app_running(),
                dir: sys::install_dir().display().to_string(),
                lang: i18n::lang(),
            }))
        }),
    );
    if let Err(e) = r {
        let _ = std::fs::write(log_path(), format!("Could not create the window: {e}\n"));
        return 3;
    }
    *code.lock().unwrap()
}

/// Робота, що виконується у фоновому потоці вікна.
type Task = Box<dyn FnOnce(&Shared) -> nitor_core::Result<String> + Send>;

impl Gui {
    fn start(&mut self, ctx: &egui::Context) {
        self.phase = Phase::Working;
        let job = self.job.clone();
        let code = self.code.clone();
        let ctx = ctx.clone();
        let task: Task = match &self.mode {
            Mode::Install => {
                let sc = Shortcuts { desktop: self.desktop, start_menu: self.start_menu };
                let (dir, lang) = (PathBuf::from(self.dir.trim()), self.lang);
                job.lock().unwrap().heading = t!("Встановлення…").into();
                Box::new(move |j| run_install(j, sc, &dir, Some(lang)))
            }
            Mode::Uninstall { app_dir } => {
                let removal = if self.with_data { Removal::WithData(self.parts.clone()) } else { Removal::ProgramOnly };
                let dir = app_dir.clone();
                job.lock().unwrap().heading = t!("Видалення…").into();
                Box::new(move |j| run_uninstall(j, &dir, &removal))
            }
        };
        std::thread::spawn(move || {
            let r = task(&job);
            if let Err(e) = &r {
                note(&job, e.log.clone());
            }
            let r = r.map_err(|e| e.text);
            *code.lock().unwrap() = if r.is_ok() { 0 } else { 1 };
            job.lock().unwrap().done = Some(r);
            ctx.request_repaint();
        });
    }

    /// Тека встановлення й мова (вікно встановлення, до початку).
    fn install_options(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let w = ui.available_width();
        widgets::field_label(ui, t!("Тека встановлення"));
        ui.add_space(S1);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S2;
            let bw = widgets::text_width(ui, t!("Змінити…"), font(FS_MD)) + 2.0 * S4;
            widgets::input(ui, &mut self.dir, "", w - bw - S2);
            if btn(t!("Змінити…")).show(ui).clicked() {
                let start = PathBuf::from(self.dir.trim());
                let mut dlg = rfd::FileDialog::new().set_title(t!("Тека встановлення"));
                if let Some(parent) = start.parent().filter(|p| p.is_dir()) {
                    dlg = dlg.set_directory(parent);
                }
                if let Some(p) = dlg.pick_folder() {
                    self.dir = with_nitor(p).display().to_string();
                }
            }
        });
        if !install::dir_usable(Path::new(self.dir.trim())) {
            ui.add_space(S1);
            ui.label(
                RichText::new(t!("Виберіть порожню теку або теку, де вже встановлено Nitor."))
                    .size(FS_SM)
                    .color(DANGER),
            );
        }
        ui.add_space(S4);
        widgets::field_label(ui, t!("Мова програми"));
        ui.add_space(S1);
        let opts: Vec<_> = Lang::ALL.into_iter().map(|l| (l, l.name().to_string())).collect();
        if widgets::select(ui, "lang", &mut self.lang, &opts, 240.0) {
            i18n::set_lang(self.lang);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title(&self.mode)));
        }
        ui.add_space(S4);
        widgets::check(ui, &mut self.desktop, t!("Створити ярлик на робочому столі"));
        ui.add_space(S3);
        widgets::check(ui, &mut self.start_menu, t!("Додати ярлик у меню «Пуск»"));
    }
}

impl eframe::App for Gui {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.phase == Phase::Working {
            if let Some(r) = self.job.lock().unwrap().done.clone() {
                self.phase = if r.is_ok() { Phase::Done } else { Phase::Failed };
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.phase == Phase::Ask {
            self.running = sys::app_running();
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        }
        // закриття під час роботи — не перериваємо
        if ctx.input(|i| i.viewport().close_requested()) && self.phase == Phase::Working {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let install = matches!(self.mode, Mode::Install);
        let job = self.job.lock().unwrap();
        let (heading, status) = match self.phase {
            Phase::Ask => {
                if install {
                    (t!("Встановлення Nitor").to_string(), t!("Права адміністратора не потрібні.").to_string())
                } else {
                    (t!("Видалення Nitor").to_string(), t!("Оберіть, що видалити з комп'ютера.").to_string())
                }
            }
            Phase::Working => (job.heading.clone(), job.status.clone()),
            Phase::Done => match job.done.clone() {
                Some(Ok(text)) if install => (text, " ".into()),
                Some(Ok(text)) => (t!("Nitor видалено").into(), text),
                _ => (String::new(), String::new()),
            },
            Phase::Failed => (
                if install {
                    t!("Не вдалося встановити")
                } else {
                    t!("Не вдалося видалити Nitor")
                }
                .into(),
                job.done.clone().and_then(|r| r.err()).unwrap_or_default(),
            ),
        };
        let pct = job.pct;
        let log = job.log.clone();
        drop(job);
        let dir_ok = !install || install::dir_usable(Path::new(self.dir.trim()));

        let mut main_clicked = false;
        let mut second_clicked = false;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(SURFACE).stroke(Stroke::new(1.0_f32, LINE))).show(
            ctx,
            |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let w = ui.available_width();
                // заголовок вікна: логотип, «Nitor», «Згорнути», «Закрити» — за нього вікно перетягується
                let head = ui.allocate_ui_with_layout(vec2(w, 56.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(S5);
                    ui.add(
                        egui::Image::new(egui::include_image!("../../../assets/icon.svg"))
                            .fit_to_exact_size(vec2(28.0, 28.0)),
                    );
                    ui.add_space(S2);
                    ui.label(RichText::new("Nitor").font(bold(FS_LG)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(S3);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let can_close = self.phase != Phase::Working;
                        if icon_btn("x").kind(Kind::Ghost).enabled(can_close).tip(t!("Закрити")).show(ui).clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        let (r, resp) = ui.allocate_exact_size(vec2(CONTROL_H, CONTROL_H), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, radius(R_MD), RAISED);
                        }
                        ui.painter().hline(
                            r.center().x - 6.0..=r.center().x + 6.0,
                            r.center().y,
                            Stroke::new(2.0_f32, TEXT),
                        );
                        if resp.on_hover_text(t!("Згорнути")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                    });
                });
                let drag = ui.interact(head.response.rect, egui::Id::new("drag"), Sense::drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                // кнопки — завжди внизу; вміст між заголовком і кнопками займає решту висоти
                let footer_h = 1.0 + 2.0 * S3 + CONTROL_H;
                let body_h = ui.available_height() - footer_h;
                ui.allocate_ui_with_layout(vec2(w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_height(body_h);
                    egui::Frame::new()
                        .inner_margin(egui::Margin { left: S5 as i8, right: S5 as i8, top: S2 as i8, bottom: S4 as i8 })
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(&heading).font(bold(FS_XL)));
                            ui.add_space(S2);
                            let status_col = if self.phase == Phase::Failed { DANGER } else { MUTED };
                            ui.label(RichText::new(&status).size(FS_SM).color(status_col));
                            if self.phase == Phase::Ask {
                                ui.add_space(S4);
                                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                                    match &self.mode {
                                        Mode::Install => self.install_options(ui, ctx),
                                        Mode::Uninstall { .. } => self.uninstall_options(ui),
                                    }
                                });
                            }
                            if self.phase == Phase::Working || (self.phase != Phase::Ask && pct > 0.0) {
                                ui.add_space(S3);
                                let bw = ui.available_width();
                                let (r, _) = ui.allocate_exact_size(vec2(bw, 6.0), Sense::hover());
                                ui.painter().rect_filled(r, egui::CornerRadius::same(3), LINE);
                                let f = egui::Rect::from_min_size(r.min, vec2(bw * pct.clamp(0.0, 1.0), 6.0));
                                ui.painter().rect_filled(
                                    f,
                                    egui::CornerRadius::same(3),
                                    if self.phase == Phase::Failed { DANGER } else { ACCENT },
                                );
                            }
                            if self.show_log {
                                ui.add_space(S3);
                                let lh = (ui.available_height() - 2.0 * S3).max(40.0);
                                egui::Frame::new()
                                    .fill(RAISED)
                                    .corner_radius(radius(R_MD))
                                    .inner_margin(egui::Margin::same(S3 as i8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        egui::ScrollArea::vertical()
                                            .max_height(lh)
                                            .auto_shrink([false, false])
                                            .stick_to_bottom(true)
                                            .show(ui, |ui| {
                                                for l in &log {
                                                    ui.label(RichText::new(l).font(mono(FS_SM)).color(MUTED));
                                                }
                                            });
                                    });
                            }
                        });
                });
                let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0.0, LINE);
                egui::Frame::new().inner_margin(egui::Margin::symmetric(S5 as i8, S3 as i8)).show(ui, |ui| {
                    ui.allocate_ui_with_layout(vec2(w - 48.0, CONTROL_H), Layout::left_to_right(Align::Center), |ui| {
                        if !log.is_empty() && btn(t!("Журнал")).show(ui).clicked() {
                            self.show_log = !self.show_log;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (main, second) = self.buttons(install);
                            if let Some((text, kind)) = main {
                                let on = self.phase != Phase::Working && (self.phase != Phase::Ask || dir_ok);
                                main_clicked = btn(text).kind(kind).enabled(on).show(ui).clicked();
                            }
                            if let Some(text) = second {
                                second_clicked = btn(text).enabled(self.phase != Phase::Working).show(ui).clicked();
                            }
                        });
                    });
                });
            },
        );
        if second_clicked {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.screenshot(ctx);
        if main_clicked {
            match self.phase {
                Phase::Ask | Phase::Failed => self.start(ctx),
                Phase::Done => {
                    if install {
                        let _ = sys::launch(&PathBuf::from(self.dir.trim()).join(APP_EXE));
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Phase::Working => {}
            }
        }
    }
}

impl Gui {
    /// Знімок вікна для перевірки (NITOR_SCREENSHOT=файл.png): зберігає вікно у PNG і закривається.
    /// `NITOR_SCREENSHOT_DATA` — видалення з даними; `NITOR_SCREENSHOT_LOG` — готово, з відкритим журналом.
    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = std::env::var_os("NITOR_SCREENSHOT") else { return };
        let frame = ctx.cumulative_frame_nr();
        if frame == 2 && std::env::var_os("NITOR_SCREENSHOT_DATA").is_some() {
            self.with_data = true;
        }
        if frame == 2 && std::env::var_os("NITOR_SCREENSHOT_LOG").is_some() {
            let mut j = self.job.lock().unwrap();
            j.log = (1..=12).map(|i| format!("Copying files {i}")).collect();
            j.pct = 1.0;
            j.done = Some(Ok(t!("Nitor встановлено").into()));
            self.phase = Phase::Done;
            self.show_log = true;
        }
        if frame == 30 {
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
                let _ = buf.save(PathBuf::from(&path));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }

    /// Основна й друга кнопки внизу вікна.
    fn buttons(&self, install: bool) -> (Option<(String, Kind)>, Option<String>) {
        match self.phase {
            Phase::Ask | Phase::Working => {
                let main = match (install, self.running) {
                    (true, true) => (t!("Закрити Nitor і встановити"), Kind::Primary),
                    (true, false) => (t!("Встановити"), Kind::Primary),
                    (false, true) => (t!("Закрити Nitor і видалити"), Kind::DangerOn),
                    (false, false) => (t!("Видалити"), Kind::DangerOn),
                };
                (Some((main.0.into(), main.1)), Some(t!("Скасувати").into()))
            }
            Phase::Done if install => (Some((t!("Запустити Nitor").into(), Kind::Primary)), Some(t!("Закрити").into())),
            Phase::Done => (Some((t!("Закрити").into(), Kind::Primary)), None),
            Phase::Failed => (Some((t!("Спробувати ще раз").into(), Kind::Primary)), Some(t!("Закрити").into())),
        }
    }

    fn uninstall_options(&mut self, ui: &mut egui::Ui) {
        let w = ui.available_width();
        let card = |ui: &mut egui::Ui, on: bool, title: &str, text: &str| -> bool {
            let galley = ui.fonts(|f| f.layout(text.to_string(), font(FS_SM), MUTED, w - 2.0 * S3 - 26.0));
            let h = S3 * 2.0 + 20.0 + galley.size().y + 2.0;
            let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
            let stroke = if on {
                ACCENT
            } else if resp.hovered() {
                LINE_STRONG
            } else {
                LINE
            };
            ui.painter().rect(
                r,
                radius(R_MD),
                if on { ACCENT_SOFT } else { egui::Color32::TRANSPARENT },
                Stroke::new(1.0_f32, stroke),
                egui::StrokeKind::Inside,
            );
            let c = egui::pos2(r.left() + S3 + 8.0, r.top() + S3 + 10.0);
            ui.painter().circle_stroke(c, 8.0, Stroke::new(1.5_f32, if on { ACCENT } else { LINE_FIELD }));
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, title));
            if resp.has_focus() {
                ui.painter().rect_stroke(
                    r.expand(2.0),
                    radius(R_MD + 2),
                    Stroke::new(2.0_f32, ACCENT),
                    egui::StrokeKind::Outside,
                );
            }
            if on {
                ui.painter().circle_filled(c, 4.5, ACCENT);
            }
            ui.painter().text(
                egui::pos2(r.left() + S3 + 26.0, r.top() + S3),
                egui::Align2::LEFT_TOP,
                title,
                bold(FS_MD),
                TEXT,
            );
            ui.painter().galley(egui::pos2(r.left() + S3 + 26.0, r.top() + S3 + 22.0), galley, MUTED);
            resp.clicked()
        };
        if card(
            ui,
            !self.with_data,
            t!("Лише програму"),
            t!("Сцени, прилади й налаштування залишаться. Після повторного встановлення все буде на місці."),
        ) {
            self.with_data = false;
        }
        ui.add_space(S2);
        if card(
            ui,
            self.with_data,
            t!("Програму разом із даними"),
            t!("Видалити також збережені дані. Можна вибрати, які саме."),
        ) {
            self.with_data = true;
        }
        if self.with_data {
            ui.add_space(S3);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.vertical(|ui| {
                for (part, label) in [
                    (Part::Scenes, t!("Сцени")),
                    (Part::Fixtures, t!("Прилади та профілі їхніх моделей")),
                    (Part::Profiles, t!("Власні профілі каналів")),
                    (Part::Colors, t!("Статичні кольори")),
                    (Part::Settings, t!("Налаштування: DMX-інтерфейс, яскравість і гарячі клавіші")),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_space(S5);
                        let mut on = self.parts.contains(&part);
                        if widgets::check(ui, &mut on, label).changed() {
                            if on {
                                self.parts.insert(part);
                            } else {
                                self.parts.remove(&part);
                            }
                        }
                    });
                }
                ui.label(widgets::muted(t!(
                    "Щоб зберегти окрему сцену, спершу збережіть її у файл: меню сцени → «Зберегти у файл…»."
                )));
            });
        }
    }
}
