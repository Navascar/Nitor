//! Головне вікно: верхня панель, прилади, колір і палітра, ефекти, сцени, DMX-монітор.

use egui::{
    Align, Align2, Color32, ColorImage, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureOptions,
    Ui, pos2, vec2,
};
use nitor_core::color::{hsv_to_rgb, rgb_to_hsv};
use nitor_core::engine::{ColorValues, EffectPatch};
use nitor_core::fixtures::presets_of;
use nitor_core::screen::{RECT_SIZE, ScreenSync};
use nitor_core::{Command, EffectKind, Rgb};

use crate::app::{Act, App, FLASH_WHITE, FlashHold, c32, cap, readable_text, speed_from_slider};
use crate::hotkeys::short_key;
use crate::menus::paint_static_chip;
use nitor_core::engine::{FlashSource, StaticSource};
use nitor_core::tempo::AudioSource;
use nitor_ui::anim;
use nitor_ui::theme::*;
use nitor_ui::widgets::{self, Kind, Shown, btn, icon_btn, slider_row};

const SLIDERS: [(&str, &str, Color32); 8] = [
    ("r", "Червоний", Color32::from_rgb(0xff, 0x4d, 0x4d)),
    ("g", "Зелений", Color32::from_rgb(0x3e, 0xcf, 0x5e)),
    ("b", "Синій", Color32::from_rgb(0x4f, 0x8c, 0xff)),
    ("w", "Білий", Color32::WHITE),
    ("a", "Бурштин", Color32::from_rgb(0xff, 0xb0, 0x00)),
    ("uv", "УФ", Color32::from_rgb(0x9b, 0x5c, 0xff)),
    ("dimmer", "Яскравість", Color32::from_rgb(0xcc, 0xcc, 0xcc)),
    ("strobe", "Строб", Color32::from_rgb(0x88, 0x88, 0x88)),
];

/// Радіус колірного кола на екрані.
const WHEEL_R: f32 = 110.0;

/// Крок сітки плану сцени, точки.
const PLAN_CELL: f32 = 12.0;

