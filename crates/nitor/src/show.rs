//! Вікно «Шоу під музику»: пісня з хвилею зверху, під нею доріжка на кожен прилад з блоками світла.
//! Блок тягнуть за середину (рух) чи краї (тривалість); патерни вставляються в курсор.

use std::path::PathBuf;
use std::sync::mpsc;

use egui::{Align2, Color32, CursorIcon, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, Ui, vec2};
use nitor_core::timeline::{Block, MIN_LEN, Pattern, Timeline};
use nitor_core::{Command, Rgb};
use nitor_ui::theme::*;
use nitor_ui::widgets::{self, Kind, btn};

use crate::app::App;
use crate::player::{PEAK_S, Player, Song};

const EXT: &str = "nitorshow";
const LABEL_W: f32 = 150.0;
const RULER_H: f32 = 22.0;
const WAVE_H: f32 = 56.0;
/// За скільки пікселів від краю блоку його тягнуть за край.
const EDGE: f32 = 6.0;

pub struct ShowState {
    pub tl: Timeline,
    /// Файл шоу, з якого відкрито чи в який збережено.
    file: Option<PathBuf>,
    song: Option<Song>,
    loading: Option<mpsc::Receiver<Result<Song, String>>>,
    player: Option<Player>,
    /// Курсор (с): звідси грає пісня і сюди вставляються патерни.
    cursor: f64,
    /// Пікселів на секунду.
    zoom: f32,
    sel: Option<(String, usize)>,
    /// Яскравість нового блоку, %.
    level: f32,
    color: Rgb,
    snap: bool,
    drag: Option<Drag>,
    /// Шоу змінилося — надіслати рушію.
    changed: bool,
}

struct Drag {
    fixture: String,
    mode: Mode,
    /// Час під мишею, коли почали тягнути.
    t0: f64,
    orig: Block,
    now: Block,
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Move,
    Start,
    End,
    New,
}

/// Автозбереження шоу: відкривається наступного разу.
fn auto_path() -> PathBuf {
    nitor_core::app_dir().join(format!("show.{EXT}"))
}

fn read_show(path: &std::path::Path) -> Result<Timeline, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("не вдалося відкрити файл: {e}"))?;
    let tl: Timeline = serde_json::from_str(&text).map_err(|_| "це не файл шоу Nitor".to_string())?;
    tl.check().map_err(|e| e.to_string())
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0);
    format!("{:02}:{:05.2}", (t / 60.0) as u32, t % 60.0)
}

impl ShowState {
    fn new() -> ShowState {
        let tl = read_show(&auto_path()).unwrap_or_default();
        let mut s = ShowState {
            tl,
            file: None,
            song: None,
            loading: None,
            player: None,
            cursor: 0.0,
            zoom: 60.0,
            sel: None,
            level: 100.0,
            color: Rgb(255, 0, 0),
            snap: true,
            drag: None,
            changed: true,
        };
        s.load_song();
        s
    }

    fn load_song(&mut self) {
        self.song = None;
        self.player = None;
        if self.tl.audio.is_empty() {
            return;
        }
        let path = PathBuf::from(&self.tl.audio);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::player::load(&path));
        });
        self.loading = Some(rx);
    }

    fn length(&self) -> f64 {
        let song = self.song.as_ref().map_or(0.0, Song::duration);
        song.max(self.tl.end() + 4.0).max(30.0)
    }

    fn snap(&self, t: f64) -> f64 {
        let g = self.tl.beat() / 4.0;
        if self.snap { (t / g).round() * g } else { t }.max(0.0)
    }

    fn block(&self) -> Option<Block> {
        let (f, i) = self.sel.as_ref()?;
        self.tl.lanes.get(f)?.get(*i).copied()
    }

    fn select(&mut self, fixture: &str, start: f64) {
        let i = self.tl.lanes.get(fixture).and_then(|l| l.iter().position(|b| b.start == start));
        self.sel = i.map(|i| (fixture.to_string(), i));
    }

    fn edit_sel(&mut self, f: impl FnOnce(&mut Block)) {
        if let Some((fx, i)) = self.sel.clone() {
            if let Some(b) = self.tl.lanes.get_mut(&fx).and_then(|l| l.get_mut(i)) {
                f(b);
                self.changed = true;
            }
        }
    }

    /// Зсунути вибраний блок (стрілки): на місці, де він опиниться, інші блоки обрізаються.
    fn nudge(&mut self, dt: f64) {
        let Some((fx, i)) = self.sel.clone() else { return };
        let Some(b) = self.tl.lanes.get_mut(&fx).map(|l| l.remove(i)) else { return };
        let b = Block { start: (b.start + dt).max(0.0), ..b };
        self.tl.put(&fx, b);
        self.select(&fx, b.start);
        self.changed = true;
    }

    fn playing(&self) -> bool {
        self.player.is_some()
    }
}

