//! Програма: стан інтерфейсу, знімок стану рушія на кадр, вибір приладів і дії.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use egui::Context;
use nitor_core::engine::{ColorValues, EffectPatch, FlashSource, Live, Prefs, Show, StaticSource};
use nitor_core::fixtures::{Fixture, Segs, segment_count};
use nitor_core::library::Recent;
use nitor_core::midi::{MidiBinding, MidiValue};
use nitor_core::outputs::{OutputConfig, OutputInfo, SerialPortInfo, UdmxDevice};
use nitor_core::tempo::AudioSource;
use nitor_core::{Command, DMX_CHANNELS, EffectKind, Rgb, scene_file};

use crate::core::Core;
use crate::dialogs::{AddState, LibState, ModesState, PropsState, SettingsState, UiDlg};
use crate::menus::MenuState;
use crate::update::Updater;

/// Знімок стану рушія для одного кадру інтерфейсу.
pub struct View {
    pub show: Show,
    pub recent: Vec<Recent>,
    pub output_cfg: OutputConfig,
    pub prefs: Prefs,
    pub hotkeys: indexmap::IndexMap<String, Vec<String>>,
    pub live: Live,
    pub dmx: [u8; DMX_CHANNELS],
    pub undo: Option<&'static str>,
    pub redo: Option<&'static str>,
    pub menu_profiles: Vec<String>,
    pub preset_fixtures: Vec<String>,
    pub overlaps: Vec<(String, String)>,
    /// увімкнена сцена
    pub active_scene: Option<String>,
    /// плавний перехід, що йде: початок і тривалість (годинник рушія)
    pub fade: Option<(f64, f64)>,
    pub output: OutputInfo,
    pub flashing: bool,
    pub operator: bool,
    pub has_pin: bool,
    pub audio: AudioSource,
    pub bpm: Option<f64>,
    /// момент останнього удару (годинник рушія); 0 — ударів ще не було
    pub beat_at: f64,
    pub midi: Vec<MidiBinding>,
    pub schedule: Vec<nitor_core::schedule::Event>,
    pub place: Option<nitor_core::schedule::Place>,
    pub os2l: Option<u16>,
    pub os2l_lan: bool,
    pub os2l_lan_ask: bool,
    pub screen: nitor_core::screen::ScreenSync,
    /// останній кадр «Кольору з екрана» — для показу країв екрана
    pub screen_frame: Option<std::sync::Arc<nitor_core::screen::Frame>>,
    pub remote: Option<u16>,
}

impl View {
    pub fn fixture(&self, id: &str) -> Option<&Fixture> {
        self.show.fixtures.iter().find(|f| f.id == id)
    }

    pub fn channels(&self, f: &Fixture) -> &[String] {
        self.show.profiles.get(&f.profile).map_or(&[], |v| v.as_slice())
    }

    pub fn segs(&self, f: &Fixture) -> usize {
        segment_count(self.channels(f))
    }

    /// Скільки клітинок у смузі LED-бару на плитці; 0 — прилад не бар (кругла «лампа»). Бар — і модель
    /// типу «LED-бар» з бібліотеки в будь-якому режимі (напр. WASH 243 у H001 — одна клітинка на всю смугу).
    pub fn bar_cells(&self, f: &Fixture) -> usize {
        let n = self.segs(f);
        let bar_model =
            || f.model.as_ref().and_then(|m| nitor_core::library::find(&m.m, &m.n)).is_some_and(|lm| lm.t == "bar");
        if n > 1 || bar_model() { n } else { 0 }
    }

    /// Остання адреса приладу.
    pub fn end(&self, f: &Fixture) -> usize {
        f.address as usize + self.channels(f).len().saturating_sub(1)
    }

    pub fn next_free_address(&self) -> i64 {
        let end = self.show.fixtures.iter().map(|f| self.end(f)).max().unwrap_or(0);
        (end + 1).min(DMX_CHANNELS) as i64
    }

    pub fn effect_running(&self) -> bool {
        self.show.effect.kind != EffectKind::None
    }
}

/// Елемент вибору: прилад цілком (`seg: None`) або сегмент.
#[derive(Clone)]
pub struct SelItem {
    pub id: String,
    pub seg: Option<usize>,
}

/// Чернетка ефекту: повзунки належать користувачу, поки ефект не запущено.
pub struct EffDraft {
    pub kind: EffectKind,
    /// 1..100 (логарифмічна шкала швидкості)
    pub speed: f32,
    /// 0..100 %
    pub spread: f32,
    pub colors: Vec<Rgb>,
    pub by_seg: bool,
    pub beat: bool,
    pub beat_pulse: bool,
    pub order: nitor_core::effects::Order,
    pub synced: bool,
}

pub fn speed_from_slider(x: f32) -> f64 {
    0.05 * 10f64.powf(x as f64 / 40.0)
}

pub fn slider_from_speed(s: f64) -> f32 {
    (40.0 * (s / 0.05).log10()).round() as f32
}

pub struct Toast {
    pub text: String,
    pub info: bool,
    pub born: Instant,
    pub until: Instant,
    /// номер для власної області egui: повідомлення рухаються незалежно
    pub seq: u64,
    /// кнопка «Повернути»: скасовує цей крок, поки він останній у списку скасування
    pub undo: Option<&'static str>,
}

/// Скільки повідомлень видно одночасно (старіші зникають).
pub const TOASTS_MAX: usize = 3;

/// Скільки показується повідомлення (WCAG 2.2.1): довше для довшого тексту, близько 0,3 с на слово,
/// але не менше 3,5 с; помилка — удвічі довше, щоб устигнути прочитати, що робити. Під мишею
/// повідомлення не зникає, хрестиком помилку можна закрити раніше.
pub fn toast_time(text: &str, info: bool) -> Duration {
    let words = text.split_whitespace().count() as u64;
    let t = Duration::from_millis((1500 + 300 * words).max(3500));
    if info { t } else { t * 2 }
}