/// HSV → RGB для колірного кола (округлення до цілих).
fn wheel_hsv(h: f64, s: f64, v: f64) -> Rgb {
    let (r, g, b) = hsv_to_rgb(h, s, v);
    Rgb((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8)
}

impl App {
    // ---------------------------------------------------------- верхня панель --
    /// Кнопка верхньої панелі: з назвою або лише значок (вибір — у меню правої кнопки миші).
    #[allow(clippy::too_many_arguments)]
    fn top_button(
        &mut self,
        ui: &mut Ui,
        id: &'static str,
        icon: &'static str,
        label: &str,
        kind: Kind,
        key: Option<String>,
        tip: &str,
    ) -> bool {
        let r = self.light_button(ui, id, icon, label, kind, key, tip);
        r.clicked()
    }

    /// «Очистити», «Спалах» чи Blackout: з назвою або лише значок; права кнопка миші — меню
    /// з плавністю (частотою) і показом назви.
    #[allow(clippy::too_many_arguments)]
    fn light_button(
        &mut self,
        ui: &mut Ui,
        id: &'static str,
        icon: &'static str,
        label: &str,
        kind: Kind,
        key: Option<String>,
        tip: &str,
    ) -> egui::Response {
        let short = self.top_compact || self.v.prefs.short_buttons.iter().any(|b| b == id);
        let key = key.filter(|_| !self.top_compact);
        let r = if short {
            self.title_icon(ui, id, icon, label, kind, key, &format!("{label} — {tip}"))
        } else {
            btn(label).icon(icon).kind(kind).key(key).tip(tip).show(ui)
        };
        if r.secondary_clicked() {
            let items = self.light_button_menu(id, label, r.rect);
            self.want_menu(items);
        }
        r
    }

    /// Кнопка заголовка без назви. Через 0,35 с наведення назва розгортається, якщо в заголовку
    /// для неї є місце; якщо немає — спливає підказка, як раніше.
    #[allow(clippy::too_many_arguments)]
    fn title_icon(
        &mut self,
        ui: &mut Ui,
        id: &str,
        icon: &'static str,
        label: &str,
        kind: Kind,
        key: Option<String>,
        tip: &str,
    ) -> egui::Response {
        let hid = Id::new(("title-hover", id));
        let oid = Id::new(("title-open", id));
        let now = ui.input(|i| i.time);
        let since: Option<f64> = ui.data(|d| d.get_temp(hid));
        // розгорнута кнопка не згортається, поки миша поруч (на сусідній кнопці теж),
        // інакше кнопки під курсором стрибали б назад
        let last: Option<Rect> = ui.data(|d| d.get_temp(oid));
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let near = last.zip(pointer).is_some_and(|(r, p)| r.expand2(vec2(44.0, 12.0)).contains(p));
        let text_w = ui.fonts(|f| f.layout_no_wrap(label.to_string(), bold(FS_MD), TEXT).size().x);
        // shortcut: ширина розгорнутої кнопки — оцінка з запасом на значок і відступи; рахувати точно, якщо кнопки стрибатимуть
        let fits = self.title_slack >= text_w + 3.0 * S4 + 18.0;
        let open = fits && (near || since.is_some_and(|t| now - t >= OPEN_DELAY));
        // розгортається швидко, згортається повільніше — кнопки не смикаються, коли миша відходить
        let t = anim::anim_bool(ui.ctx(), oid.with("anim"), open, if open { 0.16 } else { 0.3 });
        // плавний початок і кінець руху
        let t = t * t * (3.0 - 2.0 * t);
        let b = if t > 0.0 { btn(label).icon(icon).reveal(t) } else { icon_btn(icon) };
        let r = b.kind(kind).key(key).tip(tip).quiet_tip(fits).show(ui);
        if r.hovered() {
            if since.is_none() {
                ui.data_mut(|d| d.insert_temp(hid, now));
            }
            if fits && !open {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(OPEN_DELAY));
            }
        } else if since.is_some() {
            ui.data_mut(|d| d.remove::<f64>(hid));
        }
        if open {
            ui.data_mut(|d| d.insert_temp(oid, r.rect));
        } else if last.is_some() {
            ui.data_mut(|d| d.remove::<Rect>(oid));
        }
        self.title_open |= t > 0.0;
        r
    }

    /// Олівець: увімкнути редагування вигляду; під час редагування — «Готово» і «Скинути вигляд».
    fn layout_buttons(&mut self, ui: &mut Ui) {
        if !self.layout_edit {
            let tip = "Змінити вигляд головного екрана";
            if self.title_icon(ui, "edit", "edit", "Змінити вигляд", Kind::Ghost, None, tip).clicked() {
                self.act(ui.ctx(), Act::StartLayoutEdit);
            }
            return;
        }
        let c = self.top_compact;
        let done = if c { icon_btn("check") } else { btn("Готово").icon("check") };
        if done.primary().tip("Готово: закінчити редагування вигляду").show(ui).clicked()
        {
            self.act(ui.ctx(), Act::AskEndLayoutEdit);
        }
        let reset = if c { icon_btn("reset") } else { btn("Скинути вигляд").icon("reset") };
        if reset.kind(Kind::Ghost).tip("Скинути вигляд: стандартні ширина й порядок стовпців").show(ui).clicked()
        {
            self.col_anim = Some((ui.input(|i| i.time), self.col_rects.clone()));
            self.set_prefs(|p| {
                p.columns.clear();
                p.col_width.clear();
                p.scenes_first = false;
            });
        }
    }

    /// Панель вікна, як у вікні запуску й інсталятора: логотип, «Nitor», DMX-вихід поруч,
    /// «Згорнути», «Розгорнути», «Закрити». Вікно перетягується за панель, подвійний клік — розгорнути.
    pub fn title_bar(&mut self, ctx: &egui::Context) {
        let max = ctx.input(|i| i.viewport().maximized == Some(true));
        egui::TopBottomPanel::top("titlebar")
            .exact_height(56.0)
            .frame(egui::Frame::new().fill(BG).stroke(Stroke::new(1.0_f32, LINE)).inner_margin(egui::Margin {
                left: S4 as i8,
                right: S2 as i8,
                top: 0,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                self.title_open = false;
                let drag = ui.interact(ui.max_rect(), Id::new("title-drag"), Sense::click_and_drag());
                if drag.double_clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                } else if drag.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                let row = ui.max_rect();
                // праворуч — кнопки програми, роздільник і кнопки вікна Windows
                let right = ui
                    .scope_builder(
                        egui::UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)),
                        |ui| {
                            self.window_controls(ui, max);
                            ui.add_space(S2);
                            let (sep, _) = ui.allocate_exact_size(vec2(1.0, 28.0), Sense::hover());
                            ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0_f32, LINE_STRONG));
                            ui.add_space(S2);
                            ui.spacing_mut().item_spacing.x = S3;
                            self.app_buttons(ui);
                        },
                    )
                    .response
                    .rect;
                // ліворуч — назва, вихід DMX, майстер і дії зі світлом; що не вмістилося — обрізається
                let left_max = Rect::from_min_max(row.min, pos2((right.left() - S3).max(row.left()), row.max.y));
                let left = ui
                    .scope_builder(
                        egui::UiBuilder::new().max_rect(left_max).layout(Layout::left_to_right(Align::Center)),
                        |ui| {
                            ui.set_clip_rect(left_max.intersect(ui.clip_rect()));
                            self.title_left(ui);
                        },
                    )
                    .response
                    .rect;
                // місце для повних назв міряємо, поки назви показано; не вистачає — лише значки
                let need_id = Id::new("title-need");
                if !self.top_compact {
                    // вихід DMX може звузитися до 160 px, перш ніж ховати назви кнопок
                    let pill: f32 = ui.data(|d| d.get_temp(Id::new("title-pill"))).unwrap_or(0.0);
                    let need = left.width() - pill + pill.min(160.0) + right.width() + S3;
                    ui.data_mut(|d| d.insert_temp(need_id, need));
                }
                let need: f32 = ui.data(|d| d.get_temp(need_id)).unwrap_or(0.0);
                // вільне місце міряємо без розгорнутих при наведенні назв, інакше вони б самі себе згортали
                if !self.title_open {
                    self.title_slack = row.width() - need;
                }
                let compact = need > row.width();
                if compact != self.top_compact {
                    self.top_compact = compact;
                    ui.ctx().request_repaint();
                }
            });
    }

    /// Ліва частина заголовка: логотип, назва, вихід DMX, майстер, «Очистити», «Спалах», Blackout.
    fn title_left(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = S3;
        // лише полум'я, без квадрата-фону
        let logo = ui.add(
            egui::Image::new(egui::include_image!("../../../assets/logo.svg")).fit_to_exact_size(vec2(32.0, 32.0)),
        );
        // назва й версія — однією лінією по низу літер
        ui.spacing_mut().item_spacing.x = S2;
        let mut brand = logo.rect;
        // у тісноті лишається лише логотип
        if !self.top_compact {
            brand |= ui.label(RichText::new("Nitor").font(bold(22.0))).rect;
            brand |= ui.label(RichText::new(format!("v{}", nitor_core::VERSION)).size(FS_SM).color(MUTED)).rect;
        }
        // логотип, назва й версія — до «Про програму»
        let about = ui.interact(brand, Id::new("title-about"), Sense::click());
        about.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Про програму"));
        if about.clicked() && !self.v.operator {
            self.open_settings(Some(crate::dialogs::Tab::About));
        }
        ui.add_space(S2);
        ui.spacing_mut().item_spacing.x = S3;
        // вихід DMX — до 320 px, але не більше, ніж лишається після майстра й кнопок
        let rest_id = Id::new("title-rest");
        let rest: f32 = ui.data(|d| d.get_temp(rest_id)).unwrap_or(0.0);
        let pill = self.output_pill(ui, (ui.available_width() - rest - S3).min(320.0));
        ui.data_mut(|d| d.insert_temp(Id::new("title-pill"), pill));
        let start = ui.cursor().min.x;
        ui.add_space(S2);
        let mut m = self.v.show.master as f32;
        ui.spacing_mut().item_spacing.x = S1;
        ui.label(RichText::new("Майстер").size(FS_MD));
        ui.spacing_mut().item_spacing.x = S3;
        let sw = if self.top_compact { 90.0 } else { 160.0 };
        let mut changed = widgets::slider_named(ui, "Майстер", &mut m, 0.0, 255.0, ACCENT, sw).changed();
        changed |= widgets::value_box_sized(ui, Id::new("master"), &mut m, 0.0, 255.0, Shown::Pct, 56.0, FS_LG);
        if changed {
            self.send(Command::SetMaster(m as u8));
        }
        // дії зі світлом — одразу біля майстра
        let h = self.v.hotkeys.clone();
        let k = |id: &str| short_key(&h, id);
        ui.add_space(S1);
        let label = if self.sel.is_empty() { "Очистити все" } else { "Очистити вибрані" };
        if self.top_button(ui, "clear", "eraser", label, Kind::Warn, k("clear"), "Очистити кольори") {
            self.clear_colors();
        }
        self.flash_button(ui, k("flash"));
        let kind = if self.v.show.blackout { Kind::DangerOn } else { Kind::Danger };
        if self.top_button(ui, "blackout", "bulbOff", "Blackout", kind, k("blackout"), "Вимкнути все світло")
        {
            self.send(Command::Blackout(None));
        }
        let rest = ui.cursor().min.x - start;
        ui.data_mut(|d| d.insert_temp(rest_id, rest));
    }

    /// Кнопки програми праворуч у заголовку (справа наліво): налаштування, оператор, олівець, оновлення.
    fn app_buttons(&mut self, ui: &mut Ui) {
        if self.v.operator {
            self.exit_operator_button(ui);
            return;
        }
        let key = short_key(&self.v.hotkeys, "settings");
        let s = "Налаштування";
        if self.title_icon(ui, "settings", "settings", s, Kind::Ghost, key, s).clicked() {
            self.open_settings(None);
        }
        let s = "Режим оператора";
        if self.title_icon(ui, "lock", "lock", s, Kind::Ghost, None, s).clicked() {
            self.act(ui.ctx(), Act::AskOperator);
        }
        self.layout_buttons(ui);
        self.update_button(ui);
    }

    /// «Згорнути», «Розгорнути», «Закрити» (справа наліво).
    fn window_controls(&mut self, ui: &mut Ui, max: bool) {
        let ctx = ui.ctx().clone();
        // кнопки впритул: між ними немає щілин, куди не влучає миша
        ui.spacing_mut().item_spacing.x = 0.0;
        if window_button(ui, "Закрити", true, |ui, c, hot| {
            let fg = if hot { WHITE } else { TEXT };
            nitor_ui::icons::image("x", 18.0, fg).paint_at(ui, Rect::from_center_size(c, vec2(18.0, 18.0)));
        }) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let tip = if max { "Відновити" } else { "Розгорнути" };
        if window_button(ui, tip, false, |ui, c, _| {
            let p = ui.painter();
            let s = Stroke::new(1.5_f32, TEXT);
            if max {
                // два вікна одне за одним
                p.rect_stroke(Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(9.0, 9.0)), 1.0, s, StrokeKind::Middle);
                p.line_segment([c + vec2(-3.0, -4.5), c + vec2(4.5, -4.5)], s);
                p.line_segment([c + vec2(4.5, -4.5), c + vec2(4.5, 3.0)], s);
            } else {
                p.rect_stroke(Rect::from_center_size(c, vec2(11.0, 11.0)), 1.0, s, StrokeKind::Middle);
            }
        }) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
        if window_button(ui, "Згорнути", false, |ui, c, _| {
            ui.painter().hline(c.x - 6.0..=c.x + 6.0, c.y, Stroke::new(2.0_f32, TEXT));
        }) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    /// Вікно без системної рамки: його краї тягнуть, щоб змінити розмір (коли воно не розгорнуте).
    pub fn window_edges(&mut self, ctx: &egui::Context) {
        use egui::viewport::ResizeDirection as D;
        let (max, pos, pressed, screen) = ctx.input(|i| {
            (i.viewport().maximized == Some(true), i.pointer.hover_pos(), i.pointer.primary_pressed(), i.screen_rect())
        });
        let Some(p) = pos else { return };
        if max {
            return;
        }
        let e = 5.0;
        let (l, r, t, b) =
            (p.x <= screen.left() + e, p.x >= screen.right() - e, p.y <= screen.top() + e, p.y >= screen.bottom() - e);
        let dir = match (l, r, t, b) {
            (true, _, true, _) => D::NorthWest,
            (_, true, true, _) => D::NorthEast,
            (true, _, _, true) => D::SouthWest,
            (_, true, _, true) => D::SouthEast,
            (true, ..) => D::West,
            (_, true, ..) => D::East,
            (_, _, true, _) => D::North,
            (.., true) => D::South,
            _ => return,
        };
        let cursor = match dir {
            D::North | D::South => egui::CursorIcon::ResizeVertical,
            D::East | D::West => egui::CursorIcon::ResizeHorizontal,
            D::NorthWest | D::SouthEast => egui::CursorIcon::ResizeNwSe,
            _ => egui::CursorIcon::ResizeNeSw,
        };
        ctx.set_cursor_icon(cursor);
        if pressed {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }

    /// «Спалах»: тримати — повне світло; права кнопка миші — постійне світло чи мерехтіння з частотою.
    fn flash_button(&mut self, ui: &mut Ui, key: Option<String>) {
        let rate = self.v.prefs.flash_rate;
        let (icon, label, tip) = if rate > 0.0 {
            ("bolt", format!("Спалах {}\u{a0}Гц", rate.round()), "Строб, поки кнопку тримають")
        } else {
            ("sun", "Спалах".to_string(), "Повний білий, поки кнопку тримають")
        };
        let kind = if self.v.flashing { Kind::Toggled } else { Kind::Outline };
        let r = self.light_button(ui, "flash", icon, &label, kind, key, tip);
        // права кнопка відкриває меню, а не спалах
        if r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) {
            self.flash_color(FLASH_WHITE, FlashHold::Pointer);
        }
    }

    /// Вікно точної частоти «Спалаху» під кнопкою (з її контекстного меню).
    pub fn flash_popup(&mut self, ctx: &egui::Context) {
        let Some(anchor) = self.flash_cfg else { return };
        let mut rate = self.v.prefs.flash_rate as f32;
        let mut changed = false;
        let area = egui::Area::new(Id::new("flash-cfg"))
            .order(egui::Order::Foreground)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(anchor.right_bottom() + vec2(0.0, S1))
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0_f32, LINE_STRONG))
                    .corner_radius(radius(R_LG))
                    .inner_margin(egui::Margin::same(S4 as i8))
                    .shadow(SHADOW)
                    .show(ui, |ui| {
                        ui.set_width(300.0);
                        ui.label(RichText::new("Спалах").font(bold(FS_MD)));
                        ui.add_space(S1);
                        ui.label(widgets::muted(
                            "Поки кнопку тримають — повне світло. З частотою світло блимає, як строб.",
                        ));
                        ui.add_space(S3);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = S1;
                            for (v, label) in [(0.0, "Постійно"), (5.0, "5 Гц"), (10.0, "10 Гц"), (15.0, "15 Гц")]
                            {
                                let on = (rate - v).abs() < 0.5;
                                let b = btn(label).small().kind(if on { Kind::Toggled } else { Kind::Normal });
                                if b.show(ui).clicked() {
                                    rate = v;
                                    changed = true;
                                }
                            }
                        });
                        ui.add_space(S3);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = S2;
                            ui.label(widgets::muted("Частота"));
                            let w = ui.available_width() - 56.0 - S2;
                            let max = nitor_core::engine::FLASH_RATE_MAX as f32;
                            changed |=
                                widgets::slider_named(ui, "Частота спалаху", &mut rate, 0.0, max, ACCENT, w).changed();
                            if rate < 0.5 {
                                // 0 Гц — це «Постійно», а не «нуль спалахів»
                                ui.allocate_ui(vec2(56.0, CONTROL_H_SM), |ui| ui.label(widgets::muted("Постійно")));
                            } else {
                                changed |=
                                    widgets::value_box(ui, Id::new("flashRate"), &mut rate, 0.0, max, Shown::Hz, 56.0);
                            }
                        });
                    });
            });
        if changed {
            self.set_prefs(|p| p.flash_rate = rate as f64);
        }
        let rect = area.response.rect;
        nitor_ui::anim::pop_in(ctx, area.response.layer_id, rect.right_top(), 0.96);
        let close = ctx.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || (i.pointer.any_pressed()
                    && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p) && !anchor.contains(p)))
        });
        if close {
            self.flash_cfg = None;
        }
    }

    /// Вихід DMX біля назви програми: інтерфейс, а назва пристрою — якщо так задано в налаштуваннях.
    fn output_pill(&mut self, ui: &mut Ui, room: f32) -> f32 {
        let o = &self.v.output;
        let names = |k: &str| match k {
            "udmx" => "uDMX",
            "none" => "Симулятор",
            "enttec_pro" => "DMX USB Pro",
            "open_dmx" => "Open DMX",
            "artnet" => "Art-Net",
            _ => "sACN",
        };
        let kind = names(o.kind);
        // помилка: лише назва інтерфейсу й червоне переливання, сам текст помилки — у налаштуваннях виходу
        let text = match () {
            _ if !o.ok => kind.to_string(),
            _ if self.v.prefs.output_device => format!("{kind}: {}", o.status),
            _ => kind.to_string(),
        };
        let tip = if !o.ok {
            "Проблема з DMX-виходом. Клацніть, щоб побачити, що сталося, і змінити вихід.".to_string()
        } else if o.paused {
            "Кадри не відправляються, бо все світло вимкнене. Відправка продовжиться, щойно щось увімкнеться."
                .to_string()
        } else {
            cap(&o.status)
        };
        let chrome = S3 * 2.0 + 8.0 + S2;
        // без місця для тексту лишається лише кольорова крапка стану
        let show_text = room - chrome >= 48.0;
        let mut job = egui::text::LayoutJob::simple_singleline(text.clone(), font(FS_SM), TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width((room - chrome).max(1.0));
        let g = ui.fonts(|f| f.layout_job(job));
        let w = if show_text { chrome + g.size().x } else { S3 * 2.0 + 8.0 };
        let tip = if show_text { tip } else { format!("{text}\n{tip}") };
        let (r, resp) = ui.allocate_exact_size(vec2(w, CONTROL_H_SM), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Вихід DMX: {text}")));
        let p = ui.painter();
        if resp.has_focus() {
            p.rect_stroke(
                r.expand(2.0),
                egui::CornerRadius::same(255),
                Stroke::new(2.0_f32, ACCENT),
                StrokeKind::Outside,
            );
        }
        // без обведення: стан видно із заливки
        let fill = if o.ok {
            if resp.hovered() { LINE_STRONG } else { LINE }
        } else {
            // плавне червоне переливання, період 1,6 с; зі «Зменшити рух» — рівний червоний
            let k = if anim::reduced_motion() {
                1.0
            } else {
                let t = ui.input(|i| i.time) as f32;
                ui.ctx().request_repaint();
                0.5 - 0.5 * (t * std::f32::consts::TAU / 1.6).cos()
            };
            RAISED.lerp_to_gamma(DANGER_STRONG, 0.25 + 0.45 * k)
        };
        p.rect_filled(r, egui::CornerRadius::same(255), fill);
        let dot = if o.ok { OK } else { WHITE };
        let c = pos2(r.left() + S3 + 4.0, r.center().y);
        if o.ok && o.paused {
            // пауза — дві риски замість крапки, без зміни ширини
            for dx in [-2.25, 2.25] {
                p.rect_filled(Rect::from_center_size(c + vec2(dx, 0.0), vec2(2.5, 9.0)), 1.0, MUTED);
            }
        } else {
            p.circle_filled(c, 4.0, dot);
        }
        if show_text {
            p.galley(pos2(r.left() + S3 + 8.0 + S2, r.center().y - g.size().y / 2.0), g, TEXT);
        }
        // індикатор виходу — одразу до вибору DMX-виходу
        if resp.on_hover_text(tip).clicked() && !self.v.operator {
            self.open_settings(Some(crate::dialogs::Tab::Output));
        }
        w
    }

    fn update_button(&mut self, ui: &mut Ui) {
        let u = self.updater.info();
        let busy = matches!(u.status, crate::update::Status::Installing | crate::update::Status::Restarting);
        let failed = !u.error.is_empty() && self.update_tried && !busy;
        if !(u.available || busy || failed) {
            return;
        }
        let (icon, text, kind) = if busy {
            ("refresh", if u.progress.is_empty() { "Оновлення…".to_string() } else { u.progress.clone() }, Kind::Normal)
        } else if failed {
            ("alert", "Оновлення не вдалося".to_string(), Kind::Danger)
        } else {
            ("download", format!("Оновити до {}", u.latest), Kind::Update)
        };
        let tip = if failed {
            u.error.clone()
        } else {
            format!("Встановлена версія {}, доступна {}", u.current, u.latest)
        };
        let b = if self.top_compact { icon_btn(icon) } else { btn(text.clone()).icon(icon) };
        let tip = if self.top_compact { format!("{text}\n{tip}") } else { tip };
        if b.kind(kind).enabled(!busy).tip(tip).show(ui).clicked() {
            self.open_update_dialog();
        }
    }

    // ------------------------------------------------------------ розкладка --
    pub fn main_layout(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG)).show(ctx, |ui| {
            let full = ui.max_rect();
            let mon_h = match (self.v.prefs.hide_monitor, self.monitor_open) {
                (true, _) => 0.0,
                (false, true) => (full.height() * 0.28).clamp(120.0, 360.0) + 52.0,
                (false, false) => 46.0,
            };
            let top = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - mon_h));
            let order = col_order(&self.v.prefs.columns);
            let wide = full.width() >= COLS.iter().map(|c| c.2).sum::<f32>();
            let stored = self.col_live.clone().unwrap_or_else(|| self.v.prefs.col_width.clone());
            let widths = col_widths(&order, &stored, full.width());
            let mut target = [Rect::NOTHING; 3];
            if wide {
                let mut x = top.left();
                for i in 0..3 {
                    target[i] = Rect::from_min_size(pos2(x, top.top()), vec2(widths[i], top.height()));
                    x += widths[i];
                }
                target[2].max.x = top.right();
            } else {
                // вузьке вікно: два стовпці, третій — під ними на всю ширину
                let h = top.height() * 0.62;
                let w1 = full.width() / 2.0;
                target[0] = Rect::from_min_size(top.min, vec2(w1, h));
                target[1] = Rect::from_min_max(pos2(top.left() + w1, top.top()), pos2(top.right(), top.top() + h));
                target[2] = Rect::from_min_max(pos2(top.left(), top.top() + h), top.max);
            }
            // обмін стовпців — плавно, за 0,25 с
            let mut rects = target;
            if let Some((t0, from)) = &self.col_anim {
                let t = anim::progress(ui.ctx(), *t0, 0.25);
                let e = 1.0 - (1.0 - t).powi(3);
                for (i, id) in order.iter().enumerate() {
                    if let Some((_, f)) = from.iter().find(|(fid, _)| fid == id) {
                        rects[i] = Rect::from_min_max(f.min.lerp(target[i].min, e), f.max.lerp(target[i].max, e));
                    }
                }
                if t < 1.0 {
                    ui.ctx().request_repaint();
                } else {
                    self.col_anim = None;
                }
            }
            // План — на все вікно під шапкою: прилади з екраном мають де розміститися
            // видалили всі прилади — плану немає чого показувати, повертаємось до звичайного вигляду
            if self.v.prefs.plan && self.v.show.fixtures.is_empty() {
                self.set_prefs(|p| p.plan = false);
            }
            let plan = self.v.prefs.plan && !self.v.show.fixtures.is_empty();
            if plan {
                rects = [Rect::NOTHING; 3];
                rects[order.iter().position(|o| *o == "fixtures").unwrap_or(0)] = top;
            }
            self.col_rects = order.iter().copied().zip(rects).collect();
            let at = |id: &str| rects[order.iter().position(|o| *o == id).unwrap_or(0)];
            let (c1, c2, c3) = (at("fixtures"), at("color"), at("side"));
            let p = ui.painter();
            for r in rects.iter().filter(|r| r.is_positive()) {
                if r.left() > top.left() + 1.0 {
                    p.vline(r.left(), r.y_range(), Stroke::new(1.0_f32, LINE));
                }
                if r.top() > top.top() + 1.0 {
                    p.hline(r.x_range(), r.top(), Stroke::new(1.0_f32, LINE));
                }
            }
            if !self.v.prefs.hide_monitor {
                p.hline(full.x_range(), top.bottom(), Stroke::new(1.0_f32, LINE));
            }

            // фон панелей приймає правий клік (меню панелі) — вміст поверх нього має пріоритет
            let zone = |ui: &mut Ui, r: Rect, name: &str| ui.interact(r, Id::new(("zone", name)), Sense::click());
            // порожнє місце серед приладів: клік знімає вибір, протягування — виділення рамкою
            let z1 = ui.interact(c1, Id::new(("zone", "fixtures")), Sense::click_and_drag());
            let z2 = zone(ui, c2, "color");
            let z3 = zone(ui, c3, "side");

            let tiles = self.column(ui, c1, "fixtures", |app, ui| app.fixtures_panel(ui));
            let mut scenes_rect = Rect::NOTHING;
            if !plan {
                self.column(ui, c2, "color", |app, ui| app.color_panel(ui));
                scenes_rect = self.column(ui, c3, "side", |app, ui| app.side_panel(ui));
            }
            if self.layout_edit && !self.v.operator && !plan {
                self.layout_overlay(ui, &order, &rects, &widths, wide);
            }
            // рамка — лише там, де стоять прилади (і порожнє місце під ними), а не на заголовку й кнопках
            let band_area = if tiles.is_positive() { c1.with_min_y(tiles.top()).intersect(c1) } else { Rect::NOTHING };
            self.band_select(ui, &z1, band_area);
            if !self.v.prefs.hide_monitor {
                let mon = Rect::from_min_max(pos2(full.left(), top.bottom() + 1.0), full.max);
                self.monitor_panel(ui, mon);
            }

            if z1.clicked() && !ui.input(|i| i.modifiers.shift) {
                self.sel.clear();
            }
            if self.pending_menu.is_none() {
                if z1.secondary_clicked() {
                    let m = self.fixtures_panel_menu();
                    self.want_menu(m);
                } else if z2.secondary_clicked() {
                    let m = self.color_menu();
                    self.want_menu(m);
                } else if z3.secondary_clicked() {
                    let pos = z3.interact_pointer_pos().unwrap_or_default();
                    let m = if scenes_rect.contains(pos) { self.scene_menu(None) } else { self.effect_menu() };
                    self.want_menu(m);
                }
            }
        });
    }

    /// Редагування вигляду: межі між стовпцями тягнуть мишею, стрілки міняють стовпці місцями.
    fn layout_overlay(
        &mut self,
        ui: &mut Ui,
        order: &[&'static str; 3],
        rects: &[Rect; 3],
        widths: &[f32; 3],
        wide: bool,
    ) {
        for r in rects {
            // вміст стовпців притінено: таблички з назвами й стрілками читаються поверх, а не в рядках
            ui.painter().rect_filled(r.shrink(3.0), radius(R_LG), alpha(BG, 0.6));
            ui.painter().rect_stroke(
                r.shrink(3.0),
                radius(R_LG),
                Stroke::new(1.0_f32, alpha(ACCENT, 0.5)),
                StrokeKind::Inside,
            );
        }
        if wide {
            for k in 0..2 {
                let x = rects[k].right();
                let hit = Rect::from_x_y_ranges(x - 5.0..=x + 5.0, rects[k].y_range());
                let resp = ui
                    .interact(hit, Id::new(("col-edge", k)), Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
                    .on_hover_text("Потягніть, щоб змінити ширину");
                let hot = resp.hovered() || resp.dragged();
                ui.painter().vline(x, hit.y_range(), Stroke::new(if hot { 3.0_f32 } else { 2.0 }, ACCENT));
                // ручка посередині межі
                let grip = Rect::from_center_size(pos2(x, hit.center().y), vec2(8.0, 40.0));
                ui.painter().rect_filled(grip, radius(R_SM), ACCENT);
                // межу зсуває й перетягування, і кнопки над ручкою (без перетягування, WCAG 2.5.7)
                let shift = |dx: f32| {
                    let mut w = *widths;
                    let pair = w[k] + w[k + 1];
                    w[k] = (w[k] + dx).clamp(col_min(order[k]), (pair - col_min(order[k + 1])).max(col_min(order[k])));
                    w[k + 1] = pair - w[k];
                    order.iter().map(|id| id.to_string()).zip(w).collect::<std::collections::BTreeMap<_, _>>()
                };
                if resp.dragged() {
                    self.col_live = Some(shift(resp.drag_delta().x));
                }
                if resp.drag_stopped() {
                    if let Some(w) = self.col_live.take() {
                        self.set_prefs(|p| p.col_width = w);
                    }
                }
                let pair = Rect::from_center_size(
                    pos2(x, grip.top() - S2 - CONTROL_H_SM / 2.0),
                    vec2(2.0 * CONTROL_H_SM + S1, CONTROL_H_SM),
                );
                let mut step = 0.0;
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(pair).layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = S1;
                        if icon_btn("arrowLeft").small().tip("Зсунути межу ліворуч").show(ui).clicked()
                        {
                            step = -COL_STEP;
                        }
                        if icon_btn("arrowRight").small().tip("Зсунути межу праворуч").show(ui).clicked()
                        {
                            step = COL_STEP;
                        }
                    },
                );
                if step != 0.0 {
                    let w = shift(step);
                    self.set_prefs(|p| p.col_width = w);
                }
            }
        }
        // посередині внизу стовпця — назва й стрілки «ліворуч / праворуч»
        let mut swap = None;
        for (i, r) in rects.iter().enumerate() {
            let name = COLS.iter().find(|c| c.0 == order[i]).map_or("", |c| c.3);
            let size =
                vec2(widgets::text_width(ui, name, bold(FS_MD)) + 2.0 * CONTROL_H_SM + 2.0 * S3, CONTROL_H_SM + S2);
            let bar = Rect::from_center_size(pos2(r.center().x, r.bottom() - S4 - size.y / 2.0), size);
            ui.painter().rect(bar, radius(R_MD), RAISED, Stroke::new(1.0_f32, ACCENT), StrokeKind::Inside);
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(bar.shrink(S1)).layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = S1;
                    let left = if wide {
                        "Перемістити ліворуч"
                    } else {
                        "Перемістити раніше"
                    };
                    if icon_btn("arrowLeft").small().kind(Kind::Ghost).enabled(i > 0).tip(left).show(ui).clicked() {
                        swap = Some(i - 1);
                    }
                    ui.label(RichText::new(name).font(bold(FS_MD)));
                    let right = if wide {
                        "Перемістити праворуч"
                    } else {
                        "Перемістити далі"
                    };
                    if icon_btn("arrowRight").small().kind(Kind::Ghost).enabled(i < 2).tip(right).show(ui).clicked() {
                        swap = Some(i);
                    }
                },
            );
        }
        if let Some(i) = swap {
            self.col_anim = Some((ui.input(|t| t.time), self.col_rects.clone()));
            let mut o = *order;
            o.swap(i, i + 1);
            self.set_prefs(|p| p.columns = o.iter().map(|s| s.to_string()).collect());
        }
    }

    /// Виділення приладів рамкою, як файлів на робочому столі. Shift або Ctrl — додати до вибору.
    /// Рамка починається й тягнеться лише в межах `area`.
    fn band_select(&mut self, ui: &Ui, zone: &egui::Response, area: Rect) {
        if zone.drag_started_by(egui::PointerButton::Primary) {
            let start = ui.input(|i| i.pointer.press_origin()).or(zone.interact_pointer_pos());
            if let Some(start) = start.filter(|p| area.contains(*p)) {
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                self.band = Some((start, if add { self.sel.clone() } else { vec![] }));
            }
        }
        let Some((start, base)) = self.band.clone() else { return };
        if !zone.dragged() {
            self.band = None;
            return;
        }
        let cur = ui.input(|i| i.pointer.interact_pos()).unwrap_or(start);
        let band = Rect::from_two_pos(start, area.clamp(cur));
        let mut sel = base;
        for (id, r) in &self.tile_rects {
            if r.intersects(band) && !sel.iter().any(|s| s.split('#').next() == Some(id.as_str())) {
                sel.push(id.clone());
            }
        }
        self.sel = sel;
        ui.painter_at(area).rect(
            band,
            radius(R_SM),
            alpha(ACCENT, 0.12),
            Stroke::new(1.0_f32, ACCENT),
            StrokeKind::Inside,
        );
        ui.ctx().request_repaint();
    }

    /// Колонка з прокруткою й відступами панелі. Повертає прямокутник, який позначив вміст.
    fn column(&mut self, ui: &mut Ui, rect: Rect, id: &str, add: impl FnOnce(&mut App, &mut Ui) -> Rect) -> Rect {
        let mut out = Rect::NOTHING;
        let inner = rect.shrink2(vec2(S5, 0.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner).id_salt(id), |ui| {
            // смуги прокрутки приховано; прокрутка коліщатком лишається
            let sa = egui::ScrollArea::vertical()
                .id_salt(("scroll", id))
                .auto_shrink([false, false])
                // мишею тягнуть рамку виділення, а не прокручують
                .scroll_source(egui::scroll_area::ScrollSource { drag: false, ..Default::default() })
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.add_space(S4);
                    ui.set_width(inner.width() - 1.0);
                    out = add(self, ui);
                    ui.add_space(S4);
                });
            // смуг прокрутки немає — тінь угорі чи внизу підказує, що там є ще вміст
            widgets::scroll_shadow(ui, &sa, BG);
        });
        out
    }

    // --------------------------------------------------------------- прилади --
    /// Пояснення для новачка біля назви панелі (знак «?»).
    fn panel_help(title: &str) -> Option<&'static str> {
        // пояснення розділу: що це і навіщо, а не перелік клавіш
        Some(match title {
            "Прилади" => {
                "Ваші прожектори, по плитці на кожен. Тут вибирають, якими приладами керувати: колір і ефекти діють \
                 на вибрані, а якщо нічого не вибрано — на всі. «План» показує прилади так, як вони стоять на сцені."
            }
            "Колір" => {
                "Ручне керування світлом: тут задають колір і яскравість вибраних приладів. Цей колір прилади світять, \
                 доки не ввімкнете ефект чи сцену."
            }
            "Ефекти" => {
                "Автоматичні зміни світла: веселка, біжучий вогник, мерехтіння тощо. Ефект грає на вибраних \
                 приладах сам, без вашої участі, і може йти в такт музиці."
            }
            "Сцени" => {
                "Збережені стани світла: кольори приладів і, за бажанням, ефект. Потрібні, щоб на виступі одним \
                 кліком повернути заздалегідь налаштоване світло."
            }
            "Кольори" => "Готові кольори: один клік фарбує прилади цим кольором, без жодних налаштувань.",
            "Групи" => {
                "Збережені набори приладів, наприклад «Ліва стійка» чи «Задник». Потрібні, щоб швидко вибирати ті \
                 самі прилади, не клацаючи кожен."
            }
            "Пресети" => {
                "Вбудовані програми самого прожектора: він сам змінює кольори, а Nitor лише вмикає вибрану програму. \
                 Корисно, коли потрібна програма приладу, а не ефект Nitor."
            }
            _ => return None,
        })
    }

    /// Заголовок панелі з кнопками праворуч. Якщо кнопки не вміщаються поруч із назвою,
    /// вони переходять у рядок під нею (ширину кнопок пам'ятаємо з попереднього кадру).
    fn panel_head(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui)) {
        let id = ui.id().with(("panel-head", title));
        let right_w: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
        let title_w = widgets::text_width(ui, title, bold(FS_LG)) + 26.0; // з «?»
        let fits = title_w + S4 + right_w <= ui.available_width();
        let row = |ui: &mut Ui, right: Box<dyn FnOnce(&mut Ui) + '_>| -> f32 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.scope(right).response.rect.width()).inner
        };
        let used = if fits {
            ui.horizontal(|ui| {
                ui.set_min_height(CONTROL_H_SM);
                widgets::h2(ui, title);
                if let Some(h) = Self::panel_help(title) {
                    widgets::help(ui, h);
                }
                row(ui, Box::new(right))
            })
            .inner
        } else {
            ui.horizontal(|ui| {
                ui.set_min_height(CONTROL_H_SM);
                widgets::h2(ui, title);
                if let Some(h) = Self::panel_help(title) {
                    widgets::help(ui, h);
                }
            });
            // кнопки під назвою — від лівого краю, як і решта панелі
            let w = if right_w > 0.0 { right_w.min(ui.available_width()) } else { ui.available_width() };
            ui.allocate_ui_with_layout(vec2(w, CONTROL_H_SM), Layout::left_to_right(Align::Center), |ui| {
                row(ui, Box::new(right))
            })
            .inner
        };
        if (used - right_w).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, used));
            ui.ctx().request_repaint();
        }
        ui.add_space(S3 - S2);
    }

    fn fixtures_panel(&mut self, ui: &mut Ui) -> Rect {
        let mut acts: Vec<Act> = vec![];
        self.tile_rects.clear();
        let h = self.v.hotkeys.clone();
        Self::panel_head(ui, "Прилади", |ui| {
            ui.spacing_mut().item_spacing.x = S1;
            if btn("Інверсія").small().key(short_key(&h, "selectInvert")).show(ui).clicked() {
                acts.push(Act::SelectInvert);
            }
            // на плані Esc — вихід із плану, а не «Жодного»
            let none_key = if self.v.prefs.plan { None } else { short_key(&h, "selectNone") };
            if btn("Жодного").small().key(none_key).show(ui).clicked() {
                acts.push(Act::SelectNone);
            }
            if btn("Усі").small().key(short_key(&h, "selectAll")).show(ui).clicked() {
                acts.push(Act::SelectAll);
            }
            if btn("Додати").small().icon("plus").tip("Додати прилад").show(ui).clicked() {
                acts.push(Act::OpenAdd);
            }
        });
        for a in acts {
            self.act(ui.ctx(), a);
        }
        if self.v.show.fixtures.is_empty() {
            self.first_steps(ui);
            return Rect::NOTHING;
        }
        self.groups_row(ui);
        let desc = self.sel_description();
        ui.label(widgets::muted(if desc.is_empty() {
            "Нічого не вибрано".into()
        } else {
            format!("Вибрано {desc}")
        }));
        ui.add_space(S2);
        let mut plan = self.v.prefs.plan;
        let opts = [(false, "Сітка"), (true, "План")];
        if widgets::segmented(ui, Id::new("plan-seg"), &mut plan, &opts, None) {
            self.set_prefs(|p| p.plan = plan);
        }
        ui.add_space(S2);
        // сітка: auto-fill minmax(100px, 1fr), бари — на дві колонки
        let w = ui.available_width();
        let gap = S2;
        let cols = (((w + gap) / (100.0 + gap)).floor() as usize).max(1);
        let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
        let th = 122.0;
        let fixtures = self.v.show.fixtures.clone();
        let mut positions = vec![];
        let (mut col, mut row) = (0usize, 0usize);
        for f in &fixtures {
            let span = seg_span(self.v.bar_cells(f), cw, cols);
            if col + span > cols {
                col = 0;
                row += 1;
            }
            positions.push((col, row, span));
            col += span;
            if col >= cols {
                col = 0;
                row += 1;
            }
        }
        let rows = positions.last().map_or(0, |p| p.1 + 1) + usize::from(col == 0 && !positions.is_empty())
            - usize::from(col == 0 && !positions.is_empty());
        let rows = rows.max(positions.iter().map(|p| p.1 + 1).max().unwrap_or(0));
        let eff_ids: Vec<String> = if self.v.effect_running() { self.v.show.effect.ids.clone() } else { vec![] };
        if plan {
            return self.plan_view(ui, &fixtures, &eff_ids, cw, th);
        }
        let (area, _) = ui.allocate_exact_size(vec2(w, rows as f32 * (th + gap) - gap), Sense::hover());
        // плитка, що змінила місце (додали чи видалили прилад, змінилася кількість колонок), переїжджає
        // плавно; новий прилад виростає на своєму місці (крім першого кадру після запуску)
        let appear = ui.input(|i| i.time) > 1.0;
        for (f, (c, r, span)) in fixtures.iter().zip(positions) {
            let rect = Rect::from_min_size(
                pos2(area.left() + c as f32 * (cw + gap), area.top() + r as f32 * (th + gap)),
                vec2(cw * span as f32 + gap * (span as f32 - 1.0), th),
            );
            let slot = ((c as u64) << 32) | r as u64;
            let rect = anim::slot_rect(ui.ctx(), Id::new(("tile-slot", &f.id)), slot, rect, appear);
            self.tile(ui, rect, f, &eff_ids, false, None);
        }
        area
    }

    /// Порожній список приладів: нагадування про прилади, а поки вихід не працює — над ним ще й про адаптер,
    /// з акцентом, бо це перша дія. Синя кнопка — одна, на першій дії.
    fn first_steps(&mut self, ui: &mut Ui) {
        ui.add_space(S5);
        let adapter = !self.v.output.ok;
        let mut open_output = false;
        let mut add = false;
        let mut fixtures = |ui: &mut Ui| {
            widgets::empty_state(
                ui,
                "bulb",
                "Приладів ще немає",
                "Додайте прожектори з адресами, як на самих приладах. Модель можна вибрати з бібліотеки.",
            );
            ui.add_space(S3);
            ui.vertical_centered(|ui| {
                let b = btn("Додати прилад").icon("plus");
                add = if adapter { b } else { b.primary() }.show(ui).clicked();
            });
        };
        if !adapter {
            fixtures(ui);
        } else {
            let mut output = |ui: &mut Ui| {
                widgets::empty_state_accent(
                    ui,
                    "plug",
                    "Адаптер не підключено",
                    "Підключіть USB-адаптер DMX і виберіть його. Без обладнання можна спробувати «Симулятор».",
                );
                ui.add_space(S3);
                ui.vertical_centered(|ui| {
                    open_output = btn("Вибрати вихід").primary().show(ui).clicked();
                });
            };
            // адаптер першим, прилади під ним
            output(ui);
            ui.add_space(S5);
            fixtures(ui);
        }
        if open_output && !self.v.operator {
            self.open_settings(Some(crate::dialogs::Tab::Output));
        }
        if add {
            self.open_add();
        }
    }

    /// План сцени: плитки стоять, де їх поставили, і перетягуються з прилипанням до сітки.
    fn plan_view(
        &mut self,
        ui: &mut Ui,
        fixtures: &[nitor_core::Fixture],
        eff_ids: &[String],
        tw: f32,
        th: f32,
    ) -> Rect {
        let w = ui.available_width();
        let cols = (((w + S2) / (tw + S2)).floor() as usize).max(1);
        let sizes: Vec<egui::Vec2> = fixtures
            .iter()
            .map(|f| {
                let span = seg_span(self.v.bar_cells(f), tw, cols) as f32;
                vec2(tw * span + S2 * (span - 1.0), th)
            })
            .collect();
        // екран на плані — незалежно від того, чи працює «Колір з екрана»
        let scr = self.v.screen.rect;
        // ще не розставлені прилади стоять рядами під розставленими
        let mut y0 = fixtures
            .iter()
            .flat_map(|f| f.pos.into_iter().chain(f.copies.iter().copied()))
            .map(|p| p[1] as f32 * PLAN_CELL + th + S2)
            .chain(scr.map(|r| (r[1] + r[3]) as f32 * PLAN_CELL + S2))
            .fold(0.0, f32::max);
        let mut x0 = 0.0;
        let mut auto = vec![[0i16; 2]; fixtures.len()];
        for (i, _) in fixtures.iter().enumerate().filter(|(_, f)| f.pos.is_none()) {
            if x0 > 0.0 && x0 + sizes[i].x > w {
                (x0, y0) = (0.0, y0 + th + S2);
            }
            auto[i] = [(x0 / PLAN_CELL).round() as i16, (y0 / PLAN_CELL).ceil() as i16];
            x0 += sizes[i].x + S2;
        }
        let pos = |f: &nitor_core::Fixture, i: usize| f.pos.unwrap_or(auto[i]);
        // кнопки зсуву вибраних приладів: план без перетягування (WCAG 2.5.7)
        let sel = self.sel_fixtures();
        let mut moved: Option<[i16; 2]> = None;
        // Some(true) — додати екран, Some(false) — розставити прилади навколо нього
        let mut screen_act: Option<bool> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S1;
            ui.label(widgets::muted("Зсунути вибрані"));
            for (icon, tip, d) in [
                ("arrowLeft", "Ліворуч", [-PLAN_STEP, 0]),
                ("arrowRight", "Праворуч", [PLAN_STEP, 0]),
                ("arrowUp", "Вгору", [0, -PLAN_STEP]),
                ("arrowDown", "Вниз", [0, PLAN_STEP]),
            ] {
                if icon_btn(icon).small().enabled(!sel.is_empty()).tip(tip).show(ui).clicked() {
                    moved = Some(d);
                }
            }
        });
        {
            ui.add_space(S1);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S1;
                if scr.is_none() {
                    if btn("Додати екран").icon("monitor").small().show(ui).clicked() {
                        screen_act = Some(true);
                    }
                } else {
                    let tip = "Прилади стануть по колу навколо екрана в порядку списку";
                    if btn("Розставити навколо").small().tip(tip).show(ui).clicked() {
                        screen_act = Some(false);
                    }
                    if btn("Прибрати екран").small().show(ui).clicked() {
                        self.send(Command::SetScreen(ScreenSync { rect: None, ..self.v.screen.clone() }));
                    }
                }
            });
        }
        ui.add_space(S2);
        if let Some(add) = screen_act {
            let cells = |px: f32| (px / PLAN_CELL).ceil() as i16;
            let (tile_w, tile_h) = (cells(tw), cells(th));
            let rect = match scr.filter(|_| !add) {
                Some(r) => r,
                None => {
                    // екран 16:9 з місцем для плиток згори й, якщо панель широка, з боків
                    let all = (w / PLAN_CELL).floor() as i16;
                    let room = all - 2 * (tile_w + 3);
                    let r = if room >= 14 {
                        let rw = RECT_SIZE[0].min(room);
                        [tile_w + 3, tile_h + 3, rw, rw * 9 / 16]
                    } else {
                        let rw = RECT_SIZE[0].min(all - 2).max(8);
                        [((all - rw) / 2).max(0), tile_h + 3, rw, rw * 9 / 16]
                    };
                    self.send(Command::SetScreen(ScreenSync { rect: Some(r), ..self.v.screen.clone() }));
                    r
                }
            };
            // «Додати» розставляє лише ще не розставлені прилади, «Розставити» — усі
            let todo: Vec<usize> =
                (0..fixtures.len()).filter(|&i| !fixtures[i].locked && (!add || fixtures[i].pos.is_none())).collect();
            let max_x = (w / PLAN_CELL).floor() as i16;
            // вузька панель: плитки з боків не влазять — лише над і під екраном
            let sides = rect[0] >= tile_w + 2 && rect[0] + rect[2] + tile_w + 2 <= max_x;
            for (k, &i) in todo.iter().enumerate() {
                let sz = [cells(sizes[i].x), cells(sizes[i].y)];
                let [cx, cy] = around(rect, [tile_w, tile_h], k, todo.len(), sides);
                let to = [(cx - sz[0] / 2).clamp(0, (max_x - sz[0]).max(0)), (cy - sz[1] / 2).max(0)];
                self.send(Command::PlaceFixture { id: fixtures[i].id.clone(), pos: Some(to) });
            }
        }
        if let Some([dx, dy]) = moved {
            for (i, f) in fixtures.iter().enumerate().filter(|(_, f)| sel.contains(&f.id) && !f.locked) {
                let [x, y] = pos(f, i);
                let max_x = ((w - sizes[i].x) / PLAN_CELL).floor().max(0.0) as i16;
                let to = [(x + dx).clamp(0, max_x), (y + dy).max(0)];
                self.send(Command::PlaceFixture { id: f.id.clone(), pos: Some(to) });
            }
        }
        let bottom = fixtures
            .iter()
            .enumerate()
            .flat_map(|(i, f)| std::iter::once(pos(f, i)).chain(f.copies.iter().copied()))
            .map(|p| p[1] as f32 * PLAN_CELL + th)
            .chain(scr.map(|r| (r[1] + r[3]) as f32 * PLAN_CELL))
            .fold(0.0, f32::max);
        let (area, _) = ui.allocate_exact_size(vec2(w, (bottom + th).max(320.0)), Sense::hover());
        // точки сітки — щоб було видно, куди прилипне плитка
        let p = ui.painter();
        let step = PLAN_CELL * 2.0;
        let mut y = area.top();
        while y <= area.bottom() {
            let mut x = area.left();
            while x <= area.right() {
                p.circle_filled(pos2(x, y), 1.0, LINE_STRONG);
                x += step;
            }
            y += step;
        }
        if let Some(r) = scr {
            self.plan_screen(ui, area, r);
        }
        // група для перетягування: вибрані незаблоковані прилади, якщо їх більше одного
        let group: Vec<String> =
            fixtures.iter().filter(|f| sel.contains(&f.id) && !f.locked).map(|f| f.id.clone()).collect();
        let group = if group.len() > 1 { group } else { vec![] };
        // ключ перетягуваної плитки («id» чи «id@копія») належить приладу з групи
        let in_group = |k: &str| group.iter().any(|g| k.split_once('@').map_or(k, |(id, _)| id) == g);
        // плитки: сам прилад і його копії (кілька однакових приладів на одній адресі)
        let tiles: Vec<(usize, Option<usize>, [i16; 2])> = fixtures
            .iter()
            .enumerate()
            .flat_map(|(i, f)| {
                std::iter::once((i, None, pos(f, i)))
                    .chain(f.copies.iter().enumerate().map(move |(k, p)| (i, Some(k), *p)))
            })
            .collect();
        for (i, copy, [x, y]) in tiles {
            let f = &fixtures[i];
            let key = match copy {
                Some(k) => format!("{}@{k}", f.id),
                None => f.id.clone(),
            };
            // перемістити плитку (сам прилад або копію)
            let place = |to: [i16; 2]| match copy {
                Some(k) => {
                    let mut copies = f.copies.clone();
                    copies[k] = to;
                    Command::PlaceCopies { id: f.id.clone(), copies }
                }
                None => Command::PlaceFixture { id: f.id.clone(), pos: Some(to) },
            };
            let mut min = pos2(area.left() + x as f32 * PLAN_CELL, area.top() + y as f32 * PLAN_CELL);
            if let Some((id, off)) = &self.plan_drag {
                if *id == key || (in_group(id) && group.contains(&f.id)) {
                    min += *off;
                }
            }
            let rect = Rect::from_min_size(min, sizes[i]);
            let resp = self.tile(ui, rect, f, eff_ids, true, copy);
            if resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            // без миші: стрілки зсувають плитку у фокусі на клітинку, із Shift — на чотири
            if resp.has_focus() && !f.locked {
                let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, filter));
                let step = if ui.input(|i| i.modifiers.shift) { 4 } else { 1 };
                let key = |k: egui::Key| {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k) | i.consume_key(egui::Modifiers::SHIFT, k))
                };
                let d = [
                    (egui::Key::ArrowLeft, [-step, 0]),
                    (egui::Key::ArrowRight, [step, 0]),
                    (egui::Key::ArrowUp, [0, -step]),
                    (egui::Key::ArrowDown, [0, step]),
                ]
                .into_iter()
                .find(|(k, _)| key(*k));
                if let Some((_, [dx, dy])) = d {
                    let max_x = ((w - sizes[i].x) / PLAN_CELL).floor().max(0.0) as i16;
                    let nx = (x + dx).clamp(0, max_x);
                    let ny = (y + dy).max(0);
                    self.send(place([nx, ny]));
                }
            }
            if resp.drag_started() {
                self.plan_drag = Some((key.clone(), egui::Vec2::ZERO));
            }
            if resp.dragged() {
                if let Some((_, off)) = self.plan_drag.as_mut() {
                    // плитка не виходить за видиму частину панелі приладів (вниз — до її низу, план там доросте)
                    let base = pos2(area.left() + x as f32 * PLAN_CELL, area.top() + y as f32 * PLAN_CELL);
                    let room = area.with_max_y(area.bottom().max(ui.clip_rect().bottom())).intersect(ui.clip_rect());
                    let lo = room.min - base;
                    let hi = (room.max - sizes[i] - base).max(lo);
                    // зсув — від точки натискання: вивели мишу за край і повернули — плитка знову під курсором
                    let d = ui.input(|i| Some(i.pointer.interact_pos()? - i.pointer.press_origin()?));
                    *off = d.unwrap_or(*off + resp.drag_delta()).clamp(lo, hi);
                }
            }
            if resp.drag_stopped() {
                if let Some((_, off)) = self.plan_drag.take() {
                    let d = [(off.x / PLAN_CELL).round() as i16, (off.y / PLAN_CELL).round() as i16];
                    let shift = |[x, y]: [i16; 2], sz: egui::Vec2| {
                        let max_x = ((w - sz.x) / PLAN_CELL).floor().max(0.0) as i16;
                        [(x + d[0]).clamp(0, max_x), (y + d[1]).max(0)]
                    };
                    if group.contains(&f.id) {
                        // кілька вибраних — їдуть разом, як виділені значки на робочому столі
                        for (j, g) in fixtures.iter().enumerate().filter(|(_, g)| group.contains(&g.id)) {
                            self.send(Command::PlaceFixture {
                                id: g.id.clone(),
                                pos: Some(shift(pos(g, j), sizes[j])),
                            });
                            if !g.copies.is_empty() {
                                let copies = g.copies.iter().map(|c| shift(*c, sizes[j])).collect();
                                self.send(Command::PlaceCopies { id: g.id.clone(), copies });
                            }
                        }
                    } else {
                        self.send(place(shift([x, y], sizes[i])));
                    }
                }
            }
        }
        area
    }

    /// Екран на плані: рамка з кольорами країв картинки; перетягується мишею чи стрілками.
    fn plan_screen(&mut self, ui: &mut Ui, area: Rect, [x, y, sw, sh]: [i16; 4]) {
        const KEY: &str = "#screen";
        let max_x = ((area.width() / PLAN_CELL).floor() as i16 - sw).max(0);
        let mut min = pos2(area.left() + x as f32 * PLAN_CELL, area.top() + y as f32 * PLAN_CELL);
        if let Some((id, off)) = &self.plan_drag {
            if id == KEY {
                min += *off;
            }
        }
        let rect = Rect::from_min_size(min, vec2(sw as f32, sh as f32) * PLAN_CELL);
        let resp = ui
            .interact(rect, Id::new("plan-screen"), Sense::click_and_drag())
            .on_hover_text("Екран. Прилади світять кольором найближчого до них краю картинки");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Екран на плані"));
        paint_screen(ui.painter(), rect, self.v.screen_frame.as_deref(), &self.monitor_name());
        if resp.has_focus() {
            ui.painter().rect_stroke(rect.expand(6.0), radius(R_MD), Stroke::new(2.0_f32, ACCENT), StrokeKind::Outside);
            let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, filter));
            let step = if ui.input(|i| i.modifiers.shift) { 4 } else { 1 };
            let key = |k: egui::Key| {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k) | i.consume_key(egui::Modifiers::SHIFT, k))
            };
            let d = [
                (egui::Key::ArrowLeft, [-step, 0]),
                (egui::Key::ArrowRight, [step, 0]),
                (egui::Key::ArrowUp, [0, -step]),
                (egui::Key::ArrowDown, [0, step]),
            ]
            .into_iter()
            .find(|(k, _)| key(*k));
            if let Some((_, [dx, dy])) = d {
                self.move_screen([(x + dx).clamp(0, max_x), (y + dy).max(0)]);
            }
        }
        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if resp.drag_started() {
            self.plan_drag = Some((KEY.into(), egui::Vec2::ZERO));
        }
        if resp.dragged() {
            if let Some((_, off)) = self.plan_drag.as_mut() {
                let base = pos2(area.left() + x as f32 * PLAN_CELL, area.top() + y as f32 * PLAN_CELL);
                let room = area.with_max_y(area.bottom().max(ui.clip_rect().bottom())).intersect(ui.clip_rect());
                let lo = room.min - base;
                let hi = (room.max - rect.size() - base).max(lo);
                let d = ui.input(|i| Some(i.pointer.interact_pos()? - i.pointer.press_origin()?));
                *off = d.unwrap_or(*off + resp.drag_delta()).clamp(lo, hi);
            }
        }
        if resp.drag_stopped() {
            if let Some((_, off)) = self.plan_drag.take() {
                let nx = ((x as f32 * PLAN_CELL + off.x) / PLAN_CELL).round().clamp(0.0, max_x as f32);
                let ny = ((y as f32 * PLAN_CELL + off.y) / PLAN_CELL).round().max(0.0);
                self.move_screen([nx as i16, ny as i16]);
            }
        }
        // кольори країв живі — оновлюємо разом із кадрами захоплення
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    }

    fn move_screen(&mut self, [x, y]: [i16; 2]) {
        let mut s = self.v.screen.clone();
        if let Some(r) = s.rect.as_mut() {
            (r[0], r[1]) = (x, y);
            self.send(Command::SetScreen(s));
        }
    }

    /// Назва монітора, з якого береться картинка, для підпису на зображенні екрана.
    pub fn monitor_name(&self) -> String {
        match self.v.screen.monitor {
            None => "Основний монітор".into(),
            Some(m) => match self.monitors.get(m - 1) {
                Some(n) => format!("{m} — {n}"),
                None => format!("Монітор {m}"),
            },
        }
    }

    /// Плитка приладу; `drag` — на плані плитку можна перетягувати.
    fn tile(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        f: &nitor_core::Fixture,
        eff_ids: &[String],
        drag: bool,
        copy: Option<usize>,
    ) -> egui::Response {
        let id = Id::new(("tile", &f.id, copy));
        self.tile_rects.push((f.id.clone(), rect));
        // заблокована на плані плитка вибирається, але не перетягується
        let sense = if drag && !f.locked { Sense::click_and_drag() } else { Sense::click() };
        let tip = match copy {
            Some(_) => format!("{}\nДублікат на плані: ті самі канали DMX", f.profile),
            None => f.profile.clone(),
        };
        let resp = ui.interact(rect, id, sense).on_hover_text(tip);
        let selected = self.sel.contains(&f.id);
        let p = ui.painter().clone();
        // плитка піднімається на 2 px під мишею й світлішає; рамка — лише у вибраної
        let (h, _) = nitor_ui::anim::hover_press(ui.ctx(), id, resp.hovered(), false);
        let rect = nitor_ui::anim::lift_rect(rect, h, 0.0, 2.0);
        let (fill, stroke) =
            if selected { (ACCENT_SOFT, ACCENT) } else { (RAISED.lerp_to_gamma(LINE, h), Color32::TRANSPARENT) };
        p.rect(rect, radius(R_LG), fill, Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
        if resp.has_focus() {
            p.rect_stroke(rect.expand(2.0), radius(R_LG + 2), Stroke::new(2.0_f32, ACCENT), StrokeKind::Outside);
        }
        let end_addr = self.v.end(f);
        let lock = if drag && f.locked { ", заблоковано на плані" } else { "" };
        let dup = if copy.is_some() { ", дублікат" } else { "" };
        let label = format!("{}, DMX {}–{}{dup}{lock}", f.name, f.address, end_addr);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &label));
        // смуга LED-бару (і бар в режимі з одним сегментом) чи кругла лампа
        let n = self.v.bar_cells(f);
        let live = self.v.live.get(&f.id).cloned().unwrap_or_default();
        let ctx = ui.ctx().clone();
        // живий колір без миготіння на екрані (строб, «Спалах»): WCAG 2.3.1
        let paint = |c: Option<&[u8; 4]>, k: usize| {
            let [r, g, b, w] = c.copied().unwrap_or([0, 0, 0, 0]);
            let col = Color32::from_rgb(r.saturating_add(w), g.saturating_add(w), b.saturating_add(w));
            anim::calm_color(&ctx, Id::new(("calm", &f.id, copy, k)), col)
        };
        let inner = rect.shrink(S2);
        let shift = ui.input(|i| i.modifiers.shift);
        let mut seg_clicked = false;
        let mut lamp_bottom;
        // на плані, поки працює «Колір з екрана», — перемикач участі приладу в правому верхньому куті
        let scr_btn = (drag && self.v.screen.on).then(|| {
            let top = if n > 0 { inner.top() + S2 + 6.0 } else { rect.top() + S1 };
            Rect::from_min_size(pos2(inner.right() - 20.0, top), vec2(20.0, 20.0))
        });
        if n > 0 {
            let bw = inner.width() - scr_btn.map_or(0.0, |r| r.width() + S1);
            let bar = Rect::from_min_size(pos2(inner.left(), inner.top() + S2), vec2(bw, 32.0));
            p.rect_filled(bar, radius(R_SM), INK);
            let cells = bar.shrink(3.0);
            let cw = (cells.width() - 3.0 * (n as f32 - 1.0)) / n as f32;
            for k in 0..n {
                let cr = Rect::from_min_size(
                    pos2(cells.left() + k as f32 * (cw + 3.0), cells.top()),
                    vec2(cw, cells.height()),
                );
                // одна клітинка — це весь прилад, а не «сегмент 1»
                let sid = if n == 1 { f.id.clone() } else { format!("{}#{k}", f.id) };
                let cresp = ui
                    .interact(cr, Id::new(("seg", &sid, copy)), Sense::click())
                    .on_hover_text(format!("Сегмент {}", k + 1));
                p.rect_filled(cr, egui::CornerRadius::same(3), paint(live.get(k), k));
                let seg_sel = self.sel.contains(&sid);
                let seg_name = format!("{}, сегмент {}", f.name, k + 1);
                cresp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, seg_sel, &seg_name)
                });
                widgets::focus_ring(ui, &cresp, cr, 3);
                if seg_sel {
                    p.rect_stroke(
                        cr.expand(1.0),
                        egui::CornerRadius::same(3),
                        Stroke::new(2.0_f32, ACCENT),
                        StrokeKind::Outside,
                    );
                } else if cresp.hovered() {
                    p.rect_stroke(cr, egui::CornerRadius::same(3), Stroke::new(1.0_f32, MUTED), StrokeKind::Outside);
                }
                if cresp.double_clicked() {
                    self.open_props(&f.id);
                    seg_clicked = true;
                } else if cresp.clicked() {
                    self.pick(&sid, shift);
                    seg_clicked = true;
                }
                if cresp.secondary_clicked() {
                    self.menu_copy = copy;
                    let m = self.fixture_menu(&sid);
                    self.want_menu(m);
                }
            }
            lamp_bottom = bar.bottom() + S3;
        } else {
            let c = pos2(inner.center().x, inner.top() + S1 + 22.0);
            let col = paint(live.first(), 0);
            let glow = (col.r() as f32 + col.g() as f32 + col.b() as f32) / 90.0;
            if glow > 0.5 {
                for i in (1..=4).rev() {
                    let a = 0.5 * (1.0 - i as f32 / 5.0) * 0.5;
                    p.circle_filled(
                        c,
                        22.0 + glow * i as f32 / 4.0,
                        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), (a * 255.0) as u8),
                    );
                }
            }
            p.circle(
                c,
                22.0,
                if col == Color32::BLACK { Color32::BLACK } else { col },
                Stroke::new(1.0_f32, LINE_STRONG),
            );
            lamp_bottom = c.y + 22.0 + S2;
        }
        let text = |s: &str, f: egui::FontId, col: Color32, y: &mut f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), f, col);
            job.wrap = egui::text::TextWrapping::truncate_at_width(inner.width());
            job.halign = Align::Center;
            let g = ui.fonts(|fo| fo.layout_job(job));
            let h = g.size().y;
            p.galley(pos2(inner.center().x, *y), g, col);
            *y += h;
        };
        text(&f.name, bold(FS_MD), TEXT, &mut lamp_bottom);
        let end = self.v.end(f);
        // на синюватому тлі вибраної плитки — синювато-сірий, а не нейтральний сірий (9.4:1)
        let second = if selected { TEXT.lerp_to_gamma(ACCENT, 0.35) } else { MUTED };
        text(&format!("DMX {}–{}", f.address, end), font(FS_SM), second, &mut lamp_bottom);
        let badge = if let Some(n) = f.preset {
            presets_of(self.v.channels(f)).get(n as usize - 1).map_or(format!("Пресет {n}"), |p| p.name.clone())
        } else if eff_ids.contains(&f.id) {
            self.v.show.effect.kind.label().to_string()
        } else {
            String::new()
        };
        if !badge.is_empty() {
            let label = format!("●  {badge}");
            text(&label, font(FS_SM), second, &mut lamp_bottom);
        }
        if drag && f.locked {
            let r = Rect::from_min_size(pos2(inner.left(), rect.bottom() - S1 - 14.0), vec2(14.0, 14.0));
            nitor_ui::icons::image("lock", 14.0, MUTED).paint_at(ui, r);
        }
        // дублікат (та сама адреса DMX) — значок копії в правому нижньому куті
        if copy.is_some() {
            let r = Rect::from_min_size(pos2(inner.right() - 14.0, rect.bottom() - S1 - 14.0), vec2(14.0, 14.0));
            nitor_ui::icons::image("copy", 14.0, MUTED).paint_at(ui, r);
        }
        if let Some(r) = scr_btn {
            let on = !self.v.screen.skip.contains(&f.id);
            let tip = if on {
                "Бере колір з екрана. Клацніть, щоб світив як звичайно"
            } else {
                "Не бере колір з екрана. Клацніть, щоб брав"
            };
            let b = ui.interact(r, Id::new(("scr-on", &f.id, copy)), Sense::click()).on_hover_text(tip);
            b.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, "Колір з екрана"));
            if b.hovered() {
                p.rect_filled(r, radius(R_SM), LINE_STRONG);
            }
            widgets::focus_ring(ui, &b, r, R_SM);
            let (icon, col) = if on { ("monitor", TEXT) } else { ("monitorOff", MUTED) };
            nitor_ui::icons::image(icon, 14.0, col).paint_at(ui, Rect::from_center_size(r.center(), vec2(14.0, 14.0)));
            if b.clicked() {
                self.act(ui.ctx(), Act::ScreenSkip(vec![f.id.clone()], on));
                return resp;
            }
        }
        if seg_clicked {
            return resp;
        }
        if resp.double_clicked() {
            self.select_only(&f.id);
            self.open_props(&f.id);
        } else if resp.clicked() {
            self.pick(&f.id, shift);
        }
        if resp.secondary_clicked() {
            self.menu_copy = copy;
            let m = self.fixture_menu(&f.id);
            self.want_menu(m);
        }
        if drag && !f.locked { resp.on_hover_cursor(egui::CursorIcon::Grab) } else { resp }
    }

    // ----------------------------------------------------------------- колір --
    fn color_panel(&mut self, ui: &mut Ui) -> Rect {
        ui.horizontal(|ui| {
            ui.set_min_height(CONTROL_H_SM);
            widgets::h2(ui, "Колір");
            widgets::help(ui, Self::panel_help("Колір").unwrap_or_default());
        });
        ui.add_space(S3 - S2);
        self.color_pane(ui);
        // «Пресети» — нижче кольору й лише коли вибрано прилад із вбудованими програмами. Якщо модель має
        // програми в іншому режимі DMX — підказка змінити режим
        let sel = self.sel_fixtures();
        let targets: Vec<String> = sel.iter().filter(|id| self.v.preset_fixtures.contains(id)).cloned().collect();
        let other_mode = targets.is_empty()
            && sel.iter().filter_map(|id| self.v.fixture(id)).filter_map(|f| f.model.as_ref()).any(|m| {
                nitor_core::library::find(&m.m, &m.n)
                    .is_some_and(|lm| lm.modes.iter().any(|md| nitor_core::fixtures::has_presets(md.channels())))
            });
        if targets.is_empty() && !other_mode {
            return Rect::NOTHING;
        }
        ui.add_space(S5);
        ui.horizontal(|ui| {
            ui.set_min_height(CONTROL_H_SM);
            widgets::h2(ui, "Пресети");
            widgets::help(ui, Self::panel_help("Пресети").unwrap_or_default());
        });
        ui.add_space(S3 - S2);
        if targets.is_empty() {
            widgets::empty_state(
                ui,
                "grid",
                "Пресети недоступні в цьому режимі",
                "Вбудовані програми працюють лише в деяких режимах DMX. Двічі клацніть прилад і натисніть «Змінити режим». Режим на самому приладі теж має бути таким самим.",
            );
        } else {
            self.presets_pane(ui, &targets);
        }
        Rect::NOTHING
    }

    fn wheel_texture(&mut self, ctx: &egui::Context) -> egui::TextureHandle {
        if let Some(t) = &self.wheel {
            return t.clone();
        }
        let n = 440usize;
        let r = n as f64 / 2.0;
        let mut img = ColorImage::filled([n, n], Color32::TRANSPARENT);
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (x as f64 + 0.5 - r, y as f64 + 0.5 - r);
                let d = dx.hypot(dy);
                if d > r {
                    continue;
                }
                let h = (dy.atan2(dx) / (2.0 * std::f64::consts::PI) + 1.0) % 1.0;
                let c = wheel_hsv(h, d / r, 1.0);
                let a = if d > r - 2.0 { 128 } else { 255 };
                img[(x, y)] = Color32::from_rgba_unmultiplied(c.0, c.1, c.2, a);
            }
        }
        let t = ctx.load_texture("wheel", img, TextureOptions::LINEAR);
        self.wheel = Some(t.clone());
        t
    }

    fn color_pane(&mut self, ui: &mut Ui) {
        let tex = self.wheel_texture(ui.ctx());
        // вказівник — колір першого вибраного (відтінок і насиченість; чорний — без вказівника)
        let marker = self.first_sel_color().map(|(c, _)| c).filter(|c| *c != Rgb::BLACK);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = S4;
            let size = 2.0 * WHEEL_R;
            let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
            ui.painter().image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            let resp = resp.on_hover_cursor(egui::CursorIcon::Crosshair);
            let at = |pos: Pos2| {
                let d = pos - rect.center();
                let s = (d.length() / WHEEL_R).min(1.0) as f64;
                let h = ((d.y as f64).atan2(d.x as f64) / (2.0 * std::f64::consts::PI) + 1.0) % 1.0;
                wheel_hsv(h, s, 1.0)
            };
            if resp.is_pointer_button_down_on() && (resp.dragged() || resp.drag_started() || resp.clicked()) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let c = at(pos);
                    if c != self.last_color || resp.drag_started() || resp.clicked() {
                        self.pick_color(c);
                    }
                }
            } else if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    self.pick_color(at(pos));
                }
            }
            if let Some(c) = marker {
                let (h, s, _) = rgb_to_hsv(c.0 as f64, c.1 as f64, c.2 as f64);
                let a = (h * std::f64::consts::TAU) as f32;
                let m = rect.center() + vec2(a.cos(), a.sin()) * (s as f32).min(1.0) * WHEEL_R;
                let p = ui.painter();
                p.circle_filled(m, 8.0, c32(c));
                p.circle_stroke(m, 8.0, Stroke::new(2.0_f32, WHITE));
                p.circle_stroke(m, 10.0, Stroke::new(1.0_f32, rgba(0, 0, 0, 0.6)));
            }
            if resp.secondary_clicked() {
                let m = self.color_menu();
                self.want_menu(m);
            }
            self.palette_grid(ui);
        });
        ui.add_space(S3);
        self.hex_row(ui);
        ui.add_space(S4);
        // показувати лише ті канали, що є у вибраних приладів (або всі, якщо нічого не вибрано)
        let items = self.sel_items();
        let fixtures: Vec<String> = if items.is_empty() {
            self.v.show.fixtures.iter().map(|f| f.id.clone()).collect()
        } else {
            self.sel_fixtures()
        };
        let mut roles = std::collections::BTreeSet::new();
        for id in &fixtures {
            if let Some(f) = self.v.fixture(id) {
                roles.extend(self.v.channels(f).iter().cloned());
            }
        }
        let first = items.first().and_then(|i| self.item_color(i));
        ui.spacing_mut().item_spacing.y = S2;
        for (key, label, color) in SLIDERS {
            let always = ["r", "g", "b", "w", "dimmer"].contains(&key);
            // строб — лише коли вибрано прилад, що його має
            if !always && !roles.contains(key) || key == "strobe" && items.is_empty() {
                continue;
            }
            let mut v = first.as_ref().map_or(0.0, |f| f.channel(key) as f32);
            if slider_row(ui, Id::new(("sl", key)), label, &mut v, 255.0, color, Shown::Raw, 84.0, key != "strobe") {
                let mut cv = ColorValues::default();
                let b = v as u8;
                match key {
                    "r" => cv.r = Some(b),
                    "g" => cv.g = Some(b),
                    "b" => cv.b = Some(b),
                    "w" => cv.w = Some(b),
                    "a" => cv.a = Some(b),
                    "uv" => cv.uv = Some(b),
                    "dimmer" => cv.dimmer = Some(b),
                    _ => cv.strobe = Some(b),
                }
                self.set_color(cv);
            }
        }
    }

    fn presets_pane(&mut self, ui: &mut Ui, targets: &[String]) {
        let groups = [("color", "Кольори"), ("effect", "Ефекти"), ("gradient", "Градієнти"), ("sound", "Звук")];
        // у різних моделей різні програми: показуємо програми першого приладу, діють вони на прилади з таким самим списком
        let list_of = |id: &String| self.v.fixture(id).map(|f| presets_of(self.v.channels(f))).unwrap_or_default();
        let progs = targets.first().map(list_of).unwrap_or_default();
        let names = |l: &[nitor_core::fixtures::Program]| l.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let targets: Vec<String> = targets.iter().filter(|id| names(&list_of(id)) == names(&progs)).cloned().collect();
        let targets = &targets[..];
        // стандартні програми WASH 243 мають короткі підписи «1…9»; власні програми моделі — повні назви
        let wash = targets
            .first()
            .and_then(|id| self.v.fixture(id))
            .is_some_and(|f| !self.v.channels(f).iter().any(|c| c.starts_with("macro:")));
        let fx: Vec<nitor_core::Fixture> = targets.iter().filter_map(|id| self.v.fixture(id).cloned()).collect();
        let mut used = std::collections::HashMap::new();
        for f in &fx {
            if let Some(p) = f.preset {
                *used.entry(p).or_insert(0usize) += 1;
            }
        }
        let mut first = true;
        for (group, title) in groups {
            let list: Vec<(usize, &nitor_core::fixtures::Program)> =
                progs.iter().enumerate().filter(|(_, p)| p.group == group).collect();
            if list.is_empty() {
                continue;
            }
            if !first {
                ui.add_space(S4 - S2);
            }
            first = false;
            ui.label(widgets::muted(title));
            let w = ui.available_width();
            let min_w = if wash { 96.0 } else { 128.0 };
            let cols = if wash && group == "effect" { 9 } else { (((w + S2) / (min_w + S2)).floor() as usize).max(1) };
            let cw = (w - S2 * (cols as f32 - 1.0)) / cols as f32;
            let rows = list.len().div_ceil(cols);
            let (area, _) = ui.allocate_exact_size(vec2(w, rows as f32 * (CONTROL_H + S2) - S2), Sense::hover());
            for (j, (i, p)) in list.iter().enumerate() {
                let n = (*i + 1) as u8;
                let r = Rect::from_min_size(
                    pos2(
                        area.left() + (j % cols) as f32 * (cw + S2),
                        area.top() + (j / cols) as f32 * (CONTROL_H + S2),
                    ),
                    vec2(cw, CONTROL_H),
                );
                let resp = ui.interact(r, Id::new(("prog", n)), Sense::click()).on_hover_text(if p.lo == p.hi {
                    format!("{}, DMX {}", p.name, p.lo)
                } else {
                    format!("{}, DMX {}–{}", p.name, p.lo, p.hi)
                });
                let c = used.get(&n).copied().unwrap_or(0);
                let (fill, stroke, fg) = if c > 0 && c == fx.len() {
                    (ACCENT_STRONG, ACCENT_STRONG, WHITE)
                } else if c > 0 {
                    (RAISED, ACCENT, ACCENT)
                } else {
                    (if resp.hovered() { LINE } else { RAISED }, Color32::TRANSPARENT, TEXT)
                };
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, c > 0, &p.name));
                widgets::focus_ring(ui, &resp, r, R_MD);
                let painter = ui.painter();
                painter.rect(r, radius(R_MD), fill, Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
                let label = match group {
                    "effect" if wash => p.name.replace("Ефект ", ""),
                    "gradient" => p.name.replace(" градієнт", ""),
                    _ => p.name.clone(),
                };
                let sw = program_swatch(p);
                let sw_w = if sw.is_some() { 12.0 + S2 } else { 0.0 };
                // довга назва обрізається трикрапкою; повна — у підказці
                let mut job = egui::text::LayoutJob::simple_singleline(label, font(FS_SM), fg);
                job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 2.0 * S2 - sw_w);
                let galley = ui.fonts(|f| f.layout_job(job));
                let mut x = r.center().x - (galley.size().x + sw_w) / 2.0;
                if let Some(sw) = sw {
                    let sr = Rect::from_center_size(pos2(x + 6.0, r.center().y), vec2(12.0, 12.0));
                    paint_swatch(painter, sr, sw, p.group == "gradient");
                    x += sw_w;
                }
                painter.galley(pos2(x, r.center().y - galley.size().y / 2.0), galley, fg);
                if resp.clicked() {
                    self.send(Command::Preset { ids: targets.to_vec(), n: Some(Some(n)), speed: None });
                }
            }
        }
        ui.add_space(S4);
        let mut speed = fx.first().map_or(128.0, |f| f.speed as f32);
        if slider_row(ui, Id::new("presetSpeed"), "Швидкість", &mut speed, 255.0, ACCENT, Shown::Pct, 84.0, false)
        {
            self.send(Command::Preset { ids: targets.to_vec(), n: None, speed: Some(speed as u8) });
        }
        ui.add_space(S3 - S2);
        let any = fx.iter().any(|f| f.preset.is_some());
        if btn("Вимкнути пресет").icon("stop").enabled(any).show(ui).clicked() {
            self.send(Command::Preset { ids: targets.to_vec(), n: Some(None), speed: None });
        }
    }

    /// Поле HEX під колом: показує колір першого вибраного, Enter чи клік поза полем — застосувати.
    fn hex_row(&mut self, ui: &mut Ui) {
        let cur = self.first_sel_color().map(|(c, _)| c);
        let id = Id::new("hex-edit");
        let err_id = Id::new("hex-err");
        let mut field = Rect::NOTHING;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S2;
            widgets::field_label(ui, "HEX");
            let (sw, _) = ui.allocate_exact_size(vec2(CONTROL_H, CONTROL_H), Sense::hover());
            match cur {
                Some(c) => {
                    ui.painter().rect(sw, radius(R_MD), c32(c), Stroke::new(1.0_f32, LINE_STRONG), StrokeKind::Inside);
                }
                None => {
                    ui.painter().rect_stroke(sw, radius(R_MD), Stroke::new(1.0_f32, LINE), StrokeKind::Inside);
                }
            }
            let shown = cur.map(|c| c.hex().to_uppercase()).unwrap_or_default();
            let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| shown.clone());
            let r = widgets::input(ui, &mut text, "#RRGGBB", 110.0).on_hover_text(
                "Вписати колір, наприклад #FF8000. Діє на вибрані прилади або на всі, якщо нічого не вибрано",
            );
            field = r.rect;
            if r.changed() {
                ui.data_mut(|d| d.remove::<bool>(err_id));
            }
            if r.has_focus() {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
            } else if !ui.data(|d| d.get_temp::<bool>(err_id).unwrap_or(false)) {
                ui.data_mut(|d| d.remove::<String>(id));
            }
            if r.lost_focus() && text.trim() != shown {
                match nitor_core::Rgb::from_typed(&text) {
                    Ok(c) => {
                        self.set_color(ColorValues { hex: Some(c), ..Default::default() });
                        ui.data_mut(|d| d.remove::<String>(id));
                    }
                    // неправильне значення лишається в полі, щоб його можна було виправити
                    Err(_) => ui.data_mut(|d| {
                        d.insert_temp(err_id, true);
                        d.insert_temp(id, text.clone());
                    }),
                }
            }
            if let Some(c) = cur {
                ui.label(widgets::muted(format!("R {}   G {}   B {}", c.0, c.1, c.2)));
            }
        });
        if ui.data(|d| d.get_temp::<bool>(err_id).unwrap_or(false)) {
            ui.painter().rect_stroke(field, radius(R_MD), Stroke::new(2.0_f32, DANGER), StrokeKind::Inside);
            ui.label(RichText::new("Потрібно 3 або 6 знаків 0–9 і A–F, наприклад #FF8000").size(FS_SM).color(DANGER));
        }
    }

    /// Смужка з 8 умовних приладів: вибраний ефект ще до запуску, з тією ж швидкістю, розкидом і палітрою.
    fn effect_preview(&mut self, ui: &mut Ui, w: f32) {
        if !self.fold(ui, "effPreview", "Перегляд", None, true) {
            return;
        }
        let eff = nitor_core::Effect {
            kind: self.eff.kind,
            speed: speed_from_slider(self.eff.speed),
            spread: self.eff.spread as f64 / 100.0,
            colors: self.eff.colors.clone(),
            ..Default::default()
        };
        // без палітри ефект бере власний колір приладу — тут колір першого вибраного (або білий)
        let base = self.first_sel_color().map_or(Rgb(255, 255, 255), |(c, _)| c);
        let base = nitor_core::fixtures::Color::rgb(base.0 as f64, base.1 as f64, base.2 as f64);
        let t = ui.input(|i| i.time);
        let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        let p = ui.painter();
        p.rect(r, radius(R_MD), INK, Stroke::new(1.0_f32, LINE), StrokeKind::Inside);
        let n = 8;
        let d = (r.width() - 2.0 * S3) / n as f32;
        for i in 0..n {
            let c = nitor_core::effects::effect_color(&eff, i, n, t, 1.0, base);
            let ch = |v: f64| v.clamp(0.0, 255.0) as u8;
            let col = Color32::from_rgb(ch(c.r), ch(c.g), ch(c.b));
            let col = anim::calm_color(ui.ctx(), Id::new(("calm-preview", i)), col);
            let at = pos2(r.left() + S3 + d * (i as f32 + 0.5), r.center().y);
            p.circle_filled(at, 13.0, alpha(col, 0.25));
            p.circle_filled(at, 9.0, col);
        }
        // 20 кадрів/с досить для перегляду; не будимо програму, коли смужки не видно: прокручено за край,
        // відкрито вікно чи меню поверх або вікно згорнуто
        let seen = ui.is_rect_visible(r) && !self.any_dialog() && self.menu.is_none();
        if seen && !ui.input(|i| i.viewport().minimized.unwrap_or(false)) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Частина панелі, що згортається; стан зберігається в налаштуваннях. Повертає, чи розгорнуто.
    fn fold(&mut self, ui: &mut Ui, key: &str, text: &str, help: Option<&str>, default: bool) -> bool {
        let open = self.v.prefs.folds.get(key).copied().unwrap_or(default);
        let now = widgets::fold(ui, key, text, help, open);
        if now != open {
            self.set_prefs(|p| {
                p.folds.insert(key.to_string(), now);
            });
        }
        now
    }

    /// Крива переходу між сценами: три плитки з графіком (налаштування зберігається).
    fn fade_curve_row(&mut self, ui: &mut Ui, w: f32) {
        use nitor_core::engine::FadeCurve;
        if !self.fold(ui, "fadeCurve", "Крива переходу", None, false) {
            return;
        }
        let cur = self.v.prefs.fade_curve;
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S1;
            let curves = [
                (FadeCurve::Linear, "Рівно", "Світло змінюється рівномірно"),
                (FadeCurve::EaseIn, "М'який старт", "Спершу повільно, наприкінці швидше"),
                (FadeCurve::EaseOut, "М'який кінець", "Спершу швидко, наприкінці плавно сповільнюється"),
            ];
            let cw = (w - 2.0 * S1) / 3.0;
            for (c, name, tip) in curves {
                let on = c == cur;
                let (r, resp) = ui.allocate_exact_size(vec2(cw, 58.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, name));
                let (fill, stroke) = if on {
                    (ACCENT_SOFT, ACCENT)
                } else if resp.hovered() {
                    (LINE, Color32::TRANSPARENT)
                } else {
                    (RAISED, Color32::TRANSPARENT)
                };
                widgets::focus_ring(ui, &resp, r, R_MD);
                let p = ui.painter();
                p.rect(r, radius(R_MD), fill, Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
                let g = Rect::from_min_size(r.min + vec2(S3, S2), vec2(r.width() - 2.0 * S3, 26.0));
                let pts: Vec<Pos2> = (0..=24)
                    .map(|k| {
                        let t = k as f64 / 24.0;
                        pos2(g.left() + t as f32 * g.width(), g.bottom() - c.apply(t) as f32 * g.height())
                    })
                    .collect();
                p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, if on { ACCENT } else { MUTED })));
                p.text(
                    pos2(r.center().x, r.bottom() - S2),
                    Align2::CENTER_BOTTOM,
                    name,
                    font(FS_SM),
                    if on { TEXT } else { MUTED },
                );
                if resp.on_hover_text(tip).clicked() && !on {
                    pick = Some(c);
                }
            }
        });
        if let Some(c) = pick {
            self.set_prefs(|p| p.fade_curve = c);
        }
    }

    // ------------------------------------------------------------------ сцени --
    fn scenes_block(&mut self, ui: &mut Ui) -> Rect {
        let start = ui.cursor().min;
        let first = self.v.prefs.scenes_first;
        let edit = self.layout_edit;
        let mut swap = false;
        Self::panel_head(ui, "Сцени", |ui| swap = edit && Self::swap_button(ui, first));
        if swap {
            self.act(ui.ctx(), Act::SwapSide);
        }
        let w = ui.available_width();
        // спершу кнопки сцен — їх натискають на виступі; створення нової сцени — під ними
        let names: Vec<String> = self.v.show.scenes.keys().cloned().collect();
        if names.is_empty() {
            ui.add_space(S2);
            widgets::empty_state(
                ui,
                "layers",
                "Збережених сцен немає",
                "Налаштуйте світло, введіть назву нижче й натисніть «Зберегти».",
            );
            ui.add_space(S4);
        }
        let has_scenes = !names.is_empty();
        let gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = S1;
        for name in names {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S1;
                // значок окремо від назви: вмикає й вимикає сцену
                let on = self.v.active_scene.as_deref() == Some(name.as_str());
                let (icon, tip, kind) = if on {
                    ("stop", "Вимкнути сцену", Kind::Toggled)
                } else {
                    ("play", "Увімкнути сцену", Kind::Normal)
                };
                if icon_btn(icon).round().kind(kind).tip(tip).show(ui).clicked() {
                    if on {
                        let ids: Vec<String> = self
                            .v
                            .show
                            .scenes
                            .get(&name)
                            .map(|s| s.fixtures.keys().cloned().collect())
                            .unwrap_or_default();
                        if !ids.is_empty() {
                            self.send(Command::Clear { ids });
                        }
                    } else {
                        let fade = self.scene_fade;
                        self.send(Command::RecallScene { name: name.clone(), fade });
                    }
                }
                let bw = ui.available_width() - 2.0 * (CONTROL_H_SM + S1);
                // поки сцена плавно вмикається, кнопка заповнюється зліва направо
                let k = match self.v.fade {
                    Some((t0, dur)) if on && dur > 0.0 => ((self.core.now() - t0) / dur).clamp(0.0, 1.0) as f32,
                    _ => 0.0,
                };
                if k > 0.0 && k < 1.0 {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                }
                // увімкнену сцену видно з першого погляду: вибрана кнопка (тло й рамка акценту)
                let kind = if on { Kind::Toggled } else { Kind::Normal };
                let r = btn(name.clone()).min_width(bw).left().kind(kind).progress(k).tip(scene_tip(&name)).show(ui);
                self.scene_button(&r, &name);
                if r.secondary_clicked() {
                    let m = self.scene_menu(Some(&name));
                    self.want_menu(m);
                }
                if icon_btn("download").small().tip("Зберегти сцену у файл").show(ui).clicked() {
                    self.act(ui.ctx(), Act::SaveSceneFile(name.clone()));
                }
                if icon_btn("trash").small().tip("Видалити сцену").show(ui).clicked() {
                    self.act(ui.ctx(), Act::DeleteScene(name.clone()));
                }
            });
        }
        ui.spacing_mut().item_spacing.y = gap;
        if has_scenes {
            // тонка лінія відділяє сцени від створення нової
            ui.add_space(S3);
            let (line, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
            ui.painter().rect_filled(line, 0.0, LINE);
            ui.add_space(S3 - S2);
        }
        ui.horizontal(|ui| {
            let r = widgets::input(ui, &mut self.scene_name, "Назва нової сцени", w - 110.0);
            if r.secondary_clicked() {
                let m = self.input_menu(r.id);
                self.want_menu(m);
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let label = if self.flashing("sceneSave") { "Збережено" } else { "Зберегти" };
            let kind = if self.flashing("sceneSave") { Kind::Done } else { Kind::Normal };
            let mut b = btn(label).kind(kind).min_width(100.0);
            if self.flashing("sceneSave") {
                b = b.icon("check");
            }
            if b.show(ui).clicked() || enter {
                let name = self.scene_name.trim().to_string();
                if name.is_empty() {
                    self.toast("Вкажіть назву сцени", false);
                } else {
                    let with_effect = self.scene_with_effect;
                    if self.send(Command::SaveScene { name, with_effect }) {
                        self.scene_name.clear();
                        self.flash("sceneSave");
                    }
                }
            }
        });
        ui.add_space(S3 - S2);
        widgets::check(ui, &mut self.scene_with_effect, "Зберегти разом з ефектом");
        ui.add_space(S3 - S2);
        widgets::field_label(ui, "Час переходу, с");
        widgets::number_f(ui, &mut self.scene_fade, 0.0, 60.0, 0.1, 1, w);
        ui.add_space(S3 - S2);
        self.fade_curve_row(ui, w);
        ui.add_space(S3 - S2);
        if btn("Відкрити з файлу").small().icon("upload").show(ui).clicked() {
            self.act(ui.ctx(), Act::OpenSceneFile);
        }
        Rect::from_min_max(start, pos2(start.x + w, ui.cursor().min.y))
    }

    /// Кнопка в заголовку «Ефектів» і «Сцен»: перемістити блок вище чи нижче.
    fn swap_button(ui: &mut Ui, on_top: bool) -> bool {
        let (icon, tip) = if on_top {
            ("arrowDown", "Перемістити нижче")
        } else {
            ("arrowUp", "Перемістити вище")
        };
        icon_btn(icon).small().kind(Kind::Ghost).tip(tip).show(ui).clicked()
    }

    fn scene_button(&mut self, r: &egui::Response, name: &str) {
        if ui_alt(r) {
            if r.is_pointer_button_down_on() {
                self.flash_start(FlashSource::Scene(name.into()), FlashHold::Pointer);
            }
        } else if r.clicked() {
            let fade = self.scene_fade;
            self.send(Command::RecallScene { name: name.into(), fade });
        }
    }

    /// Групи — рядок кнопок над приладами.
    fn groups_row(&mut self, ui: &mut Ui) {
        let groups: Vec<(String, usize, bool)> = self
            .v
            .show
            .groups
            .iter()
            .map(|(n, ids)| (n.clone(), ids.len(), !ids.is_empty() && ids.iter().all(|i| self.sel.contains(i))))
            .collect();
        if groups.is_empty() && self.v.operator {
            return;
        }
        let shift = ui.input(|i| i.modifiers.shift);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(S1, S1);
            for (name, n, on) in groups {
                let r = btn(name.clone())
                    .small()
                    .icon("users")
                    .kind(if on { Kind::Toggled } else { Kind::Normal })
                    .tip(format!("Приладів: {n}. Shift + клік — додати до вибору"))
                    .show(ui);
                if r.clicked() {
                    self.pick_group(&name, shift);
                }
                if r.secondary_clicked() {
                    let m = self.group_menu(&name);
                    self.want_menu(m);
                }
            }
            if !self.v.operator
                && btn("Група")
                    .small()
                    .icon("plus")
                    .enabled(!self.sel.is_empty())
                    .tip("Зберегти вибрані прилади як групу")
                    .show(ui)
                    .clicked()
            {
                self.act(ui.ctx(), Act::AskNewGroup);
            }
        });
        ui.add_space(S3 - S2);
    }

    /// Вихід з режиму оператора: з PIN — через вікно, без PIN — утриманням кнопки 3 с.
    fn exit_operator_button(&mut self, ui: &mut Ui) {
        const HOLD: f32 = 3.0;
        if self.v.has_pin {
            if btn("Вийти").icon("lock").tip("Вийти з режиму оператора").show(ui).clicked() {
                self.act(ui.ctx(), Act::AskExitOperator);
            }
            return;
        }
        let held = self.exit_hold.map_or(0.0, |t| t.elapsed().as_secs_f32());
        let r = btn("Вийти")
            .icon("lock")
            .progress(held / HOLD)
            .tip("Утримуйте 3 секунди, щоб вийти з режиму оператора")
            .show(ui);
        if !r.is_pointer_button_down_on() {
            self.exit_hold = None;
        } else if self.exit_hold.is_none() {
            self.exit_hold = Some(std::time::Instant::now());
        } else if held >= HOLD {
            self.exit_hold = None;
            self.send(Command::Operator { on: false, pin: String::new() });
        }
        if self.exit_hold.is_some() {
            ui.ctx().request_repaint();
        }
    }

    /// Екран оператора: групи, кольори палітри, сцени. Без патчу, налаштувань і редагування.
    pub fn operator_layout(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG)).show(ctx, |ui| {
            let full = ui.max_rect();
            let cols = if full.width() > 900.0 { 3 } else { 1 };
            let w = full.width() / cols as f32;
            let col =
                |i: usize| Rect::from_min_size(pos2(full.left() + w * i as f32, full.top()), vec2(w, full.height()));
            for i in 1..cols {
                ui.painter().vline(col(i).left(), full.y_range(), Stroke::new(1.0_f32, LINE));
            }
            let groups = |app: &mut App, ui: &mut Ui| {
                let target =
                    if app.sel.is_empty() { "Для всіх приладів" } else { "Для вибраних" };
                Self::panel_head(ui, "Групи", |ui| {
                    ui.label(widgets::muted(target));
                });
                if app.v.show.groups.is_empty() {
                    ui.label(widgets::muted("Груп немає — кольори й сцени діють на всі прилади"));
                } else {
                    app.groups_row(ui);
                    if !app.sel.is_empty() && btn("Усі прилади").small().show(ui).clicked() {
                        app.sel.clear();
                    }
                }
            };
            let colors = |app: &mut App, ui: &mut Ui| {
                Self::panel_head(ui, "Кольори", |_| {});
                app.static_grid(ui);
            };
            let scenes = |app: &mut App, ui: &mut Ui| {
                Self::panel_head(ui, "Сцени", |_| {});
                let names: Vec<String> = app.v.show.scenes.keys().cloned().collect();
                if names.is_empty() {
                    ui.label(widgets::muted("Збережених сцен немає"));
                }
                let bw = ui.available_width();
                for name in names {
                    let r = btn(name.clone()).icon("play").min_width(bw).left().tip(scene_tip(&name)).show(ui);
                    app.scene_button(&r, &name);
                }
            };
            if cols == 3 {
                self.column(ui, col(0), "op-groups", |a, ui| {
                    groups(a, ui);
                    Rect::NOTHING
                });
                self.column(ui, col(1), "op-colors", |a, ui| {
                    colors(a, ui);
                    Rect::NOTHING
                });
                self.column(ui, col(2), "op-scenes", |a, ui| {
                    scenes(a, ui);
                    Rect::NOTHING
                });
            } else {
                self.column(ui, full, "op-all", |a, ui| {
                    groups(a, ui);
                    ui.add_space(S5);
                    colors(a, ui);
                    ui.add_space(S5);
                    scenes(a, ui);
                    Rect::NOTHING
                });
            }
        });
    }

    // ------------------------------------------------------- ефекти й сцени --
    /// Права колонка: «Ефекти» і «Сцени» в обраному порядку. Повертає прямокутник сцен (для меню).
    fn side_panel(&mut self, ui: &mut Ui) -> Rect {
        // кожен блок — окрема картка, щоб «Ефекти» і «Сцени» не зливалися в одне
        let card = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            // без рамки: картку й так відділяє тло `SURFACE` на `BG` (Refactoring UI, «Use fewer borders»)
            egui::Frame::new()
                .fill(SURFACE)
                .corner_radius(radius(R_LG))
                .inner_margin(egui::Margin::same(S4 as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui)
                })
                .response
                .rect
        };
        // картки стоять одна під одною; після обміну плавно з'їжджають на нові місця за 0,25 с
        let top = ui.cursor().min;
        let w = ui.available_width();
        let hid = |n: &str| Id::new(("side-card-h", n));
        let (he, hs): (f32, f32) =
            ui.data(|d| (d.get_temp(hid("e")).unwrap_or(0.0), d.get_temp(hid("s")).unwrap_or(0.0)));
        let first = self.v.prefs.scenes_first;
        // зсув карток («Ефекти», «Сцени») згори для порядку «сцени першими» чи ні
        let offs = |scenes_first: bool| if scenes_first { (hs + S4, 0.0) } else { (0.0, he + S4) };
        let (mut oe, mut os) = offs(first);
        if let Some(t0) = self.side_anim {
            let t = anim::progress(ui.ctx(), t0, 0.25);
            let e = 1.0 - (1.0 - t).powi(3);
            let (fe, fs) = offs(!first);
            (oe, os) = (fe + (oe - fe) * e, fs + (os - fs) * e);
            if t < 1.0 {
                ui.ctx().request_repaint();
            } else {
                self.side_anim = None;
            }
        }
        let place = |ui: &mut Ui, y: f32, add: &mut dyn FnMut(&mut Ui)| {
            let max = Rect::from_min_size(pos2(top.x, top.y + y), vec2(w, f32::INFINITY));
            ui.scope_builder(egui::UiBuilder::new().max_rect(max), |ui| card(ui, add)).inner
        };
        let re = place(ui, oe, &mut |ui| self.effects_block(ui));
        let rs = place(ui, os, &mut |ui| {
            self.scenes_block(ui);
        });
        // висота змінилася — наступний кадр одразу, щоб картки не налазили одна на одну
        if (re.height() - he).abs() > 0.5 || (rs.height() - hs).abs() > 0.5 {
            ui.ctx().request_repaint();
        }
        ui.data_mut(|d| {
            d.insert_temp(hid("e"), re.height());
            d.insert_temp(hid("s"), rs.height());
        });
        ui.allocate_rect(Rect::from_min_size(top, vec2(w, re.height() + rs.height() + S4)), Sense::hover());
        if first { rs } else { Rect::from_min_max(rs.min, pos2(rs.right(), rs.bottom() + 400.0)) }
    }

    /// Палітра поруч із колом: клік — колір на вибрані (або всі), Alt + утримання — спалах кольором.
    fn palette_grid(&mut self, ui: &mut Ui) {
        let colors = self.v.show.static_colors.clone();
        let h = self.v.hotkeys.clone();
        let (cell, gap) = (32.0, S2);
        let w = ui.available_width();
        let cols = (((w + gap) / (cell + gap)).floor() as usize).max(1);
        // остання клітинка — «+»: зберегти колір вибраного приладу
        let rows = (colors.len() + 1).div_ceil(cols);
        let (grid, _) = ui.allocate_exact_size(
            vec2(cols as f32 * (cell + gap) - gap, rows as f32 * (cell + gap) - gap),
            Sense::hover(),
        );
        // з клавіатури палітра — одна зупинка Tab: фокус на «поточному» кольорі, далі стрілками
        let (cur_id, go_id) = (Id::new("pal-cur"), Id::new("pal-go"));
        let n = colors.len();
        let cur = ui.data(|d| d.get_temp::<usize>(cur_id)).unwrap_or(0).min(n.saturating_sub(1));
        let go: Option<usize> = ui.data_mut(|d| d.remove_temp(go_id));
        let mut next = None;
        for (i, c) in colors.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(grid.left() + (i % cols) as f32 * (cell + gap), grid.top() + (i / cols) as f32 * (cell + gap)),
                vec2(cell, cell),
            );
            let key = short_key(&h, &format!("static{}", i + 1)).filter(|_| !self.v.prefs.hide_keys);
            let tip = match &key {
                Some(k) => format!("{} — {k}\nAlt + утримання — спалах цим кольором", c.name),
                None => format!("{}\nAlt + утримання — спалах цим кольором", c.name),
            };
            let sense = if i == cur { Sense::click() } else { Sense::CLICK };
            let resp = ui.interact(r, Id::new(("swatch", i)), sense).on_hover_text(tip);
            if go == Some(i) {
                resp.request_focus();
            }
            if resp.has_focus() {
                // стрілки — для палітри, а не для переходу egui до сусіднього елемента
                let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, filter));
                let step = |k: egui::Key| ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, k));
                let to = if step(egui::Key::ArrowRight) {
                    Some(i + 1)
                } else if step(egui::Key::ArrowLeft) {
                    i.checked_sub(1)
                } else if step(egui::Key::ArrowDown) {
                    Some(i + cols)
                } else if step(egui::Key::ArrowUp) {
                    i.checked_sub(cols)
                } else {
                    None
                };
                next = to.filter(|t| *t < n);
            }
            if resp.clicked() {
                ui.data_mut(|d| d.insert_temp(cur_id, i));
            }
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &c.name));
            let rr = if resp.is_pointer_button_down_on() { r.shrink(1.0) } else { r };
            paint_static_chip(ui, rr, c.hex, c.w.is_some_and(|w| w > 0), R_SM);
            ui.painter().rect_stroke(rr, radius(R_SM), Stroke::new(1.0_f32, rgba(0, 0, 0, 0.4)), StrokeKind::Inside);
            if let Some(k) = key {
                // гаряча клавіша кольору — посередині плашки: у куті цифра налазила на заокруглення
                ui.painter().text(rr.center(), Align2::CENTER_CENTER, k, font(FS_SM), readable_text(c.hex));
            }
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_stroke(
                    r.expand(1.0),
                    radius(R_SM),
                    Stroke::new(2.0_f32, if resp.has_focus() { ACCENT } else { TEXT }),
                    StrokeKind::Outside,
                );
            }
            if ui.input(|i| i.modifiers.alt) {
                if resp.is_pointer_button_down_on() {
                    self.flash_color(StaticSource::Index(i), FlashHold::Pointer);
                }
            } else if resp.clicked() {
                let ids = self.sel.clone();
                self.act(ui.ctx(), Act::StaticTo { index: i, ids });
            }
            if resp.secondary_clicked() {
                let m = self.static_menu(i);
                self.want_menu(m);
            }
        }
        // новий «поточний» колір стає фокусованим у наступному кадрі
        if let Some(t) = next {
            ui.data_mut(|d| {
                d.insert_temp(cur_id, t);
                d.insert_temp(go_id, t);
            });
            ui.ctx().request_repaint();
        }
        let i = colors.len();
        let r = Rect::from_min_size(
            pos2(grid.left() + (i % cols) as f32 * (cell + gap), grid.top() + (i / cols) as f32 * (cell + gap)),
            vec2(cell, cell),
        );
        let can = self.first_sel_color().is_some_and(|(c, w)| c != Rgb::BLACK || w > 0);
        let sense = if can { Sense::click() } else { Sense::hover() };
        let tip = if can {
            "Зберегти колір вибраного приладу в палітру"
        } else {
            "Виберіть прилад, щоб зберегти його колір"
        };
        let resp = ui.interact(r, Id::new("swatch-add"), sense).on_hover_text(tip);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, can, "Зберегти колір у палітру"));
        let a = if can { 1.0 } else { 0.45 };
        let hot = resp.hovered() && can;
        ui.painter().rect(
            r,
            radius(R_SM),
            if hot { LINE } else { RAISED }.gamma_multiply(a),
            Stroke::NONE,
            StrokeKind::Inside,
        );
        // щойно збережено — галочка, що трохи підстрибує
        let saved = anim::anim_bool(ui.ctx(), Id::new("swatch-saved"), self.flashing("colorSave"), 0.2);
        let (icon, fg, s) = if saved > 0.0 {
            ("check", OK, 0.6 + 0.4 * saved + 0.35 * (saved * std::f32::consts::PI).sin())
        } else {
            ("plus", TEXT.gamma_multiply(a), 1.0)
        };
        nitor_ui::icons::image(icon, 16.0, fg).paint_at(ui, Rect::from_center_size(r.center(), vec2(16.0, 16.0) * s));
        if self.flashing("colorSave") {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        if resp.clicked() {
            self.act(ui.ctx(), Act::SaveColor);
        }
        if can {}
    }

    fn static_grid(&mut self, ui: &mut Ui) {
        let colors = self.v.show.static_colors.clone();
        let w = ui.available_width();
        let gap = S2;
        // плитка не вужча за найдовше слово в назвах, щоб слова не рвалися посередині
        let word_w = colors
            .iter()
            .flat_map(|c| c.name.split_whitespace())
            .map(|word| widgets::text_width(ui, word, bold(FS_MD)))
            .fold(0.0_f32, f32::max);
        let min_w = (word_w + 2.0 * S1).max(92.0);
        let cols = (((w + gap) / (min_w + gap)).floor() as usize).max(1);
        let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
        let rows = colors.len().div_ceil(cols);
        let (area, _) = ui.allocate_exact_size(vec2(w, (rows as f32 * (48.0 + gap) - gap).max(0.0)), Sense::hover());
        for (i, c) in colors.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(area.left() + (i % cols) as f32 * (cw + gap), area.top() + (i / cols) as f32 * (48.0 + gap)),
                vec2(cw, 48.0),
            );
            let resp = ui
                .interact(r, Id::new(("static", i)), Sense::click())
                .on_hover_text(format!("{}\nAlt + утримання — спалах цим кольором", c.name));
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &c.name));
            let with_w = c.w.is_some_and(|w| w > 0);
            let rr = if resp.is_pointer_button_down_on() { r.shrink(1.0) } else { r };
            paint_static_chip(ui, rr, c.hex, with_w, R_MD);
            ui.painter().rect_stroke(rr, radius(R_MD), Stroke::new(1.0_f32, rgba(0, 0, 0, 0.4)), StrokeKind::Inside);
            if resp.has_focus() {
                ui.painter().rect_stroke(
                    r.expand(2.0),
                    radius(R_MD + 2),
                    Stroke::new(2.0_f32, ACCENT),
                    StrokeKind::Outside,
                );
            }
            let fg = readable_text(c.hex);
            if with_w {
                ui.painter().text(
                    rr.left_top() + vec2(6.0, 3.0),
                    Align2::LEFT_TOP,
                    "W",
                    font(FS_SM),
                    fg.gamma_multiply(0.75),
                );
            }
            // напівжирний не дрібніший за 14 px (Windows 11); довга назва переноситься на другий рядок
            let mut job = egui::text::LayoutJob::simple(c.name.clone(), bold(FS_MD), fg, r.width() - 2.0 * S1);
            job.wrap.max_rows = 2;
            job.halign = Align::Center;
            let g = ui.fonts(|f| f.layout_job(job));
            ui.painter().galley(pos2(rr.center().x, rr.bottom() - S1 - g.size().y), g, fg);
            if ui.input(|i| i.modifiers.alt) {
                // Alt + утримання — «Спалах» цим кольором
                if resp.is_pointer_button_down_on() {
                    self.flash_color(StaticSource::Index(i), FlashHold::Pointer);
                }
            } else if resp.clicked() {
                let ids = self.sel.clone();
                self.act(ui.ctx(), Act::StaticTo { index: i, ids });
            }
            if resp.secondary_clicked() {
                let m = self.static_menu(i);
                self.want_menu(m);
            }
        }
    }

    fn effects_block(&mut self, ui: &mut Ui) {
        let e = self.v.show.effect.clone();
        let state = if e.kind != EffectKind::None {
            format!("{}, {} прил.", e.kind.label(), e.ids.len())
        } else {
            String::new()
        };
        let on_top = !self.v.prefs.scenes_first;
        let edit = self.layout_edit;
        let mut swap = false;
        Self::panel_head(ui, "Ефекти", |ui| {
            swap = edit && Self::swap_button(ui, on_top);
            // ефект працює — мітка з назвою й кількістю приладів
            if !state.is_empty() {
                widgets::chip(ui, widgets::Tone::Info, &state);
            }
        });
        if swap {
            self.act(ui.ctx(), Act::SwapSide);
        }
        let w = ui.available_width();
        widgets::field_label(ui, "Ефект");
        let opts: Vec<(EffectKind, String)> =
            EffectKind::ALL.iter().skip(1).map(|k| (*k, k.label().to_string())).collect();
        widgets::select(ui, "effType", &mut self.eff.kind, &opts, w);
        ui.add_space(S3 - S2);
        let hz = speed_from_slider(self.eff.speed);
        let mut changed = false;
        // підпис і повзунок — щільно, рядок лише заввишки з повзунок
        let compact =
            |ui: &mut Ui, label: &str, id: &str, v: &mut f32, min: f32, tip: Option<String>, help: &str| -> bool {
                if help.is_empty() {
                    widgets::field_label(ui, label);
                } else {
                    widgets::field_label_help(ui, label, help);
                }
                ui.allocate_ui_with_layout(vec2(w, 20.0), Layout::left_to_right(Align::Center), |ui| {
                    let r = widgets::slider_ticked(ui, label, v, min, 100.0, ACCENT, w - 52.0 - S2);
                    let r = match tip {
                        Some(t) => r.on_hover_text(t),
                        None => r,
                    };
                    r.changed() | widgets::value_box(ui, Id::new(id), v, min, 100.0, Shown::Pct, 52.0)
                })
                .inner
            };
        // статичний колір не рухається — швидкість і розкид йому ні до чого
        let still = self.eff.kind == EffectKind::Static;
        if still {
            ui.label(widgets::muted(
                "Прилади світять своїм кольором із вкладки «Колір» (або палітрою). З «У такт музиці» яскравість спалахує на кожен удар.",
            ));
        } else {
            changed |= compact(ui, "Швидкість", "effSpeed", &mut self.eff.speed, 1.0, Some(format!("{hz:.2} Гц")), "");
            ui.add_space(S2);
            let spread = "Зсуває прилади один відносно одного: на нулі всі світять однаково, з більшим значенням колір біжить від приладу до приладу.";
            changed |= compact(ui, "Розкид фази", "effSpread", &mut self.eff.spread, 0.0, None, spread);
        }
        ui.add_space(S2);
        self.effect_preview(ui, w);
        ui.add_space(S2);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S1;
            ui.label(widgets::muted("Палітра"));
            widgets::help(
                ui,
                "Набір кольорів, з яких складається ефект. Без палітри ефект бере власний колір кожного приладу.",
            );
            ui.add_space(S1);
            let mut remove = None;
            for (i, c) in self.eff.colors.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                ui.painter().rect(
                    r,
                    radius(R_SM),
                    c32(*c),
                    Stroke::new(1.0_f32, rgba(0, 0, 0, 0.4)),
                    StrokeKind::Inside,
                );
                // прибирання у два кліки: перший позначає колір хрестиком, другий прибирає
                let armed_id = Id::new("palette-armed");
                let armed = ui.data(|d| d.get_temp::<usize>(armed_id)) == Some(i);
                let name = format!("Колір палітри {}", i + 1);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
                if resp.hovered() || armed {
                    ui.painter().rect_stroke(
                        r.expand(1.0),
                        radius(R_SM),
                        Stroke::new(2.0_f32, DANGER),
                        StrokeKind::Outside,
                    );
                }
                if armed {
                    ui.painter().rect_filled(r, radius(R_SM), alpha(INK, 0.6));
                    nitor_ui::icons::image("x", 14.0, WHITE)
                        .paint_at(ui, Rect::from_center_size(r.center(), vec2(14.0, 14.0)));
                }
                widgets::focus_ring(ui, &resp, r, R_SM);
                let focused = resp.has_focus();
                let tip = if armed {
                    "Клацніть ще раз, щоб прибрати"
                } else {
                    "Прибрати з палітри"
                };
                if resp.on_hover_text(tip).clicked() {
                    if armed {
                        remove = Some(i);
                        ui.data_mut(|d| d.remove::<usize>(armed_id));
                    } else {
                        ui.data_mut(|d| d.insert_temp(armed_id, i));
                    }
                } else if armed && !focused && !ui.rect_contains_pointer(r.expand(6.0)) {
                    ui.data_mut(|d| d.remove::<usize>(armed_id));
                }
            }
            if let Some(i) = remove {
                self.eff.colors.remove(i);
                changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_btn("plus").small().tip("Додати поточний колір у палітру").show(ui).clicked()
                {
                    self.act(ui.ctx(), Act::AddPaletteColor);
                }
            });
        });
        ui.add_space(S3 - S2);
        ui.horizontal(|ui| {
            changed |= widgets::switch(ui, &mut self.eff.by_seg, "По сегментах").changed();
            widgets::help(
                ui,
                "Для LED-барів: ефект біжить уздовж сегментів бару, ніби кожен сегмент — окремий прилад.",
            );
        });
        ui.add_space(S3 - S2);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S1;
            widgets::field_label(ui, "Порядок приладів");
            widgets::help(
                ui,
                "Послідовність, у якій ефект проходить по приладах: за адресами DMX або за їхнім місцем на плані сцени.",
            );
        });
        use nitor_core::effects::Order;
        let orders = [
            (Order::Ids, "За адресами".to_string()),
            (Order::Left, "Зліва направо (за планом)".to_string()),
            (Order::Center, "Від центру (за планом)".to_string()),
            (Order::Circle, "По колу (за планом)".to_string()),
        ];
        changed |= widgets::select(ui, "effOrder", &mut self.eff.order, &orders, ui.available_width());
        ui.add_space(S3 - S2);
        ui.horizontal(|ui| {
            changed |= widgets::switch(ui, &mut self.eff.beat, "У такт музиці").changed();
            widgets::help(
                ui,
                "Прив'язує ефект до музики: він крокує на кожен удар. Темп береться зі звуку комп'ютера, мікрофона, VirtualDJ або з тапу.",
            );
        });
        if self.eff.beat {
            if !still {
                ui.add_space(S3 - S2);
                changed |= widgets::switch(ui, &mut self.eff.beat_pulse, "Спалах яскравості на кожен удар").changed();
            }
            ui.add_space(S3 - S2);
            ui.horizontal(|ui| {
                match self.v.bpm {
                    None => {
                        ui.label(RichText::new("Темп: темп ще невідомий").size(FS_MD));
                    }
                    Some(b) => {
                        // число BPM прокручується, коли темп змінюється
                        ui.label(RichText::new("Темп:").size(FS_MD));
                        let num = format!("{b:.0}");
                        let nw = widgets::text_width(ui, "000", font(FS_MD));
                        let (r, _) = ui.allocate_exact_size(vec2(nw, FS_MD * 1.3), Sense::hover());
                        anim::rolling_text(ui, Id::new("bpm-roll"), r.right_center(), &num, font(FS_MD), TEXT);
                        ui.label(RichText::new("BPM").size(FS_MD));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let key = short_key(&self.v.hotkeys, "tap");
                    // кільце на кожен удар: видно, що програма тримає темп
                    let since = self.core.now() - self.v.beat_at;
                    // лише поки удари справді надходять (тап чи звук); тиша — кільце не блимає
                    let age = match self.v.bpm {
                        _ if self.v.beat_at <= 0.0 || !(0.0..2.5).contains(&since) => None,
                        Some(b) if b > 0.0 => Some(since.rem_euclid(60.0 / b) as f32),
                        _ => Some(since as f32),
                    };
                    // між ударами — проснутися до наступного (поки кільце видно, кадри просить воно саме)
                    if let (Some(a), Some(b)) = (age, self.v.bpm.filter(|b| *b > 0.0)) {
                        let wait = (60.0 / b as f32 - a).max(0.01);
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(wait));
                    }
                    if btn("Тап").small().key(key).ring(age).tip("Натискайте в такт музиці").show(ui).clicked()
                    {
                        let now = self.core.now();
                        self.send(Command::Beat(now));
                    }
                });
            });
            ui.add_space(S3 - S2);
            widgets::field_label(ui, "Джерело ударів");
            let mut src = self.v.audio;
            let opts =
                [(AudioSource::Loopback, "Комп'ютер"), (AudioSource::Mic, "Мікрофон"), (AudioSource::Off, "Лише тап")];
            if widgets::segmented(ui, Id::new("audio-seg"), &mut src, &opts, Some(w)) {
                self.send(Command::SetAudio(src));
            }
            let err = self.audio.as_ref().map(|a| a.error.lock().unwrap().clone()).unwrap_or_default();
            if !err.is_empty() {
                ui.label(widgets::muted(cap(&err)));
            }
            if self.v.bpm.is_some() {
                ui.label(widgets::muted("Швидкість ефекту береться з темпу"));
            }
        }
        ui.add_space(S3 - S2);
        // «Запустити» — на всю ширину, «Зупинити» — значком праворуч, щоб обидві вміщалися в картці
        ui.allocate_ui_with_layout(vec2(w, CONTROL_H), Layout::right_to_left(Align::Center), |ui| {
            if icon_btn("stop").key(short_key(&self.v.hotkeys, "effectStop")).tip("Зупинити ефект").show(ui).clicked()
            {
                self.send(Command::SetEffect(EffectPatch { kind: Some(EffectKind::None), ..Default::default() }));
            }
            let flash = self.flashing("effApply");
            let kind = if flash {
                Kind::Done
            } else if self.v.show.fixtures.is_empty() {
                Kind::Normal
            } else {
                Kind::Primary
            };
            let (icon, label) = if flash {
                ("check", "Запущено")
            } else if self.sel_fixtures().is_empty() {
                // без вибору ефект іде на всі прилади (Act::RunEffectSelected) — підпис каже саме це
                ("play", "Запустити на всіх")
            } else {
                ("play", "Запустити на вибраних")
            };
            if btn(label).icon(icon).kind(kind).full_width().show(ui).clicked() {
                self.act(ui.ctx(), Act::RunEffectSelected);
            }
        });
        if changed {
            self.live_effect_update();
        }
    }

    // --------------------------------------------------------------- монітор --
    fn monitor_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let inner = rect.shrink2(vec2(S5, S3));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner).id_salt("monitor"), |ui| {
            let frames = self.v.output.frames;
            let (r, resp) = ui.allocate_exact_size(vec2(inner.width(), 22.0), Sense::click());
            let open = self.monitor_open;
            resp.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, "DMX-монітор")
            });
            widgets::focus_ring(ui, &resp, r, R_SM);
            // трикутник розкриття малюємо самі: у шрифтах Windows може не бути гліфа «▸»
            let c = pos2(r.left() + 5.0, r.center().y);
            let tri = if self.monitor_open {
                vec![c + vec2(-4.5, -2.5), c + vec2(4.5, -2.5), c + vec2(0.0, 3.0)]
            } else {
                vec![c + vec2(-2.5, -4.5), c + vec2(3.0, 0.0), c + vec2(-2.5, 4.5)]
            };
            ui.painter().add(egui::Shape::convex_polygon(tri, TEXT, Stroke::NONE));
            ui.painter().text(
                pos2(r.left() + 16.0, r.center().y),
                Align2::LEFT_CENTER,
                "DMX-монітор",
                bold(FS_MD),
                TEXT,
            );
            if open {
                let tw = 16.0 + widgets::text_width(ui, "DMX-монітор", bold(FS_MD));
                ui.painter().text(
                    pos2(r.left() + tw + S2, r.center().y),
                    Align2::LEFT_CENTER,
                    format!("Відправлено кадрів: {frames}"),
                    font(FS_SM),
                    MUTED,
                );
            }
            if resp.clicked() {
                self.monitor_open = !self.monitor_open;
            }
            if !self.monitor_open {
                return;
            }
            ui.add_space(S3 - S2);
            egui::ScrollArea::vertical().id_salt("monitor-scroll").auto_shrink([false, false]).show(ui, |ui| {
                let w = ui.available_width();
                let gap = 2.0;
                let cols = (((w + gap) / (40.0 + gap)).floor() as usize).max(1);
                let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
                let ch = 30.0;
                let rows = 512usize.div_ceil(cols);
                let (area, _) = ui.allocate_exact_size(vec2(w, rows as f32 * (ch + gap)), Sense::hover());
                let p = ui.painter();
                let clip = ui.clip_rect();
                for (i, &v) in self.v.dmx.iter().enumerate() {
                    let r = Rect::from_min_size(
                        pos2(area.left() + (i % cols) as f32 * (cw + gap), area.top() + (i / cols) as f32 * (ch + gap)),
                        vec2(cw, ch),
                    );
                    if !clip.intersects(r) {
                        continue;
                    }
                    p.rect_filled(r, egui::CornerRadius::same(3), RAISED);
                    let fill_h = v as f32 / 255.0 * r.height();
                    p.rect_filled(
                        Rect::from_min_max(pos2(r.left(), r.bottom() - fill_h), r.max),
                        egui::CornerRadius::same(3),
                        alpha(ACCENT, 0.35),
                    );
                    p.text(
                        pos2(r.center().x, r.top() + 2.0),
                        Align2::CENTER_TOP,
                        (i + 1).to_string(),
                        font(FS_SM),
                        MUTED,
                    );
                    p.text(
                        pos2(r.center().x, r.bottom() - 2.0),
                        Align2::CENTER_BOTTOM,
                        v.to_string(),
                        font(FS_SM),
                        TEXT,
                    );
                }
            });
        });
    }

    // ---------------------------------------------------------------- сповіщення --
    /// Повідомлення внизу по центру: нове виїжджає знизу, старіші піднімаються вище, кожне гасне наприкінці.
    pub fn show_toast(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now();
        self.toasts.retain(|t| now < t.until);
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.screen_rect();
        let mut bottom = screen.bottom() - S4;
        let mut moving = false;
        let (mut hold, mut close) = (vec![], vec![]);
        let mut undo_seq = None;
        let (last_step, undo_key, operator) = (self.v.undo, short_key(&self.v.hotkeys, "undo"), self.v.operator);
        let pointer = ctx.pointer_hover_pos();
        for t in self.toasts.iter().rev() {
            let id = Id::new(("toast", t.seq));
            let age = now.duration_since(t.born).as_secs_f32();
            let left = t.until.duration_since(now).as_secs_f32();
            // зі «Зменшити рух» повідомлення не виїжджає й не з'їжджає, лише проявляється
            let still = anim::reduced_motion();
            let k = anim::ease_out(age / 0.2);
            let fade = (left / 0.3).min(1.0) * k;
            moving |= age < 0.2 || left < 0.3;
            let y =
                if still { bottom } else { ctx.animate_value_with_time(id.with("y"), bottom, 0.18) + 16.0 * (1.0 - k) };
            let h = egui::Area::new(id)
                .order(egui::Order::Tooltip)
                .pivot(Align2::CENTER_BOTTOM)
                .fixed_pos(pos2(screen.center().x, y))
                .show(ctx, |ui| {
                    ui.multiply_opacity(fade);
                    egui::Frame::new()
                        .fill(if t.info { RAISED } else { TOAST_ERR_BG })
                        .stroke(Stroke::new(1.0_f32, if t.info { LINE_STRONG } else { DANGER }))
                        .corner_radius(radius(R_MD))
                        .inner_margin(egui::Margin::symmetric(S4 as i8, S2 as i8))
                        .show(ui, |ui| {
                            ui.set_max_width(screen.width() * 0.9);
                            ui.horizontal(|ui| {
                                let l = ui.label(RichText::new(&t.text).size(FS_MD));
                                // диктор зачитує повідомлення, щойно воно з'явилось
                                ui.ctx().accesskit_node_builder(l.id, |n| n.set_live(egui::accesskit::Live::Polite));
                                // «Повернути» — лише поки цей крок останній у списку скасування
                                if t.undo.is_some()
                                    && t.undo == last_step
                                    && !operator
                                    && btn("Повернути").small().key(undo_key.clone()).show(ui).clicked()
                                {
                                    undo_seq = Some(t.seq);
                                }
                                if !t.info && icon_btn("x").small().kind(Kind::Plain).tip("Закрити").show(ui).clicked()
                                {
                                    close.push(t.seq);
                                }
                            });
                        });
                })
                .response
                .rect;
            // під мишею повідомлення не зникає
            if pointer.is_some_and(|p| h.contains(p)) {
                hold.push(t.seq);
            }
            bottom -= h.height() + S2;
        }
        for t in self.toasts.iter_mut().filter(|t| hold.contains(&t.seq)) {
            t.until = t.until.max(now + std::time::Duration::from_millis(1500));
        }
        self.toasts.retain(|t| !close.contains(&t.seq) && Some(t.seq) != undo_seq);
        if undo_seq.is_some() {
            self.undo(false);
        }
        if moving {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}

/// Колір плашки програми LED-бару.
enum Swatch {
    Solid(Color32),
    Rainbow,
}

/// Найменша ширина клітинки сегмента: з проміжком 3 px центри стоять за 24 px один від одного,
/// тож кола 24 px не перетинаються (WCAG 2.5.8, виняток за відстанню). Висота клітинки — 26 px.
const SEG_MIN_W: f32 = 21.0;

/// На скільки стовпців сітки (ширина `cw`, проміжок `S2`) стає плитка приладу з `n` клітинками смуги
/// (`bar_cells`; 0 — не бар, один стовпець): LED-бар — щонайменше на два, навіть з однією клітинкою, а ширше, поки клітинки не стануть `SEG_MIN_W`. Висота плиток однакова.
/// Не більше `cols`: у вужчому стовпці клітинки тонші.
/// Центр `k`-ї з `n` плиток навколо екрана `r` (клітинки плану), за годинниковою стрілкою від лівого верхнього кута;
/// плитки відступають від екрана на дві клітинки (одна — під смугу кольорів). Без `sides` (вузька панель) — лише ряд над екраном і ряд під ним.
// shortcut: відстань між плитками — за звичайною плиткою `tile`, LED-панелі ширші й можуть налазити на сусідів
fn around(r: [i16; 4], tile: [i16; 2], k: usize, n: usize, sides: bool) -> [i16; 2] {
    let (cx, top, bottom) = (r[0] + r[2] / 2, r[1] - tile[1] / 2 - 2, r[1] + r[3] + tile[1] / 2 + 2);
    if !sides {
        let up = n.div_ceil(2);
        // нижній ряд іде справа наліво — далі за годинниковою стрілкою
        let (i, cnt, y) = if k < up { (k, up, top) } else { (n - 1 - k, n - up, bottom) };
        let step = tile[0] + 1;
        return [cx - (cnt as i16 * step - 1) / 2 + i as i16 * step + tile[0] / 2, y];
    }
    let (x0, y0) = (r[0] as f32 - tile[0] as f32 / 2.0 - 2.0, top as f32);
    let (w, h) = (r[2] as f32 + tile[0] as f32 + 4.0, (bottom - top) as f32);
    // за довжиною, щоб на довгих сторонах стояло більше приладів, ніж на коротких
    let mut s = (k as f32 + 0.5) / n as f32 * 2.0 * (w + h);
    let p = if s < w {
        [x0 + s, y0]
    } else if (s -= w, s < h).1 {
        [x0 + w, y0 + s]
    } else if (s -= h, s < w).1 {
        [x0 + w - s, y0 + h]
    } else {
        [x0, y0 + h - (s - w)]
    };
    [p[0].round() as i16, p[1].round() as i16]
}

/// Символічний екран: темне тло, усередині по краю — заокруглена смуга кольорів картинки (`frame`),
/// посередині — назва монітора.
pub fn paint_screen(p: &egui::Painter, rect: Rect, frame: Option<&nitor_core::screen::Frame>, name: &str) {
    use nitor_core::screen::sample_at;
    p.rect(rect, radius(R_LG), INK, Stroke::new(1.0_f32, LINE_STRONG), StrokeKind::Inside);
    // середня лінія смуги — заокруглений прямокутник усередині екрана
    let band = S2;
    let line = rect.shrink(S1 + band / 2.0);
    let rad = (R_LG as f32 - S1 - band / 2.0).max(band / 2.0);
    let mut pts: Vec<(Pos2, egui::Vec2)> = vec![];
    let step = 4.0;
    let corners = [
        (pos2(line.right() - rad, line.top() + rad), -90.0_f32),
        (pos2(line.right() - rad, line.bottom() - rad), 0.0),
        (pos2(line.left() + rad, line.bottom() - rad), 90.0),
        (pos2(line.left() + rad, line.top() + rad), 180.0),
    ];
    for (k, (c, a0)) in corners.iter().enumerate() {
        // пряма сторона до кута, потім дуга кута
        let prev = corners[(k + 3) % 4];
        let n0 = vec2(a0.to_radians().cos(), a0.to_radians().sin());
        let from = prev.0 + n0 * rad;
        let to = *c + n0 * rad;
        let len = (to - from).length();
        let n = (len / step).ceil().max(1.0) as usize;
        pts.extend((0..n).map(|i| (from + (to - from) * (i as f32 / n as f32), n0)));
        for i in 0..6 {
            let a = (a0 + 90.0 * i as f32 / 6.0).to_radians();
            let nv = vec2(a.cos(), a.sin());
            pts.push((*c + nv * rad, nv));
        }
    }
    let mut mesh = egui::Mesh::default();
    for (c, nv) in &pts {
        let col = match frame {
            Some(f) => {
                let uv = [((c.x - rect.left()) / rect.width()) as f64, ((c.y - rect.top()) / rect.height()) as f64];
                let v = sample_at(f, uv);
                Color32::from_rgb(v[0] as u8, v[1] as u8, v[2] as u8)
            }
            None => LINE,
        };
        mesh.colored_vertex(*c + *nv * (band / 2.0), col);
        mesh.colored_vertex(*c - *nv * (band / 2.0), col);
    }
    let n = pts.len() as u32;
    for i in 0..n {
        let j = (i + 1) % n;
        mesh.add_triangle(2 * i, 2 * i + 1, 2 * j);
        mesh.add_triangle(2 * i + 1, 2 * j + 1, 2 * j);
    }
    p.add(egui::Shape::mesh(mesh));
    if !name.is_empty() {
        p.text(rect.center(), Align2::CENTER_CENTER, name, font(FS_SM), MUTED);
    }
}

fn seg_span(n: usize, cw: f32, cols: usize) -> usize {
    if n == 0 {
        return 1;
    }
    // клітинки з проміжками 3 px, рамка бару 3 px з боків, поля плитки S2 з боків
    let need = n as f32 * (SEG_MIN_W + 3.0) - 3.0 + 6.0 + 2.0 * S2;
    let span = ((need + S2) / (cw + S2)).ceil() as usize;
    span.max(2).min(cols)
}

fn program_swatch(p: &nitor_core::fixtures::Program) -> Option<Swatch> {
    let table: [(&str, Color32); 7] = [
        ("Червоний", Color32::from_rgb(0xff, 0x20, 0x20)),
        ("Зелений", Color32::from_rgb(0x20, 0xe0, 0x40)),
        ("Синій", Color32::from_rgb(0x20, 0x50, 0xff)),
        ("Жовтий", Color32::from_rgb(0xff, 0xc8, 0x00)),
        ("Фіолетовий", Color32::from_rgb(0xa0, 0x20, 0xff)),
        ("Блакитний", Color32::from_rgb(0x00, 0xd0, 0xff)),
        ("Білий", Color32::WHITE),
    ];
    if let Some([r, g, b]) = p.rgb {
        return Some(Swatch::Solid(Color32::from_rgb(r, g, b)));
    }
    if p.name.starts_with("Круговий") {
        return Some(Swatch::Rainbow);
    }
    table.iter().find(|(k, _)| p.name.starts_with(k)).map(|(_, c)| Swatch::Solid(*c))
}

fn paint_swatch(p: &egui::Painter, r: Rect, sw: Swatch, gradient: bool) {
    let c = r.center();
    match sw {
        Swatch::Rainbow => {
            let cols = [
                Color32::from_rgb(0xff, 0x22, 0x22),
                Color32::from_rgb(0xff, 0xcc, 0x00),
                Color32::from_rgb(0x22, 0xee, 0x44),
                Color32::from_rgb(0x22, 0x55, 0xff),
                Color32::from_rgb(0xaa, 0x22, 0xff),
            ];
            for (i, col) in cols.iter().enumerate() {
                let a0 = i as f32 / 5.0 * std::f32::consts::TAU;
                let a1 = (i + 1) as f32 / 5.0 * std::f32::consts::TAU;
                let pts: Vec<Pos2> = std::iter::once(c)
                    .chain((0..=6).map(|k| {
                        let a = a0 + (a1 - a0) * k as f32 / 6.0;
                        c + vec2(a.sin(), -a.cos()) * 6.0
                    }))
                    .collect();
                p.add(egui::Shape::convex_polygon(pts, *col, Stroke::NONE));
            }
        }
        Swatch::Solid(col) if gradient => {
            // linear-gradient(90deg, #000, колір)
            let mut mesh = egui::Mesh::default();
            let n = 12;
            for k in 0..=n {
                let a = std::f32::consts::PI * (k as f32 / n as f32) - std::f32::consts::FRAC_PI_2;
                let top = c + vec2(a.sin() * 6.0, -a.cos() * 6.0);
                let bot = c + vec2(a.sin() * 6.0, a.cos() * 6.0);
                let t = (top.x - r.left()) / r.width();
                let shade = Color32::from_rgb(
                    (col.r() as f32 * t) as u8,
                    (col.g() as f32 * t) as u8,
                    (col.b() as f32 * t) as u8,
                );
                mesh.colored_vertex(top, shade);
                mesh.colored_vertex(bot, shade);
                if k > 0 {
                    let i = (k * 2) as u32;
                    mesh.add_triangle(i - 2, i - 1, i);
                    mesh.add_triangle(i - 1, i, i + 1);
                }
            }
            p.add(egui::Shape::mesh(mesh));
        }
        Swatch::Solid(col) => {
            p.circle_filled(c, 6.0, col);
        }
    }
    p.circle_stroke(c, 6.0, Stroke::new(1.0_f32, rgba(255, 255, 255, 0.4)));
}

/// Значення числа з плаваючою крапкою для підказки.
fn scene_tip(name: &str) -> String {
    format!("{name}\nAlt + утримання — спалах цією сценою")
}

/// Alt затиснуто під час взаємодії з кнопкою.
fn ui_alt(r: &egui::Response) -> bool {
    r.ctx.input(|i| i.modifiers.alt)
}

/// Кнопка панелі вікна (як «Згорнути» в інсталяторі): значок малюється сам. `true` — натиснуто.
/// Кнопка вікна Windows. Як у стандартних вікнах, у неї влучає миша, уперта у верхній край екрана
/// (а в «Закрити» — і в правий): ціль сягає країв вікна, а сама кнопка стоїть в одну лінію з рештою заголовка.
fn window_button(ui: &mut Ui, tip: &str, close: bool, paint: impl FnOnce(&Ui, Pos2, bool)) -> bool {
    let screen = ui.ctx().screen_rect();
    let (slot, _) = ui.allocate_exact_size(vec2(CONTROL_H + S1, ui.available_height()), Sense::hover());
    // кнопка — посередині панелі, як інші; натискається й угорі аж до краю екрана
    let r = Rect::from_center_size(slot.center(), vec2(CONTROL_H, CONTROL_H));
    let mut hit = Rect::from_x_y_ranges(slot.x_range(), screen.top()..=r.bottom());
    if close {
        hit.max.x = screen.right();
    }
    let resp = ui.interact(hit, Id::new(("window-btn", close, tip == "Згорнути")), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, radius(R_MD), if close { DANGER_STRONG } else { RAISED });
    }
    if resp.has_focus() {
        p.rect_stroke(r.expand(2.0), radius(R_MD + 2), Stroke::new(2.0_f32, ACCENT), StrokeKind::Outside);
    }
    paint(ui, r.center(), resp.hovered());
    resp.on_hover_text(tip).clicked()
}