impl App {
    pub fn open_show(&mut self) {
        self.show_ed = Some(ShowState::new());
    }

    /// Закриття: шоу зберігається на потім, пісня зупиняється, прилади повертаються до свого світла.
    fn close_show(&mut self) {
        let Some(s) = self.show_ed.take() else { return };
        drop(s.player);
        self.send(Command::SetTimeline(None));
        if let Err(e) = write_show(&auto_path(), &s.tl) {
            log::warn!("Шоу не збережено: {e}");
        }
    }

    fn play(&mut self, s: &mut ShowState) {
        if s.player.take().is_some() {
            return;
        }
        let silent;
        let song = match &s.song {
            Some(song) => song,
            None if s.tl.count() > 0 => {
                // без пісні шоу грає в тиші — щоб перевірити світло
                let rate = 8000;
                silent = Song {
                    pcm: std::sync::Arc::new(vec![0; ((s.tl.end() + 1.0) * rate as f64) as usize * 2]),
                    rate,
                    peaks: vec![],
                };
                &silent
            }
            None => {
                self.toast("Спершу відкрийте пісню або додайте блоки світла", false);
                return;
            }
        };
        if s.cursor >= song.duration() - 0.05 {
            s.cursor = 0.0;
        }
        s.player = Some(Player::start(self.core.clone(), song, s.cursor));
    }