/// Дії з меню, гарячих клавіш і вікон підтвердження.
#[derive(Clone, Debug)]
pub enum Act {
    Cmd(Command),
    StaticTo {
        index: usize,
        ids: Vec<String>,
    },
    Clear,
    RunEffect(Vec<String>),
    RunEffectSelected,
    StopEffect,
    StopEffectOn(Vec<String>),
    SelectWhole(String),
    SelectSameProfile(String),
    OpenProps(String),
    Duplicate(String),
    /// «Колір з екрана»: прилади (id) не беруть (`true`) чи знову беруть колір з екрана
    ScreenSkip(Vec<String>, bool),
    DeleteFixtures {
        ids: Vec<String>,
        close_props: bool,
    },
    CopyColor,
    PasteColor,
    AddPaletteColor,
    /// Зберегти колір першого вибраного приладу в палітру.
    SaveColor,
    DeleteColor(usize),
    ClearPalette,
    RecallScene {
        name: String,
        fade: f64,
    },
    AskOverwriteScene(String),
    SaveScene(String),
    SaveSceneFile(String),
    /// Показати файл сцени в провіднику.
    RevealSceneFile(String),
    DeleteScene(String),
    AskNewScene,
    OpenSceneFile,
    OpenAdd,
    SelectAll,
    SelectNone,
    SelectInvert,
    Undo,
    Redo,
    Blackout,
    /// «Видалити» на клавіатурі: вибрані прилади (Ctrl+Z повертає).
    DeleteSelected,
    /// Поміняти місцями «Ефекти» і «Сцени».
    SwapSide,
    /// Показати чи сховати назву кнопки верхньої панелі (`clear`, `flash`, `blackout`).
    ToggleShortButton(&'static str),
    /// Плавність «Очистити» (`clear`) чи Blackout (`blackout`), секунди, або частота «Спалаху» (`flash`), Гц.
    LightPref(&'static str, f64),
    /// Вікно точної частоти «Спалаху» під кнопкою.
    FlashConfig(egui::Rect),
    /// Сховати знаки «?» з поясненнями.
    HideHelp,
    /// Закінчити редагування вигляду головного екрана.
    StartLayoutEdit,
    /// «Готово» чи Esc: змінений вигляд — спитати, зберегти чи ні
    AskEndLayoutEdit,
    EndLayoutEdit,
    DiscardLayoutEdit,
    CheckUpdate,
    OpenUpdate,
    OpenSettings(Option<crate::dialogs::Tab>),
    TextOp(egui::Id, TextOp),
    ResetKeys,
    AskNewGroup,
    SaveGroup(String),
    AskRenameGroup(String),
    RenameGroup(String, String),
    DeleteGroup(String),
    AskOperator,
    EnterOperator(String),
    AskExitOperator,
    ExitOperator(String),
    Quit,
}

/// Чим тримають «Спалах»: клавішею, кнопкою миші чи кнопкою MIDI-контролера.
#[derive(Clone, PartialEq)]
pub enum FlashHold {
    Key(egui::Key),
    Pointer,
    Midi(String),
}

/// Повний білий «Спалаху» за замовчуванням (і RGB, і W).
pub const FLASH_WHITE: StaticSource =
    StaticSource::Custom { hex: Rgb(255, 255, 255), hex_w: Some(Rgb(255, 255, 255)), w: 255 };

#[derive(Clone, Copy, Debug)]
pub enum TextOp {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

pub struct App {
    pub core: Core,
    pub updater: Updater,
    pub v: View,
    pub sel: Vec<String>,
    pub last_color: Rgb,
    pub eff: EffDraft,
    /// виділення рамкою: де почали тягнути і що було вибрано до того
    pub band: Option<(egui::Pos2, Vec<String>)>,
    /// плитки приладів цього кадру (для виділення рамкою)
    pub tile_rects: Vec<(String, egui::Rect)>,
    /// відкрите налаштування «Спалаху»: кнопка, під якою воно показане
    pub flash_cfg: Option<egui::Rect>,
    pub scene_name: String,
    pub scene_with_effect: bool,
    pub scene_fade: f64,
    pub monitor_open: bool,
    /// редагування вигляду головного екрана (олівець): ширина й порядок стовпців
    pub layout_edit: bool,
    /// вигляд до редагування: до нього повертає «Не зберігати»
    pub layout_was: Prefs,
    /// ширина стовпців, поки тягнуть межу (у налаштування — коли відпустили)
    pub col_live: Option<std::collections::BTreeMap<String, f32>>,
    /// анімація обміну стовпців: коли почали і де стовпці були до того
    pub col_anim: Option<(f64, Vec<(&'static str, egui::Rect)>)>,
    /// коли «Ефекти» і «Сцени» помінялися місцями (для анімації)
    pub side_anim: Option<f64>,
    /// де стовпці намальовано в цьому кадрі
    pub col_rects: Vec<(&'static str, egui::Rect)>,
    /// у заголовку тісно: кнопки лише зі значками
    pub top_compact: bool,
    /// вільне місце в заголовку (без розгорнутих при наведенні назв): чи вміститься назва кнопки
    pub title_slack: f32,
    /// цього кадру в заголовку розгорнута назва кнопки під мишею
    pub title_open: bool,
    /// коли востаннє натиснули Esc (чи було відкрите вікно або меню) — для затримки перед «Закрити Nitor?»
    pub esc_t: f64,
    /// Розмір вікна в попередньому кадрі: змінився — анімації одразу на місці (`anim::set_snap`).
    pub last_size: egui::Vec2,
    /// Розгорнути вікно, щойно воно з'явиться; значення — розмір для «Відновити» (`maximize_after_show`).
    pub maximize_later: Option<egui::Vec2>,
    pub toasts: Vec<Toast>,
    /// у системі вимкнено анімацію (зчитано під час запуску)
    pub sys_reduce_motion: bool,
    /// елемент, що мав фокус перед відкриттям вікна: після закриття фокус повертається на нього
    pub focus_back: Option<egui::Id>,
    pub dialog_was: bool,
    pub toast_seq: u64,
    pub flash: HashMap<&'static str, Instant>,
    pub color_clipboard: Option<(Rgb, u8)>,
    pub settings: Option<SettingsState>,
    pub add: Option<AddState>,
    pub lib: Option<LibState>,
    pub modes: Option<ModesState>,
    pub props: Option<PropsState>,
    pub upd_dlg: bool,
    pub ui_dlg: Option<UiDlg>,
    pub menu: Option<MenuState>,
    /// меню, запитане в цьому кадрі (найглибший елемент — першим)
    pub pending_menu: Option<Vec<crate::menus::Item>>,
    pub udmx_devices: Vec<UdmxDevice>,
    pub ports: Vec<SerialPortInfo>,
    pub tested: BTreeSet<u16>,
    pub update_tried: bool,
    pub quitting: bool,
    pub wheel: Option<egui::TextureHandle>,
    pub pending_text_op: Option<(egui::Id, TextOp, u8)>,
    /// вікно запуску (поки воно є, програма ще не відкрита)
    pub splash: Option<crate::splash::Splash>,
    /// вікно запуску щойно стало головним: розмір вікна, якого чекаємо, і крайній строк
    pub main_pending: Option<(egui::Vec2, std::time::Instant)>,
    /// перший кадр ще має дочекатися перевірки оновлень (момент запуску програми)
    pub boot: Option<std::time::Instant>,
    /// інша копія програми просить показати вікно
    pub show_request: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// інсталятор просить завершити роботу
    pub quit_request: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// кадр, на якому зробити знімок (режим NITOR_SCREENSHOT)
    pub shot_frame: Option<u64>,
    pub flash_hold: Option<FlashHold>,
    /// Плитку перетягують на плані: прилад і зсув від його місця.
    pub plan_drag: Option<(String, egui::Vec2)>,
    /// Правий клік був по копії плитки на плані (її номер) — для пункту «Прибрати цю копію».
    pub menu_copy: Option<usize>,
    pub audio: Option<crate::audio::Audio>,
    /// Захоплення екрана для «Кольору з екрана» (поки режим увімкнено).
    pub screen: Option<crate::screen::Capture>,
    /// Назви моніторів для налаштувань і коли їх прочитали (час egui): список оновлюється, поки розділ відкритий.
    pub monitors: Vec<String>,
    pub monitors_t: Option<f64>,
    pub midi: Option<crate::midi::Midi>,
    pub midi_error: String,
    /// Дія, якій чекаємо повідомлення MIDI (режим «Навчити»).
    pub midi_learn: Option<String>,
    pub os2l: Option<crate::os2l::Server>,
    /// Помилка сервера OS2L для порту, який не вдалося відкрити.
    pub os2l_error: Option<(u16, String)>,
    pub remote: Option<crate::remote::Server>,
    pub remote_error: Option<(u16, String)>,
    /// Встановлення драйвера WinUSB триває; результат — коли завершиться.
    pub winusb: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    /// Автозапуск з Windows (читається з реєстру, коли відкрили вкладку).
    pub autostart: Option<bool>,
    /// коли почали утримувати «Вийти з режиму оператора» (без PIN)
    pub exit_hold: Option<Instant>,
    /// питання про доступ VirtualDJ з мережі вже показано цього запуску
    pub os2l_asked: bool,
}

impl App {
    pub fn new(core: Core, updater: Updater) -> App {
        let v = snapshot(&core);
        let mut app = App {
            core,
            updater,
            v,
            sel: vec![],
            last_color: Rgb(255, 0, 0),
            eff: EffDraft {
                kind: EffectKind::Rainbow,
                speed: 40.0,
                spread: 100.0,
                colors: vec![],
                by_seg: true,
                beat: false,
                beat_pulse: false,
                order: Default::default(),
                synced: false,
            },
            band: None,
            tile_rects: vec![],
            flash_cfg: None,
            scene_name: String::new(),
            scene_with_effect: false,
            scene_fade: 1.0,
            monitor_open: false,
            layout_edit: false,
            layout_was: Prefs::default(),
            col_live: None,
            col_anim: None,
            side_anim: None,
            col_rects: vec![],
            top_compact: false,
            title_slack: 0.0,
            title_open: false,
            esc_t: 0.0,
            last_size: egui::Vec2::ZERO,
            maximize_later: None,
            toasts: vec![],
            sys_reduce_motion: crate::winshell::system_reduce_motion(),
            focus_back: None,
            dialog_was: false,
            toast_seq: 0,
            flash: HashMap::new(),
            color_clipboard: None,
            settings: None,
            add: None,
            lib: None,
            modes: None,
            props: None,
            upd_dlg: false,
            ui_dlg: None,
            menu: None,
            pending_menu: None,
            udmx_devices: vec![],
            ports: vec![],
            tested: BTreeSet::new(),
            update_tried: false,
            quitting: false,
            wheel: None,
            pending_text_op: None,
            splash: None,
            main_pending: None,
            boot: None,
            show_request: Default::default(),
            quit_request: Default::default(),
            shot_frame: None,
            flash_hold: None,
            plan_drag: None,
            menu_copy: None,
            audio: None,
            screen: None,
            monitors: vec![],
            monitors_t: None,
            midi: None,
            midi_error: String::new(),
            midi_learn: None,
            os2l: None,
            os2l_error: None,
            remote: None,
            remote_error: None,
            winusb: None,
            autostart: None,
            exit_hold: None,
            os2l_asked: false,
        };
        app.sync_effect_draft();
        let warning = app.core.lock().engine.load_warning.clone();
        if let Some(w) = warning {
            app.toast(&w, false);
        }
        app
    }

    pub fn refresh(&mut self) {
        self.v = snapshot(&self.core);
        nitor_ui::widgets::set_show_keys(!self.v.prefs.hide_keys);
        nitor_ui::widgets::set_show_help(!self.v.prefs.hide_help);
        nitor_ui::anim::set_reduced_motion(self.reduce_motion());
        // вибір без видалених приладів
        let ids: BTreeSet<String> = self.v.show.fixtures.iter().map(|f| f.id.clone()).collect();
        self.sel.retain(|s| ids.contains(s.split('#').next().unwrap_or("")));
        self.sync_effect_draft();
    }

    /// Поки ефект працює, чернетка — та, що в рушії (сцена могла її змінити).
    fn sync_effect_draft(&mut self) {
        let e = &self.v.show.effect;
        if e.kind != EffectKind::None {
            self.eff.kind = e.kind;
            self.eff.colors = e.colors.clone();
        }
        if e.kind != EffectKind::None || !self.eff.synced {
            self.eff.speed = slider_from_speed(e.speed).clamp(1.0, 100.0);
            self.eff.spread = (e.spread * 100.0).round() as f32;
            self.eff.by_seg = e.by_segment;
            self.eff.beat = e.beat;
            self.eff.beat_pulse = e.beat_pulse;
            self.eff.order = e.order;
            self.eff.synced = true;
        }
    }

    // ---------------------------------------------------------- команди --
    /// Надсилає команду рушію; помилку показує сповіщенням. `true` — виконано.
    pub fn send(&mut self, cmd: Command) -> bool {
        let r = self.core.send(cmd);
        let ok = match r {
            Ok(Some(note)) => {
                self.toast(&note, true);
                true
            }
            Ok(None) => true,
            Err(e) => {
                self.toast(&e, false);
                false
            }
        };
        self.refresh();
        ok
    }

    pub fn toast(&mut self, text: &str, info: bool) {
        let (text, now) = (cap(text), Instant::now());
        let until = now + toast_time(&text, info);
        // те саме повідомлення ще раз — лише довше показується, без дубля
        if let Some(t) = self.toasts.iter_mut().find(|t| t.text == text && t.info == info) {
            t.until = until;
            return;
        }
        self.toast_seq += 1;
        self.toasts.push(Toast { text, info, born: now, until, seq: self.toast_seq, undo: None });
        if self.toasts.len() > TOASTS_MAX {
            self.toasts.remove(0);
        }
    }

    /// Повідомлення про виконану дію з кнопкою «Повернути» (замість питання «Ви впевнені?»).
    /// `step` — назва кроку скасування; кнопка зникає, щойно після нього зробили щось інше.
    pub fn toast_undo(&mut self, text: &str, step: &'static str) {
        self.toast(text, true);
        if let Some(t) = self.toasts.last_mut() {
            t.undo = Some(step);
            t.until = t.until.max(Instant::now() + Duration::from_secs(6));
        }
    }

    pub fn flash(&mut self, key: &'static str) {
        self.flash.insert(key, Instant::now());
    }

    pub fn flashing(&self, key: &str) -> bool {
        self.flash.get(key).is_some_and(|t| t.elapsed() < Duration::from_millis(1400))
    }

    // ------------------------------------------------------------- вибір --
    pub fn sel_items(&self) -> Vec<SelItem> {
        self.sel
            .iter()
            .filter_map(|s| {
                let (fid, k) = match s.split_once('#') {
                    Some((f, k)) => (f, k.parse::<usize>().ok()),
                    None => (s.as_str(), None),
                };
                self.v.fixture(fid).map(|_| SelItem { id: fid.to_string(), seg: k })
            })
            .collect()
    }

    /// Прилади у виборі (без повторів, у порядку вибору).
    pub fn sel_fixtures(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for it in self.sel_items() {
            if !out.contains(&it.id) {
                out.push(it.id);
            }
        }
        out
    }

    /// Колір елемента вибору: r g b w (сегмент — свій RGB).
    pub fn item_color(&self, it: &SelItem) -> Option<Fixture> {
        let f = self.v.fixture(&it.id)?;
        let mut c = f.clone();
        if let Some(k) = it.seg {
            if let Some(Some(s)) = f.segs.as_ref().and_then(|s: &Segs| s.get(k)) {
                (c.r, c.g, c.b) = (s[0], s[1], s[2]);
            }
        }
        Some(c)
    }

    pub fn first_sel_color(&self) -> Option<(Rgb, u8)> {
        let it = self.sel_items().into_iter().next()?;
        let c = self.item_color(&it)?;
        Some((Rgb(c.r, c.g, c.b), c.w))
    }

    pub fn sel_description(&self) -> String {
        let items = self.sel_items();
        let whole = items.iter().filter(|i| i.seg.is_none()).count();
        let segs = items.len() - whole;
        let mut parts = vec![];
        if whole > 0 {
            parts.push(format!("приладів: {whole}"));
        }
        if segs > 0 {
            parts.push(format!("сегментів: {segs}"));
        }
        parts.join(", ")
    }

    /// Клік — вибрати лише цей прилад/сегмент (повторний клік знімає вибір).
    /// Shift + клік — додати до вибору або прибрати з нього.
    pub fn pick(&mut self, id: &str, multi: bool) {
        let fid = id.split('#').next().unwrap_or("").to_string();
        if multi {
            if let Some(i) = self.sel.iter().position(|s| s == id) {
                self.sel.remove(i);
            } else {
                // прилад цілком і його сегменти взаємовиключні
                let is_seg = id.contains('#');
                self.sel.retain(|x| !(x != id && x.split('#').next() == Some(&fid) && (!is_seg || !x.contains('#'))));
                self.sel.push(id.to_string());
            }
        } else {
            let only = self.sel.len() == 1 && self.sel[0] == id;
            self.sel.clear();
            if !only {
                self.sel.push(id.to_string());
            }
        }
    }

    pub fn select_only(&mut self, id: &str) {
        self.sel = vec![id.to_string()];
    }

    /// Стрілки на вкладці «Прилади»: ← → — попередній і наступний прилад, ↑ ↓ — найближчий у ряду вище
    /// чи нижче. Нічого не вибрано — будь-яка стрілка вибирає перший прилад.
    pub fn arrow_select(&mut self, key: egui::Key) {
        use egui::Key::*;
        if !matches!(key, ArrowLeft | ArrowRight | ArrowUp | ArrowDown) {
            return;
        }
        let ids: Vec<String> = self.v.show.fixtures.iter().map(|f| f.id.clone()).collect();
        let cur = self.sel.last().and_then(|s| s.split('#').next()).and_then(|id| ids.iter().position(|x| x == id));
        let Some(i) = cur else {
            if let Some(first) = ids.first() {
                self.select_only(first);
            }
            return;
        };
        let next = match key {
            ArrowLeft => i.checked_sub(1),
            ArrowRight => Some(i + 1).filter(|n| *n < ids.len()),
            _ => {
                // за розташуванням плиток з останнього кадру: ближчий по вертикалі, далі — по горизонталі
                let rect = |id: &str| self.tile_rects.iter().find(|(t, _)| t == id).map(|(_, r)| *r);
                let Some(from) = rect(&ids[i]) else { return };
                let down = key == ArrowDown;
                ids.iter()
                    .enumerate()
                    .filter_map(|(n, id)| Some((n, rect(id)?)))
                    .filter(|(_, r)| if down { r.top() >= from.bottom() } else { r.bottom() <= from.top() })
                    .min_by(|(_, a), (_, b)| {
                        let d =
                            |r: &egui::Rect| ((r.center().y - from.center().y).abs(), (r.left() - from.left()).abs());
                        d(a).partial_cmp(&d(b)).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(n, _)| n)
            }
        };
        if let Some(n) = next {
            self.select_only(&ids[n]);
        }
    }

    /// «Зменшити рух» діє: власний вибір, а без нього — як у системі.
    pub fn reduce_motion(&self) -> bool {
        self.v.prefs.reduce_motion.unwrap_or(self.sys_reduce_motion)
    }

    pub fn set_prefs(&mut self, f: impl FnOnce(&mut Prefs)) {
        let mut p = self.v.prefs.clone();
        f(&mut p);
        self.send(Command::SetPrefs(p));
    }

    pub fn effect_patch(&self) -> EffectPatch {
        EffectPatch {
            kind: None,
            ids: None,
            speed: Some((speed_from_slider(self.eff.speed) * 1000.0).round() / 1000.0),
            spread: Some(self.eff.spread as f64 / 100.0),
            colors: Some(self.eff.colors.clone()),
            by_segment: Some(self.eff.by_seg),
            beat: Some(self.eff.beat),
            beat_pulse: Some(self.eff.beat_pulse),
            order: Some(self.eff.order),
        }
    }

    /// Зміна параметрів працюючого ефекту.
    pub fn live_effect_update(&mut self) {
        if self.v.effect_running() {
            let p = self.effect_patch();
            self.send(Command::SetEffect(p));
        }
    }

    pub fn set_color(&mut self, values: ColorValues) {
        if self.sel.is_empty() {
            self.toast("Спершу виберіть прилади", false);
            return;
        }
        let ids = self.sel.clone();
        self.send(Command::SetColor { ids, values });
    }

    pub fn pick_color(&mut self, c: Rgb) {
        self.last_color = c;
        self.set_color(ColorValues { hex: Some(c), ..Default::default() });
    }

    pub fn clear_colors(&mut self) {
        let ids = self.sel.clone();
        self.send(Command::Clear { ids });
    }

    /// «Спалах» натиснули: на вибрані прилади (або всі), поки не відпустять.
    pub fn flash_start(&mut self, src: FlashSource, hold: FlashHold) {
        if self.flash_hold.is_none() && self.send(Command::Flash(Some(src))) {
            self.flash_hold = Some(hold);
        }
    }

    pub fn flash_color(&mut self, source: StaticSource, hold: FlashHold) {
        let ids = self.sel.clone();
        self.flash_start(FlashSource::Color { ids, source }, hold);
    }

    /// Відпускання «Спалаху»: клавішу відпустили, кнопку миші відпустили або вікно втратило фокус.
    pub fn flash_release(&mut self, ctx: &Context) {
        let Some(hold) = self.flash_hold.clone() else { return };
        let up = ctx.input(|i| match hold {
            // кнопку контролера відпускають у midi_tick; вікно при цьому може бути не у фокусі
            FlashHold::Midi(_) => false,
            FlashHold::Pointer => !i.focused || !i.pointer.any_down(),
            FlashHold::Key(k) => {
                !i.focused
                    || i.events.iter().any(|e| {
                        matches!(e, egui::Event::Key { key, physical_key, pressed: false, .. }
                            if physical_key.unwrap_or(*key) == k)
                    })
            }
        });
        if up {
            self.flash_hold = None;
            self.send(Command::Flash(None));
        }
    }

    /// Звук для ударів потрібен, лише поки працює ефект «у такт музиці».
    /// Сервер OS2L працює, поки його ввімкнено; порт, що не відкрився, не пробуємо щокадру.
    pub fn os2l_tick(&mut self) {
        let want = self.v.os2l;
        if self.os2l.as_ref().map(|s| s.port) == want
            || (want.is_some() && self.os2l_error.as_ref().map(|e| e.0) == want)
        {
            return;
        }
        self.os2l = None;
        self.os2l_error = None;
        if let Some(port) = want {
            match crate::os2l::Server::start(self.core.clone(), port) {
                Ok(s) => self.os2l = Some(s),
                Err(e) => {
                    log::warn!("OS2L: {e}");
                    self.os2l_error = Some((port, e));
                }
            }
        }
    }

    /// Доступ з мережі лишився відкритим від старішої версії — раз за запуск питаємо, чи він потрібен.
    /// До відповіді зв'язок не розриваємо; у режимі оператора чекаємо виходу з нього.
    pub fn os2l_lan_question(&mut self) {
        if self.os2l_asked
            || !self.v.os2l_lan_ask
            || self.v.os2l.is_none()
            || self.v.operator
            || self.any_dialog()
            || self.quitting
        {
            return;
        }
        self.os2l_asked = true;
        let mut d = UiDlg::confirm(
            "Де працює VirtualDJ?",
            "Зараз Nitor приймає команди VirtualDJ з усієї мережі, а пароля там немає: будь-хто в ній може вмикати \
             ваші сцени. Якщо VirtualDJ на цьому комп'ютері, доступ з мережі варто закрити. Змінити вибір можна в \
             «Налаштування → VirtualDJ».",
            "На цьому комп'ютері",
            false,
            Act::Cmd(Command::SetOs2lLan(false)),
        );
        d.cancel = None;
        d.alt = Some(("На іншому".into(), Act::Cmd(Command::SetOs2lLan(true))));
        self.ui_dlg = Some(d);
    }

    /// Пульт з телефона працює, поки його ввімкнено й задано PIN.
    pub fn remote_tick(&mut self) {
        let want = self.v.remote.filter(|_| self.v.has_pin);
        if self.remote.as_ref().map(|s| s.port) == want
            || (want.is_some() && self.remote_error.as_ref().map(|e| e.0) == want)
        {
            return;
        }
        self.remote = None;
        self.remote_error = None;
        if let Some(port) = want {
            match crate::remote::Server::start(self.core.clone(), port) {
                Ok(s) => self.remote = Some(s),
                Err(e) => {
                    log::warn!("Пульт: {e}");
                    self.remote_error = Some((port, e));
                }
            }
        }
    }

    /// Розклад має хоч одну увімкнену подію.
    pub fn schedule_active(&self) -> bool {
        self.v.schedule.iter().any(|e| e.on)
    }

    pub fn audio_tick(&mut self) {
        let e = &self.v.show.effect;
        let want = (e.kind != EffectKind::None && e.beat && self.v.audio != AudioSource::Off).then_some(self.v.audio);
        if self.audio.as_ref().map(|a| a.source) != want {
            self.audio = want.map(|s| crate::audio::Audio::start(self.core.clone(), s));
        }
    }

    /// «Колір з екрана»: захоплення працює, поки режим увімкнено; інший монітор — перезапуск.
    pub fn screen_tick(&mut self) {
        let want = self.v.screen.on.then_some(self.v.screen.monitor);
        if self.screen.as_ref().map(|c| c.monitor) != want {
            self.screen = want.map(|m| crate::screen::Capture::start(self.core.clone(), m));
        }
    }

    /// MIDI: порти відкриваються лише з прив'язками чи в навчанні; повідомлення — у дії.
    pub fn midi_tick(&mut self, ctx: &Context) {
        // незавершене «Навчити» не переходить у режим оператора: його кнопка переписала б прив'язку
        if self.v.operator {
            self.midi_learn = None;
        }
        if self.midi.is_none() && self.midi_error.is_empty() && (!self.v.midi.is_empty() || self.midi_learn.is_some()) {
            self.midi_connect(ctx);
        }
        let msgs: Vec<(String, MidiValue)> = self.midi.as_ref().map(|m| m.rx.try_iter().collect()).unwrap_or_default();
        for (key, val) in msgs {
            if let Some(action) = self.midi_learn.take() {
                let mut m = self.v.midi.clone();
                m.retain(|b| b.action != action);
                m.push(MidiBinding { key, action });
                self.set_midi(m);
                continue;
            }
            let Some(action) = self.v.midi.iter().find(|b| b.key == key).map(|b| b.action.clone()) else { continue };
            self.midi_action(ctx, &key, &action, val);
        }
    }

    pub fn midi_connect(&mut self, ctx: &Context) {
        self.midi = None;
        match crate::midi::open(ctx.clone()) {
            Ok(m) => {
                self.midi_error.clear();
                self.midi = Some(m);
                self.midi_leds();
            }
            Err(e) => {
                log::warn!("MIDI недоступне: {e}");
                self.midi_error = e;
            }
        }
    }

    pub fn set_midi(&mut self, m: Vec<MidiBinding>) {
        self.send(Command::SetMidi(m));
        self.midi_leds();
    }

    /// Пади APC mini mk2 світяться кольором дії.
    pub fn midi_leds(&mut self) {
        let Some(midi) = self.midi.as_mut() else { return };
        if !midi.has_apc() {
            return;
        }
        for note in 0..64u8 {
            midi.send(&[0x90, note, 0]);
        }
        for b in &self.v.midi {
            let color = if let Some(n) = b.action.strip_prefix("static").and_then(|n| n.parse::<usize>().ok()) {
                self.v.show.static_colors.get(n.wrapping_sub(1)).map(|c| c.hex)
            } else if b.action.starts_with("scene:") {
                Some(Rgb(0, 0, 255))
            } else if b.action.starts_with("group:") {
                Some(Rgb(0, 255, 0))
            } else {
                None
            };
            if let Some(msg) = color.and_then(|c| nitor_core::midi::apc_led(&b.key, c)) {
                midi.send(&msg);
            }
        }
    }

    fn midi_action(&mut self, ctx: &Context, key: &str, action: &str, val: MidiValue) {
        let level = |v: u8| v as f32 / 127.0;
        match (action, val) {
            ("master", MidiValue::Level(v)) => {
                self.send(Command::SetMaster((level(v) * 255.0).round() as u8));
            }
            ("speed", MidiValue::Level(v)) => {
                self.eff.speed = 1.0 + (level(v) * 99.0).round();
                self.live_effect_update();
            }
            (_, MidiValue::Level(_)) if nitor_core::midi::is_level(action) => {}
            // кнопка, прив'язана до регулятора: натиснуто — понад половину
            (_, MidiValue::Level(v)) => self.midi_action(ctx, key, action, MidiValue::Button(v >= 64)),
            ("flash", MidiValue::Button(down)) => {
                if down {
                    self.flash_color(FLASH_WHITE, FlashHold::Midi(key.into()));
                } else if self.flash_hold == Some(FlashHold::Midi(key.into())) {
                    self.flash_hold = None;
                    self.send(Command::Flash(None));
                }
            }
            (_, MidiValue::Button(false)) => {}
            (a, MidiValue::Button(true)) => {
                if let Some(name) = a.strip_prefix("scene:") {
                    let fade = self.scene_fade;
                    self.send(Command::RecallScene { name: name.into(), fade });
                } else if let Some(name) = a.strip_prefix("group:") {
                    self.pick_group(name, false);
                } else {
                    self.run_hotkey(ctx, a);
                }
            }
        }
    }

    /// Групи з однією зміною (додати, перейменувати, видалити).
    fn set_groups(&mut self, f: impl FnOnce(&mut indexmap::IndexMap<String, Vec<String>>)) {
        let mut g = self.v.show.groups.clone();
        f(&mut g);
        self.send(Command::SetGroups(g));
    }

    /// Клік по групі виділяє її прилади; Shift + клік додає їх до виділення.
    pub fn pick_group(&mut self, name: &str, add: bool) {
        let ids = self.v.show.groups.get(name).cloned().unwrap_or_default();
        if !add {
            self.sel.clear();
        }
        for id in ids {
            if !self.sel.contains(&id) {
                self.sel.retain(|s| s.split('#').next() != Some(&id));
                self.sel.push(id);
            }
        }
    }

    pub fn undo(&mut self, redo: bool) {
        let step = if redo { self.v.redo } else { self.v.undo };
        if self.send(if redo { Command::Redo } else { Command::Undo }) {
            // що саме скасовано чи повторено — назва кроку, а не просто «дію»
            let label = step.map(Command::undo_label).filter(|l| *l != "дію");
            let text = match (redo, label) {
                (false, Some(l)) => format!("Скасовано {l}"),
                (true, Some(l)) => format!("Повторено {l}"),
                (false, None) => "Дію скасовано".into(),
                (true, None) => "Дію повторено".into(),
            };
            // повідомлення «… видалено» про скасований крок уже неправдиве
            if !redo {
                self.toasts.retain(|t| t.undo.is_none() || t.undo != step);
            }
            self.toast(&text, true);
        }
    }

    pub fn select_invert(&mut self) {
        // вибраний прилад → знімається; вибрані сегменти → вибираються решта сегментів того ж приладу;
        // невибраний прилад → вибирається повністю
        let items = self.sel_items();
        let whole: BTreeSet<String> = items.iter().filter(|i| i.seg.is_none()).map(|i| i.id.clone()).collect();
        let segs: BTreeSet<String> = items.iter().filter_map(|i| i.seg.map(|k| format!("{}#{k}", i.id))).collect();
        let mut out = vec![];
        for f in &self.v.show.fixtures {
            if whole.contains(&f.id) {
                continue;
            }
            let mine: Vec<String> = (0..self.v.segs(f)).map(|k| format!("{}#{k}", f.id)).collect();
            if mine.iter().any(|id| segs.contains(id)) {
                out.extend(mine.into_iter().filter(|id| !segs.contains(id)));
            } else {
                out.push(f.id.clone());
            }
        }
        self.sel = out;
    }

    pub fn run_effect(&mut self, ids: Vec<String>) {
        let mut p = self.effect_patch();
        p.kind = Some(self.eff.kind);
        p.ids = Some(ids);
        self.send(Command::SetEffect(p));
    }

    pub fn duplicate(&mut self, id: &str) {
        let Some(f) = self.v.fixture(id).cloned() else { return };
        let before = self.v.show.fixtures.len();
        let channels = self.v.channels(&f).to_vec();
        let spec = nitor_core::engine::ProfileSpec {
            profile: f.profile.clone(),
            channels: f.model.as_ref().map(|_| channels),
            model: f.model.clone(),
        };
        let address = self.v.next_free_address() as u16;
        if self.send(Command::AddFixture { spec, name: format!("{} (копія)", f.name), address, count: 1 }) {
            if let Some(n) = self.v.show.fixtures.get(before) {
                let id = n.id.clone();
                self.select_only(&id);
            }
        }
    }

    // --------------------------------------------------------------- дії --
    pub fn act(&mut self, ctx: &Context, a: Act) {
        match a {
            Act::Cmd(c) => {
                self.send(c);
            }
            Act::StaticTo { index, ids } => {
                if let Some(c) = self.v.show.static_colors.get(index) {
                    self.last_color = c.hex;
                }
                self.send(Command::StaticColor { ids, source: StaticSource::Index(index) });
            }
            Act::Clear => self.clear_colors(),
            Act::RunEffect(ids) => self.run_effect(ids),
            Act::RunEffectSelected => {
                let picked = self.sel_fixtures();
                let ids = if picked.is_empty() {
                    self.v.show.fixtures.iter().map(|f| f.id.clone()).collect()
                } else {
                    picked
                };
                self.run_effect(ids);
                self.flash("effApply");
            }
            Act::StopEffect => {
                self.send(Command::SetEffect(EffectPatch { kind: Some(EffectKind::None), ..Default::default() }));
            }
            Act::StopEffectOn(fids) => {
                let rest: Vec<String> = self.v.show.effect.ids.iter().filter(|x| !fids.contains(x)).cloned().collect();
                let p = if rest.is_empty() {
                    EffectPatch { kind: Some(EffectKind::None), ..Default::default() }
                } else {
                    EffectPatch { ids: Some(rest), ..Default::default() }
                };
                self.send(Command::SetEffect(p));
            }
            Act::SelectWhole(fid) => self.pick(&fid, false),
            Act::SelectSameProfile(p) => {
                self.sel = self.v.show.fixtures.iter().filter(|f| f.profile == p).map(|f| f.id.clone()).collect();
            }
            Act::OpenProps(id) => self.open_props(&id),
            Act::Duplicate(id) => self.duplicate(&id),
            Act::ScreenSkip(ids, skip) => {
                let mut s = self.v.screen.clone();
                s.skip.retain(|id| !ids.contains(id) && self.v.show.fixtures.iter().any(|f| &f.id == id));
                if skip {
                    s.skip.extend(ids);
                }
                self.send(Command::SetScreen(s));
            }
            // без питання: видалення скасовується одним кроком, у повідомленні — «Повернути»
            Act::DeleteFixtures { ids, close_props } => {
                let names: Vec<String> =
                    self.v.show.fixtures.iter().filter(|f| ids.contains(&f.id)).map(|f| f.name.clone()).collect();
                if names.is_empty() || !self.send(Command::DeleteFixtures { ids: ids.clone() }) {
                    return;
                }
                self.sel.retain(|s| !ids.contains(&s.split('#').next().unwrap_or("").to_string()));
                if close_props {
                    self.close_props();
                }
                let text = match names.as_slice() {
                    [one] => format!("Прилад «{one}» видалено"),
                    _ => format!("Видалено приладів: {}", names.len()),
                };
                self.toast_undo(&text, "delete_fixtures");
            }
            Act::CopyColor => {
                if let Some(c) = self.first_sel_color() {
                    self.color_clipboard = Some(c);
                    self.toast(&format!("Скопійовано {}", c.0.hex()), true);
                }
            }
            Act::PasteColor => {
                if let Some((hex, w)) = self.color_clipboard {
                    self.set_color(ColorValues { hex: Some(hex), w: Some(w), ..Default::default() });
                }
            }
            Act::SaveColor => match self.first_sel_color().filter(|(c, w)| *c != Rgb::BLACK || *w > 0) {
                None => self.toast("Спершу виберіть прилад із кольором", false),
                Some((hex, w)) => {
                    if self.send(Command::AddStaticColor { name: String::new(), hex, w }) {
                        self.toast("Колір збережено в палітру", true);
                        self.flash("colorSave");
                    }
                }
            },
            Act::DeleteColor(i) => {
                let Some(name) = self.v.show.static_colors.get(i).map(|c| c.name.clone()) else { return };
                if self.send(Command::DeleteStaticColor { index: i }) {
                    self.toast_undo(&format!("Колір «{name}» видалено з палітри"), "delete_static_color");
                }
            }
            Act::AddPaletteColor => {
                let c = self.first_sel_color().map(|c| c.0).filter(|c| *c != Rgb::BLACK).unwrap_or(self.last_color);
                self.eff.colors.push(c);
                self.live_effect_update();
            }
            Act::ClearPalette => {
                self.eff.colors.clear();
                self.live_effect_update();
            }
            Act::RecallScene { name, fade } => {
                self.send(Command::RecallScene { name, fade });
            }
            Act::AskOverwriteScene(name) => {
                let t = format!("Перезаписати сцену «{name}» поточними кольорами?");
                self.ui_dlg = Some(UiDlg::confirm(&t, "", "Перезаписати", false, Act::SaveScene(name)));
            }
            Act::SaveScene(name) => {
                if !name.trim().is_empty() {
                    let with_effect = self.scene_with_effect;
                    self.send(Command::SaveScene { name: name.trim().into(), with_effect });
                }
            }
            Act::SaveSceneFile(name) => self.save_scene_file(&name),
            Act::RevealSceneFile(name) => {
                let file = self.v.show.scenes.get(&name).and_then(|s| s.file.clone()).unwrap_or_default();
                if !std::path::Path::new(&file).exists() {
                    self.toast("Файлу сцени вже немає на цьому місці", false);
                } else if let Err(e) = crate::winshell::reveal(&file) {
                    self.toast(&format!("Не вдалося відкрити папку: {e}. Файл сцени: {file}"), false);
                }
            }
            Act::DeleteScene(name) => {
                if self.send(Command::DeleteScene { name: name.clone() }) {
                    self.toast_undo(&format!("Сцену «{name}» видалено"), "delete_scene");
                }
            }
            Act::AskNewScene => self.ui_dlg = Some(UiDlg::prompt("Назва сцени", "", Act::SaveScene(String::new()))),
            Act::OpenSceneFile => self.open_scene_file(),
            Act::OpenAdd => self.open_add(),
            Act::SelectAll => self.sel = self.v.show.fixtures.iter().map(|f| f.id.clone()).collect(),
            Act::SelectNone => self.sel.clear(),
            Act::SelectInvert => self.select_invert(),
            Act::Undo => self.undo(false),
            Act::Redo => self.undo(true),
            Act::Blackout => {
                self.send(Command::Blackout(None));
            }
            Act::DeleteSelected => {
                let ids = self.sel_fixtures();
                self.act(ctx, Act::DeleteFixtures { ids, close_props: false });
            }
            Act::SwapSide => {
                self.side_anim = Some(ctx.input(|i| i.time));
                self.set_prefs(|p| p.scenes_first = !p.scenes_first)
            }
            Act::ToggleShortButton(id) => self.set_prefs(|p| {
                if p.short_buttons.iter().any(|b| b == id) {
                    p.short_buttons.retain(|b| b != id);
                } else {
                    p.short_buttons.push(id.into());
                }
            }),
            Act::LightPref(id, v) => self.set_prefs(|p| match id {
                "flash" => p.flash_rate = v,
                "clear" => p.clear_fade = v,
                _ => p.blackout_fade = v,
            }),
            Act::FlashConfig(r) => self.flash_cfg = Some(r),
            Act::StartLayoutEdit => {
                self.layout_was = self.v.prefs.clone();
                self.layout_edit = true;
            }
            Act::AskEndLayoutEdit => {
                let (now, was) = (&self.v.prefs, &self.layout_was);
                if (&now.columns, &now.col_width, now.scenes_first) == (&was.columns, &was.col_width, was.scenes_first)
                {
                    self.layout_edit = false;
                } else {
                    let mut d = UiDlg::confirm(
                        "Зберегти зміни вигляду?",
                        "Ширину й порядок стовпців змінено.",
                        "Зберегти",
                        false,
                        Act::EndLayoutEdit,
                    );
                    d.alt = Some(("Не зберігати".into(), Act::DiscardLayoutEdit));
                    self.ui_dlg = Some(d);
                }
            }
            Act::EndLayoutEdit => self.layout_edit = false,
            Act::DiscardLayoutEdit => {
                self.layout_edit = false;
                self.col_anim = Some((ctx.input(|i| i.time), self.col_rects.clone()));
                let was = self.layout_was.clone();
                self.set_prefs(|p| {
                    p.columns = was.columns;
                    p.col_width = was.col_width;
                    p.scenes_first = was.scenes_first;
                });
            }
            Act::HideHelp => {
                self.set_prefs(|p| p.hide_help = true);
                self.toast("Підказки сховано. Повернути їх можна в Налаштуваннях, на вкладці «Загальні»", true);
            }
            Act::CheckUpdate => self.updater.check(),
            Act::OpenUpdate => self.open_update_dialog(),
            Act::OpenSettings(tab) => self.open_settings(tab),
            Act::TextOp(id, op) => {
                ctx.memory_mut(|m| m.request_focus(id));
                self.pending_text_op = Some((id, op, 2));
            }
            Act::ResetKeys => self.save_keys(indexmap::IndexMap::new()),
            Act::AskNewGroup => {
                if self.sel.is_empty() {
                    self.toast("Спершу виберіть прилади для групи", false);
                } else {
                    self.ui_dlg = Some(UiDlg::prompt("Назва групи", "", Act::SaveGroup(String::new())));
                }
            }
            Act::SaveGroup(name) => {
                let ids = self.sel_fixtures();
                if !name.trim().is_empty() {
                    self.set_groups(|g| {
                        g.insert(name.trim().into(), ids);
                    });
                }
            }
            Act::AskRenameGroup(name) => {
                self.ui_dlg =
                    Some(UiDlg::prompt("Нова назва групи", &name, Act::RenameGroup(name.clone(), String::new())));
            }
            Act::RenameGroup(old, new) => {
                let new = new.trim().to_string();
                if !new.is_empty() && new != old {
                    self.set_groups(|g| {
                        if let Some(i) = g.get_index_of(&old) {
                            let ids = g.shift_remove(&old).unwrap_or_default();
                            g.shift_insert(i.min(g.len()), new, ids);
                        }
                    });
                }
            }
            Act::DeleteGroup(name) => self.set_groups(|g| {
                g.shift_remove(&name);
            }),
            Act::AskOperator => {
                let mut d = UiDlg::prompt("Увімкнути режим оператора", "", Act::EnterOperator(String::new()));
                d.text = "Лишаться сцени, кольори палітри, групи й майстер. PIN — від 4 до 8 цифр, \
                          а для пульта з телефона — щонайменше 6. Без PIN вийти можна, утримуючи кнопку виходу \
                          3 секунди."
                    .into();
                d.ok = "Увімкнути".into();
                self.ui_dlg = Some(d);
            }
            Act::EnterOperator(pin) => {
                if self.send(Command::SetPin(pin)) {
                    self.sel.clear();
                    self.send(Command::Operator { on: true, pin: String::new() });
                }
            }
            Act::AskExitOperator => {
                let mut d = UiDlg::prompt("Вийти з режиму оператора", "", Act::ExitOperator(String::new()));
                d.text = "Введіть PIN.".into();
                d.ok = "Вийти".into();
                self.ui_dlg = Some(d);
            }
            Act::ExitOperator(pin) => {
                self.send(Command::Operator { on: false, pin });
            }
            Act::Quit => self.quit(ctx),
        }
    }

    pub fn open_update_dialog(&mut self) {
        let u = self.updater.info();
        if !u.error.is_empty() && self.update_tried && !u.available {
            self.toast(&u.error, false);
            return;
        }
        self.upd_dlg = true;
    }

    // ------------------------------------------------------ файли сцен --
    fn save_scene_file(&mut self, name: &str) {
        let data = {
            let s = self.core.lock();
            scene_file::export(&s.engine, name)
        };
        let Ok(data) = data else {
            self.toast("Не вдалося підготувати файл сцени: її немає. Збережіть сцену ще раз", false);
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Зберегти сцену у файл")
            .set_file_name(scene_file::file_name(name))
            .add_filter("Сцена Nitor", &[scene_file::SCENE_EXT])
            .save_file()
        else {
            return;
        };
        let text = serde_json::to_string_pretty(&data).unwrap_or_default();
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.send(Command::SetSceneFile { name: name.into(), file: path.display().to_string() });
                self.toast(&format!("Файл збережено: {}", path.display()), true)
            }
            Err(e) => {
                self.toast(&format!("Не вдалося зберегти файл: {e}. Виберіть іншу теку, наприклад «Документи»"), false)
            }
        }
    }

    fn open_scene_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Відкрити сцену з файлу")
            .add_filter("Сцена Nitor", &[scene_file::SCENE_EXT])
            .add_filter("Усі файли", &["*"])
            .pick_file()
        else {
            return;
        };
        match scene_file::read(&path) {
            Err(e) => self.toast(&e.0, false),
            Ok(data) => {
                self.send(Command::ImportScene { data, name: None, file: Some(path.display().to_string()) });
            }
        }
    }

    // -------------------------------------------------- гарячі клавіші --
    /// Зберігає власні гарячі клавіші (збіг зі стандартними — не зберігається).
    pub fn save_keys(&mut self, mut map: indexmap::IndexMap<String, Vec<String>>) {
        map.retain(|id, ks| {
            let def = crate::hotkeys::defaults(id);
            crate::hotkeys::action_ids().contains(id) && def != *ks
        });
        self.send(Command::SetHotkeys(map));
    }

    /// Призначає дії клавіші; ці клавіші знімаються з інших дій.
    pub fn assign_keys(&mut self, id: &str, combos: Vec<String>, standard: bool) {
        let mut map = self.v.hotkeys.clone();
        for other in crate::hotkeys::action_ids() {
            if other == id {
                continue;
            }
            let ks = crate::hotkeys::keys_for(&self.v.hotkeys, &other);
            let left: Vec<String> = ks.iter().filter(|c| !combos.contains(c)).cloned().collect();
            if left.len() != ks.len() {
                let gone: Vec<String> =
                    ks.iter().filter(|c| combos.contains(c)).map(|c| crate::hotkeys::key_label(c)).collect();
                self.toast(
                    &format!("{} більше не діє для «{}»", gone.join(", "), crate::hotkeys::label_of(&other)),
                    true,
                );
                map.insert(other, left);
            }
        }
        if standard {
            map.shift_remove(id);
        } else {
            map.insert(id.to_string(), combos);
        }
        self.save_keys(map);
    }

    pub fn run_hotkey(&mut self, ctx: &Context, id: &str) {
        if let Some(n) = id.strip_prefix("static") {
            if let Ok(n) = n.parse::<usize>() {
                if n >= 1 && n - 1 < self.v.show.static_colors.len() {
                    let ids = self.sel.clone();
                    self.act(ctx, Act::StaticTo { index: n - 1, ids });
                }
            }
            return;
        }
        if id == "tap" {
            let now = self.core.now();
            self.send(Command::Beat(now));
            return;
        }
        let a = match id {
            "blackout" => Act::Blackout,
            "clear" => Act::Clear,
            "effectStop" => Act::StopEffect,
            "selectAll" => Act::SelectAll,
            "selectNone" => Act::SelectNone,
            "selectInvert" => Act::SelectInvert,
            // усе, що нижче, змінює патч чи налаштування — не для режиму оператора
            _ if self.v.operator => return,
            "deleteFixtures" => Act::DeleteSelected,
            "undo" => Act::Undo,
            "redo" => Act::Redo,
            "settings" => Act::OpenSettings(None),
            _ => return,
        };
        self.act(ctx, a);
    }

    /// Закриття вікна (хрестик, Alt+F4) — лише після підтвердження.
    pub fn request_close(&mut self) {
        if self.ui_dlg.as_ref().is_some_and(|d| matches!(d.on_ok, Act::Quit)) {
            return;
        }
        self.menu = None;
        let text = if self.schedule_active() {
            "Прожектори згаснуть, розклад не працюватиме, поки Nitor закритий."
        } else {
            "Прожектори згаснуть."
        };
        self.ui_dlg = Some(UiDlg::confirm("Закрити Nitor?", text, "Закрити", true, Act::Quit));
    }

    pub fn quit(&mut self, ctx: &Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

pub fn snapshot(core: &Core) -> View {
    let s = core.lock();
    let e = &s.engine;
    View {
        show: e.show.clone(),
        recent: e.recent_models.clone(),
        output_cfg: e.output_cfg.clone(),
        prefs: e.prefs.clone(),
        hotkeys: e.hotkeys.clone(),
        live: e.live.clone(),
        dmx: e.universe,
        undo: e.can_undo(),
        redo: e.can_redo(),
        menu_profiles: e.menu_profiles(),
        preset_fixtures: e.preset_fixtures(),
        overlaps: e.overlaps(),
        active_scene: e.active_scene.clone(),
        fade: e.fade_window(),
        output: s.output.info(),
        flashing: !e.flash.is_empty(),
        operator: e.operator,
        has_pin: e.pin.is_some(),
        audio: e.audio,
        bpm: e.tempo.bpm,
        beat_at: e.tempo.anchor,
        midi: e.midi.clone(),
        schedule: e.schedule.clone(),
        place: e.place.clone(),
        os2l: e.os2l,
        os2l_lan: e.os2l_lan,
        os2l_lan_ask: e.os2l_lan_ask,
        screen: e.screen.clone(),
        screen_frame: e.screen_frame(),
        remote: e.remote,
    }
}

/// Усі написи — з великої літери.
pub fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Колір тексту на кольоровій кнопці — той, що дає більший контраст (WCAG).
pub fn readable_text(c: Rgb) -> egui::Color32 {
    let lin = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let l = 0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2);
    if (l + 0.05) / 0.05 >= 1.05 / (l + 0.05) { nitor_ui::theme::INK } else { nitor_ui::theme::WHITE }
}

pub fn c32(c: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(c.0, c.1, c.2)
}