/// Стовпці головного вікна: ідентифікатор, стандартна частка ширини, найменша ширина
/// (менше — вміст обрізався б) і назва для редагування вигляду.
const COLS: [(&str, f32, f32, &str); 3] =
    [("fixtures", 1.0, 410.0, "Прилади"), ("color", 1.35, 360.0, "Колір"), ("side", 1.0, 350.0, "Ефекти й сцени")];

/// Стандартна ширина «Кольору» не більша за цю: ширше коло й палітра лише розтягують порожнечу.
const COLOR_W_MAX: f32 = 500.0;

/// Скільки секунд тримати мишу на кнопці заголовка, щоб розгорнулася назва.
const OPEN_DELAY: f64 = 0.35;

/// На скільки клітинок плану кнопка зсуває вибрані прилади (як стрілка з Shift).
const PLAN_STEP: i16 = 4;

/// На скільки кнопка зсуває межу стовпців.
const COL_STEP: f32 = 40.0;

fn col_min(id: &str) -> f32 {
    COLS.iter().find(|c| c.0 == id).map_or(0.0, |c| c.2)
}

/// Порядок стовпців з налаштувань: невідомі й повтори відкидаються, пропущені — дописуються в кінець.
fn col_order(saved: &[String]) -> [&'static str; 3] {
    let mut out: Vec<&'static str> = vec![];
    for id in saved.iter().filter_map(|s| COLS.iter().find(|c| c.0 == s).map(|c| c.0)).chain(COLS.map(|c| c.0)) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    [out[0], out[1], out[2]]
}