    pub fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.show_ed.take() else { return };
        if let Some(rx) = &s.loading {
            match rx.try_recv() {
                Ok(Ok(song)) => {
                    s.song = Some(song);
                    s.loading = None;
                }
                Ok(Err(e)) => {
                    self.toast(&format!("Пісню не відкрито: {e}"), false);
                    s.loading = None;
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(mpsc::TryRecvError::Disconnected) => s.loading = None,
            }
        }
        if let Some(p) = &s.player {
            s.cursor = p.pos();
            let err = p.error.lock().unwrap().clone();
            if p.done() {
                if !err.is_empty() {
                    self.toast(&format!("Пісня не грає: {err}"), false);
                }
                s.player = None;
            }
            ctx.request_repaint();
        }
        let mut close = false;
        let typing = ctx.wants_keyboard_input();
        if !typing {
            let (space, del, left, right, shift) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.modifiers.shift,
                )
            });
            if space {
                self.play(&mut s);
            }
            if del {
                if let Some((f, i)) = s.sel.take() {
                    if let Some(l) = s.tl.lanes.get_mut(&f) {
                        if i < l.len() {
                            l.remove(i);
                            s.changed = true;
                        }
                    }
                }
            }
            let step = if shift { 0.1 } else { 0.01 };
            if left {
                s.nudge(-step);
            }
            if right {
                s.nudge(step);
            }
        }
        let w = ctx.screen_rect().width() - 2.0 * S5;
        let modal_close = crate::dialogs::modal(ctx, "show-dlg", w.max(720.0), |ui| {
            close |= self.show_head(ui, &mut s);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(220.0);
                    self.show_side(ui, &mut s);
                });
                ui.add_space(S4);
                ui.vertical(|ui| self.show_lanes(ui, &mut s));
            });
        });
        if s.changed {
            s.changed = false;
            self.send(Command::SetTimeline(Some(s.tl.clone())));
        }
        self.show_ed = Some(s);
        if close || modal_close {
            self.close_show();
        }
    }

    fn show_head(&mut self, ui: &mut Ui, s: &mut ShowState) -> bool {
        let mut close = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S2;
            ui.label(RichText::new("Шоу під музику").font(bold(FS_LG)));
            ui.add_space(S2);
            let song = match (&s.song, &s.loading) {
                (_, Some(_)) => "Пісня відкривається…".to_string(),
                (Some(_), None) => std::path::Path::new(&s.tl.audio)
                    .file_stem()
                    .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
                (None, None) => "Без пісні".into(),
            };
            ui.label(RichText::new(format!("{song} · блоків: {}", s.tl.count())).size(FS_SM).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = widgets::icon_btn("x").kind(Kind::Ghost).tip("Закрити").show(ui).clicked();
                if btn("Зберегти шоу…").icon("download").show(ui).clicked() {
                    self.save_show_as(s);
                }
                if btn("Відкрити шоу…").icon("folder").show(ui).clicked() {
                    self.open_show_file(s);
                }
                if btn("Відкрити пісню…").icon("music").show(ui).clicked() {
                    let picked = rfd::FileDialog::new()
                        .set_title("Відкрити пісню")
                        .add_filter("Музика", &["mp3", "wav", "flac", "ogg", "m4a"])
                        .pick_file();
                    if let Some(p) = picked {
                        s.tl.audio = p.display().to_string();
                        s.cursor = 0.0;
                        s.load_song();
                    }
                }
            });
        });
        ui.add_space(S3);
        close
    }

    fn save_show_as(&mut self, s: &mut ShowState) {
        let name = s.file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
        let Some(path) = rfd::FileDialog::new()
            .set_title("Зберегти шоу у файл")
            .set_file_name(name.unwrap_or_else(|| format!("Шоу.{EXT}")))
            .add_filter("Шоу Nitor", &[EXT])
            .save_file()
        else {
            return;
        };
        match write_show(&path, &s.tl) {
            Ok(()) => {
                self.toast(&format!("Файл збережено: {}", path.display()), true);
                s.file = Some(path);
            }
            Err(e) => self.toast(&format!("Не вдалося зберегти файл: {e}. Виберіть іншу теку"), false),
        }
    }

    fn open_show_file(&mut self, s: &mut ShowState) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Відкрити шоу з файлу")
            .add_filter("Шоу Nitor", &[EXT])
            .add_filter("Усі файли", &["*"])
            .pick_file()
        else {
            return;
        };
        match read_show(&path) {
            Ok(tl) => {
                let same_song = tl.audio == s.tl.audio;
                s.tl = tl;
                s.file = Some(path);
                s.sel = None;
                s.changed = true;
                if !same_song {
                    s.cursor = 0.0;
                    s.load_song();
                }
            }
            Err(e) => self.toast(&format!("Шоу не відкрито: {e}"), false),
        }
    }

    /// Ліворуч: відтворення, патерни, вибраний блок, сітка.
    fn show_side(&mut self, ui: &mut Ui, s: &mut ShowState) {
        let full = ui.available_width();
        ui.horizontal(|ui| {
            let (icon, text) = if s.playing() { ("stop", "Пауза") } else { ("play", "Грати") };
            if btn(text).icon(icon).primary().key(Some("Пробіл".into())).show(ui).clicked() {
                self.play(s);
            }
            let len = s.song.as_ref().map_or(s.tl.end(), Song::duration);
            ui.label(RichText::new(format!("{}\n{}", fmt_time(s.cursor), fmt_time(len))).font(mono(FS_SM)));
        });
        ui.add_space(S4);
        widgets::field_label(ui, "Вставити в курсор");
        let ids: Vec<String> = self.v.show.fixtures.iter().map(|f| f.id.clone()).collect();
        for p in Pattern::ALL {
            if btn(p.label()).full_width().left().show(ui).clicked() {
                let t = s.snap(s.cursor);
                s.tl.pattern(p, &ids, t, s.level as u8, s.color);
                s.sel = None;
                s.changed = true;
            }
        }
        ui.add_space(S4);
        let sel = s.block();
        widgets::field_label(ui, if sel.is_some() { "Вибраний блок" } else { "Новий блок" });
        if let Some(b) = sel {
            s.level = b.level as f32;
            s.color = b.color;
        }
        ui.label(RichText::new("Яскравість, %").size(FS_MD));
        let mut level = s.level;
        let mut changed = false;
        ui.horizontal(|ui| {
            changed |= widgets::slider_named(ui, "Яскравість", &mut level, 0.0, 100.0, ACCENT, full - 70.0).changed();
            changed |= widgets::value_box(ui, Id::new("show-level"), &mut level, 0.0, 100.0, widgets::Shown::Raw, 56.0);
        });
        ui.add_space(S2);
        let colors: Vec<Rgb> = self.v.show.static_colors.iter().map(|c| c.hex).collect();
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(S1, S1);
            for c in colors {
                let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                let on = c == s.color;
                ui.painter().rect_filled(r, radius(R_SM), Color32::from_rgb(c.0, c.1, c.2));
                let st = if on { Stroke::new(2.0_f32, TEXT) } else { Stroke::new(1.0_f32, LINE_STRONG) };
                ui.painter().rect_stroke(r, radius(R_SM), st, egui::StrokeKind::Inside);
                let resp = resp.on_hover_text(c.hex());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, c.hex()));
                if resp.clicked() {
                    picked = Some(c);
                }
            }
        });
        if changed {
            s.level = level;
            s.edit_sel(|b| b.level = level.round() as u8);
        }
        if let Some(c) = picked {
            s.color = c;
            s.edit_sel(|b| b.color = c);
        }
        if sel.is_some() {
            ui.add_space(S2);
            if btn("Видалити блок").icon("trash").key(Some("Delete".into())).show(ui).clicked() {
                if let Some((f, i)) = s.sel.take() {
                    s.tl.lanes.get_mut(&f).map(|l| l.remove(i));
                    s.changed = true;
                }
            }
        }
        ui.add_space(S4);
        widgets::field_label(ui, "Сітка");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Темп").size(FS_MD));
            if widgets::number_f(ui, &mut s.tl.bpm, 20.0, 400.0, 0.1, 1, 80.0).changed() {
                s.changed = true;
            }
            if let Some(bpm) = self.v.bpm {
                let r = btn(format!("{bpm:.0}")).small().tip("Темп, який Nitor почув у музиці").show(ui);
                if r.clicked() {
                    s.tl.bpm = bpm;
                    s.changed = true;
                }
            }
        });
        widgets::check(ui, &mut s.snap, "Прив'язка до чвертей удару");
        ui.add_space(S2);
        ui.label(RichText::new("Масштаб").size(FS_MD));
        widgets::slider_named(ui, "Масштаб", &mut s.zoom, 10.0, 400.0, ACCENT, full);
        ui.add_space(S3);
        ui.label(
            widgets::muted("Тягніть по доріжці, щоб додати блок; блок — за середину, щоб рухати, за край — щоб змінити тривалість. Стрілки зсувають блок на 10 мс, із Shift — на 100 мс.")
                .size(FS_SM),
        );
    }

    /// Праворуч: лінійка, хвиля пісні й доріжки приладів.
    fn show_lanes(&mut self, ui: &mut Ui, s: &mut ShowState) {
        let fixtures: Vec<(String, String)> =
            self.v.show.fixtures.iter().map(|f| (f.id.clone(), f.name.clone())).collect();
        if fixtures.is_empty() {
            widgets::empty_state(
                ui,
                "music",
                "Немає приладів",
                "Додайте прилади на головному екрані — кожен отримає свою доріжку.",
            );
            return;
        }
        let room = (ui.available_height().min(ui.ctx().screen_rect().height() * 0.9 - 120.0) - RULER_H - WAVE_H - 16.0)
            .max(120.0);
        let lane_h = (room / fixtures.len() as f32).clamp(20.0, 56.0);
        let h = RULER_H + WAVE_H + lane_h * fixtures.len() as f32;
        let len = s.length();
        let width = LABEL_W + len as f32 * s.zoom;
        let mut area = egui::ScrollArea::horizontal().id_salt("show-scroll").auto_shrink([false, true]);
        // поки грає — сторінка йде за курсором
        if s.playing() {
            let view = ui.available_width() - LABEL_W;
            let x = s.cursor as f32 * s.zoom;
            let off: f32 = ui.ctx().data(|d| d.get_temp(Id::new("show-off"))).unwrap_or(0.0);
            if x < off || x > off + view * 0.9 {
                area = area.horizontal_scroll_offset((x - view * 0.1).max(0.0));
            }
        }
        let out = area.show(ui, |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(width, h + S3), Sense::click_and_drag());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Доріжки шоу"));
            let clip = ui.clip_rect();
            let x0 = rect.left() + LABEL_W;
            let zoom = s.zoom;
            let tx = |t: f64| x0 + t as f32 * zoom;
            let to_t = |x: f32| ((x - x0) / zoom) as f64;
            let lane_rect = |k: usize| {
                let top = rect.top() + RULER_H + WAVE_H + k as f32 * lane_h;
                Rect::from_min_max(Pos2::new(x0, top), Pos2::new(rect.right(), top + lane_h))
            };
            let p = ui.painter_at(clip);
            p.rect_filled(rect, 0.0, BG);
            // сітка ударів
            let beat = s.tl.beat();
            if beat * s.zoom as f64 >= 6.0 {
                let (a, b) = (to_t(clip.left()).max(0.0), to_t(clip.right()));
                let mut k = (a / beat).floor() as i64;
                while (k as f64) * beat <= b {
                    let x = tx(k as f64 * beat);
                    let c = if k % 4 == 0 { LINE_STRONG } else { LINE };
                    p.line_segment(
                        [Pos2::new(x, rect.top() + RULER_H), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0_f32, c),
                    );
                    k += 1;
                }
            }
            // лінійка: позначка кожні 1, 5 чи 10 с — щоб підписи не злипалися
            let step = [1.0, 5.0, 10.0, 30.0].into_iter().find(|st| st * s.zoom as f64 >= 60.0).unwrap_or(60.0);
            let mut t = (to_t(clip.left()).max(0.0) / step).floor() * step;
            while t <= to_t(clip.right()) {
                let x = tx(t);
                p.line_segment(
                    [Pos2::new(x, rect.top() + RULER_H - 6.0), Pos2::new(x, rect.top() + RULER_H)],
                    Stroke::new(1.0_f32, MUTED),
                );
                p.text(
                    Pos2::new(x + 3.0, rect.top() + 2.0),
                    Align2::LEFT_TOP,
                    format!("{}:{:02}", t as u32 / 60, t as u32 % 60),
                    FontId::proportional(FS_SM),
                    MUTED,
                );
                t += step;
            }
            // хвиля пісні
            let wave = Rect::from_min_size(Pos2::new(x0, rect.top() + RULER_H), vec2(width - LABEL_W, WAVE_H));
            p.rect_filled(wave, 0.0, SURFACE);
            if let Some(song) = &s.song {
                let mid = wave.center().y;
                let x_a = clip.left().max(x0) as i32;
                for x in x_a..clip.right() as i32 {
                    let (a, b) = (to_t(x as f32) / PEAK_S, to_t(x as f32 + 1.0) / PEAK_S);
                    let (a, b) = (a.max(0.0) as usize, (b.max(0.0) as usize).max(a as usize + 1));
                    let Some(slice) = song.peaks.get(a..b.min(song.peaks.len())) else { break };
                    let v = slice.iter().copied().fold(0.0f32, f32::max) * (WAVE_H / 2.0 - 2.0);
                    p.line_segment(
                        [Pos2::new(x as f32, mid - v), Pos2::new(x as f32, mid + v)],
                        Stroke::new(1.0_f32, WARN),
                    );
                }
            }
            // блоки
            let dragging = s.drag.as_ref().map(|d| (d.fixture.clone(), d.now));
            for (k, (id, _)) in fixtures.iter().enumerate() {
                let lr = lane_rect(k);
                p.line_segment(
                    [Pos2::new(clip.left(), lr.bottom()), Pos2::new(rect.right(), lr.bottom())],
                    Stroke::new(1.0_f32, LINE),
                );
                let blocks = s.tl.lanes.get(id).cloned().unwrap_or_default();
                let ghost = dragging.as_ref().filter(|(f, _)| f == id).map(|(_, b)| *b);
                let items = blocks.iter().copied().enumerate().map(|(i, b)| (Some(i), b));
                for (i, b) in items.chain(ghost.map(|g| (None, g))) {
                    let r = Rect::from_min_max(
                        Pos2::new(tx(b.start), lr.top() + 2.0),
                        Pos2::new(tx(b.end()).max(tx(b.start) + 2.0), lr.bottom() - 2.0),
                    );
                    if !r.intersects(clip) {
                        continue;
                    }
                    let c = Color32::from_rgb(b.color.0, b.color.1, b.color.2);
                    let fill = RAISED.lerp_to_gamma(c, 0.35 + 0.65 * b.level as f32 / 100.0);
                    p.rect_filled(r, radius(R_SM / 2), fill);
                    // вибраний блок і той, що тягнуть
                    let on = i.is_none() || s.sel.as_ref().is_some_and(|(f, j)| f == id && Some(*j) == i);
                    if on {
                        p.rect_stroke(r, radius(R_SM / 2), Stroke::new(2.0_f32, TEXT), egui::StrokeKind::Inside);
                    }
                    if r.width() > 34.0 {
                        let lum = 0.3 * fill.r() as f32 + 0.59 * fill.g() as f32 + 0.11 * fill.b() as f32;
                        let ink = if lum > 140.0 { INK } else { WHITE };
                        p.text(
                            r.left_center() + vec2(4.0, 0.0),
                            Align2::LEFT_CENTER,
                            format!("{}%", b.level),
                            FontId::proportional(FS_SM),
                            ink,
                        );
                    }
                }
            }
            // курсор
            let cx = tx(s.cursor);
            p.line_segment([Pos2::new(cx, rect.top()), Pos2::new(cx, rect.bottom())], Stroke::new(2.0_f32, TEXT));
            // назви доріжок поверх, біля лівого краю видимої частини
            let lx = clip.left();
            let labels = Rect::from_min_max(Pos2::new(lx, rect.top()), Pos2::new(lx + LABEL_W, rect.bottom()));
            p.rect_filled(labels, 0.0, SURFACE);
            p.line_segment([labels.right_top(), labels.right_bottom()], Stroke::new(1.0_f32, LINE_STRONG));
            p.text(
                Pos2::new(lx + S2, rect.top() + RULER_H + WAVE_H / 2.0),
                Align2::LEFT_CENTER,
                "Пісня",
                FontId::proportional(FS_SM),
                MUTED,
            );
            for (k, (_, name)) in fixtures.iter().enumerate() {
                let lr = lane_rect(k);
                let galley = p.layout(name.clone(), FontId::proportional(FS_SM), TEXT, LABEL_W - 2.0 * S2);
                let pos = Pos2::new(lx + S2, lr.center().y - galley.size().y / 2.0);
                p.with_clip_rect(labels).galley(pos, galley, TEXT);
            }

            // миша
            let hover = resp.hover_pos();
            let hit = |pos: Pos2, s: &ShowState| -> Option<(String, Option<(usize, Mode)>)> {
                if pos.x < lx + LABEL_W {
                    return None;
                }
                let k = fixtures.iter().enumerate().position(|(k, _)| lane_rect(k).contains(pos))?;
                let id = fixtures[k].0.clone();
                let t = to_t(pos.x);
                let lane = s.tl.lanes.get(&id);
                let found = lane.and_then(|l| {
                    l.iter().position(|b| t >= b.start - (EDGE / zoom) as f64 && t < b.end() + (EDGE / zoom) as f64)
                });
                let found = found.map(|i| {
                    let b = lane.unwrap()[i];
                    let (xa, xb) = (tx(b.start), tx(b.end()));
                    let mode = if (pos.x - xb).abs() <= EDGE && xb - xa > 2.0 * EDGE {
                        Mode::End
                    } else if (pos.x - xa).abs() <= EDGE && xb - xa > 2.0 * EDGE {
                        Mode::Start
                    } else {
                        Mode::Move
                    };
                    (i, mode)
                });
                Some((id, found))
            };
            if let Some(pos) = hover.filter(|_| s.drag.is_none()) {
                match hit(pos, s) {
                    Some((_, Some((_, Mode::Start | Mode::End)))) => {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal)
                    }
                    Some((_, Some(_))) => ui.ctx().set_cursor_icon(CursorIcon::Grab),
                    _ => {}
                }
            }
            if resp.drag_started() {
                let origin = ui.input(|i| i.pointer.press_origin());
                if let Some((id, found)) = origin.and_then(|o| hit(o, s)) {
                    let t0 = to_t(origin.unwrap().x);
                    let (mode, orig) = match found {
                        Some((i, mode)) => (mode, s.tl.lanes.get_mut(&id).unwrap().remove(i)),
                        None => {
                            (Mode::New, Block { start: s.snap(t0), len: 0.0, level: s.level as u8, color: s.color })
                        }
                    };
                    s.sel = None;
                    s.drag = Some(Drag { fixture: id, mode, t0, orig, now: orig });
                } else if let Some(o) = origin {
                    s.cursor = to_t(o.x).max(0.0);
                }
            }
            let (snap_on, g) = (s.snap, s.tl.beat() / 4.0);
            let snap = |t: f64| if snap_on { (t / g).round() * g } else { t }.max(0.0);
            if let (Some(d), Some(pos), true) = (s.drag.as_mut(), resp.interact_pointer_pos(), resp.dragged()) {
                let t = to_t(pos.x);
                let o = d.orig;
                d.now = match d.mode {
                    Mode::Move => Block { start: snap(o.start + t - d.t0), ..o },
                    Mode::Start => {
                        let a = snap(t).min(o.end() - MIN_LEN);
                        Block { start: a, len: o.end() - a, ..o }
                    }
                    Mode::End => Block { len: (snap(t) - o.start).max(MIN_LEN), ..o },
                    Mode::New => {
                        let (a, b) = (o.start, snap(t));
                        Block { start: a.min(b), len: (a - b).abs().max(MIN_LEN), ..o }
                    }
                };
                ui.ctx().set_cursor_icon(if matches!(d.mode, Mode::Move) {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::ResizeHorizontal
                });
            }
            if let Some(d) = s.drag.take_if(|_| !resp.dragged()) {
                // відпустили
                s.tl.put(&d.fixture, d.now);
                s.select(&d.fixture, d.now.start);
                s.changed = true;
            }
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    match hit(pos, s) {
                        Some((id, Some((i, _)))) => s.sel = Some((id, i)),
                        _ if pos.x >= lx + LABEL_W => {
                            s.cursor = to_t(pos.x).max(0.0);
                            s.sel = None;
                            if s.playing() {
                                s.player = None;
                                self.play(s);
                            }
                        }
                        _ => {}
                    }
                }
            }
            // тягнуть по лінійці чи хвилі — курсор іде за мишею
            if resp.dragged() && s.drag.is_none() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    s.cursor = to_t(pos.x).max(0.0);
                }
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(Id::new("show-off"), out.state.offset.x));
    }
}

fn write_show(path: &std::path::Path, tl: &Timeline) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(tl).unwrap_or_default())
}