/// Ширина стовпців у заданому порядку: збережена або стандартна частка, не менша за найменшу.
/// Зайве місце дістається останньому стовпцю; якщо не вміщається — стискаються з кінця.
fn col_widths(order: &[&str; 3], saved: &std::collections::BTreeMap<String, f32>, total: f32) -> [f32; 3] {
    let shares: f32 = COLS.iter().map(|c| c.1).sum();
    let color = (total * COLS[1].1 / shares).min(COLOR_W_MAX);
    let side = total * COLS[2].1 / shares;
    let mut w = order.map(|id| {
        let c = COLS.iter().find(|c| c.0 == id).copied().unwrap_or(COLS[0]);
        // що «Колір» не забрав — дістається «Приладам»; «Ефекти й сцени» — своєї частки
        let def = match id {
            "color" => color,
            "side" => side,
            _ => total - color - side,
        };
        saved.get(id).copied().unwrap_or(def).max(c.2)
    });
    w[2] = (total - w[0] - w[1]).max(col_min(order[2]));
    let mut over = w.iter().sum::<f32>() - total;
    for i in (0..3).rev() {
        let cut = over.min(w[i] - col_min(order[i])).max(0.0);
        w[i] -= cut;
        over -= cut;
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_go_around_the_screen() {
        let r = [12, 12, 32, 18];
        // широка панель: верх, правий бік, низ, лівий бік — і жодна плитка не на екрані
        let p: Vec<_> = (0..4).map(|k| around(r, [10, 10], k, 4, true)).collect();
        assert!(p[0][1] < 12 && p[1][0] > 44 && p[2][1] > 30 && p[3][0] < 12, "{p:?}");
        // вузька: два ряди, плитки в ряду не налазять одна на одну, нижній — справа наліво
        let q: Vec<_> = (0..4).map(|k| around(r, [10, 10], k, 4, false)).collect();
        assert!(q[0][1] == q[1][1] && q[1][0] - q[0][0] >= 10 && q[0][1] < 12, "{q:?}");
        assert!(q[2][1] > 30 && q[2][0] > q[3][0], "{q:?}");
    }

    #[test]
    fn toasts_stay_long_enough_to_read() {
        use crate::app::toast_time;
        use std::time::Duration;
        assert_eq!(toast_time("Адресу скопійовано", true), Duration::from_millis(3500));
        // 25 слів — близько 9 с
        let long = "слово ".repeat(25);
        assert_eq!(toast_time(&long, true), Duration::from_millis(9000));
        // помилка — удвічі довше, але теж зникає сама
        assert_eq!(toast_time("Порт зайнятий", false), Duration::from_millis(7000));
    }

    #[test]
    fn led_segments_are_wide_enough() {
        // стовпець сітки ~108 px: 8 сегментів — на два стовпці, 12 — на три, 24 — на шість
        let cw = 108.0;
        // 0 — не бар; бар з однією клітинкою (WASH 243 у H001) — теж на два стовпці
        for (n, span) in [(0, 1), (1, 2), (2, 2), (8, 2), (12, 3), (24, 6)] {
            assert_eq!(seg_span(n, cw, 10), span, "{n} сегментів");
            if n > 0 {
                let inner = cw * span as f32 + S2 * (span as f32 - 1.0) - 2.0 * S2 - 6.0;
                let cell = (inner - 3.0 * (n as f32 - 1.0)) / n as f32;
                assert!(cell >= SEG_MIN_W, "{n} сегментів: {cell} px");
            }
        }
        // вузький стовпець: не ширше за сітку
        assert_eq!(seg_span(24, cw, 4), 4);
        assert_eq!(seg_span(8, cw, 1), 1);
    }

    #[test]
    fn columns_fit_window() {
        let none = Default::default();
        assert_eq!(col_order(&["side".into(), "x".into(), "side".into()]), ["side", "fixtures", "color"]);
        let w = col_widths(&col_order(&[]), &none, 1340.0);
        assert!((w.iter().sum::<f32>() - 1340.0).abs() < 0.01 && (w[0] - 440.0).abs() < 0.01, "{w:?}");
        // збережена ширина, що не вміщається, стискається, але не менше за найменшу
        let big: std::collections::BTreeMap<String, f32> = [("fixtures".into(), 900.0)].into();
        let w = col_widths(&col_order(&[]), &big, 1200.0);
        assert!((w[0] - 490.0).abs() < 0.01 && w[1] == 360.0 && w[2] == 350.0, "{w:?}");
        // на широкому екрані «Колір» не розтягується
        let w = col_widths(&col_order(&[]), &none, 1920.0);
        assert!(w[1] == COLOR_W_MAX && (w[2] - 1920.0 / 3.35).abs() < 0.01, "{w:?}");
    }
}
