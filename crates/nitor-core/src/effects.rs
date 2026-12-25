//! Динамічні ефекти. Кожен ефект — чиста функція часу та позиції приладу в групі.

use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

use crate::Rgb;
use crate::color::hsv_to_rgb;
use crate::fixtures::Color;
use crate::rng::Rng;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EffectKind {
    #[default]
    None,
    Rainbow,
    Fade,
    Chase,
    Pulse,
    Strobe,
    Random,
    Fire,
    /// Власний колір приладу (або палітра по приладах); у такт музиці — спалах яскравості на кожен удар.
    Static,
}

impl EffectKind {
    pub const ALL: [EffectKind; 9] = [
        EffectKind::None,
        EffectKind::Rainbow,
        EffectKind::Fade,
        EffectKind::Chase,
        EffectKind::Pulse,
        EffectKind::Strobe,
        EffectKind::Random,
        EffectKind::Fire,
        EffectKind::Static,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EffectKind::None => "Без ефекту",
            EffectKind::Rainbow => "Веселка",
            EffectKind::Fade => "Плавна зміна кольорів",
            EffectKind::Chase => "Біжучий вогонь",
            EffectKind::Pulse => "Пульсація",
            EffectKind::Strobe => "Стробоскоп",
            EffectKind::Random => "Випадкові кольори",
            EffectKind::Fire => "Вогонь",
            EffectKind::Static => "Статичний колір",
        }
    }
}

pub const SPEED_MIN: f64 = 0.01;
pub const SPEED_MAX: f64 = 20.0;
pub const PALETTE_MAX: usize = 16;

fn default_speed() -> f64 {
    0.5
}
fn default_spread() -> f64 {
    1.0
}
fn yes() -> bool {
    true
}

/// Ефект: тип, прилади, швидкість (циклів/с), розкид фази 0..1, палітра, «по сегментах».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    #[serde(rename = "type", default)]
    pub kind: EffectKind,
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default = "default_spread")]
    pub spread: f64,
    /// Порожньо — власний колір приладу.
    #[serde(default)]
    pub colors: Vec<Rgb>,
    #[serde(default = "yes")]
    pub by_segment: bool,
    /// У такт музиці: швидкість і крок — від темпу.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beat: bool,
    /// Спалах яскравості на кожен удар (лише з `beat`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beat_pulse: bool,
    /// Порядок приладів у ефекті (розкид фази, «біжучий вогонь»).
    #[serde(default, skip_serializing_if = "Order::is_ids")]
    pub order: Order,
}

/// Порядок приладів у ефекті: як вибрано (за адресами) чи за місцем на плані сцени.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Ids,
    /// Зліва направо.
    Left,
    /// Від центру до країв.
    Center,
    /// По колу за годинниковою стрілкою, починаючи згори.
    Circle,
}

impl Order {
    fn is_ids(&self) -> bool {
        *self == Order::Ids
    }

    /// Ключ сортування точки плану (x, y) відносно центру (cx, cy).
    pub fn key(self, x: f64, y: f64, cx: f64, cy: f64) -> (f64, f64) {
        match self {
            Order::Ids => (0.0, 0.0),
            Order::Left => (x, y),
            Order::Center => ((x - cx).abs(), y),
            Order::Circle => ((x - cx).atan2(cy - y).rem_euclid(std::f64::consts::TAU), 0.0),
        }
    }
}

impl Default for Effect {
    fn default() -> Self {
        Effect {
            kind: EffectKind::None,
            ids: vec![],
            speed: 0.5,
            spread: 1.0,
            colors: vec![],
            by_segment: true,
            beat: false,
            beat_pulse: false,
            order: Order::Ids,
        }
    }
}

impl Effect {
    /// Обмежує значення допустимими межами (ефект із файлу іншого комп'ютера тощо).
    pub fn clamped(mut self) -> Effect {
        let num = |v: f64, d: f64, lo: f64, hi: f64| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.speed = num(self.speed, 0.5, SPEED_MIN, SPEED_MAX);
        self.spread = num(self.spread, 1.0, 0.0, 1.0);
        self.colors.truncate(PALETTE_MAX);
        // список проходять щокадру й копіюють зі станом, тож повтори з чужого файлу підвісили б світло
        self.ids = self.ids.into_iter().collect::<IndexSet<_>>().into_iter().collect();
        self
    }
}

impl EffectKind {
    /// Циклів ефекту на удар у режимі «у такт музиці»: крокові ефекти — на кожен удар, плавні — на такт.
    pub fn cycles_per_beat(self) -> f64 {
        match self {
            EffectKind::Pulse | EffectKind::Strobe | EffectKind::Random | EffectKind::Static => 1.0,
            _ => 0.25,
        }
    }
}

/// Яскравість пульсації на удар: спалах на ударі, далі згасання до 35 %.
pub fn beat_pulse(beats: f64) -> f64 {
    0.35 + 0.65 * (1.0 - beats.rem_euclid(1.0)).powi(2)
}

fn rgbc(c: Rgb) -> Color {
    Color::rgb(c.0 as f64, c.1 as f64, c.2 as f64)
}

fn lerp(c1: Rgb, c2: Rgb, t: f64) -> Color {
    let l = |a: u8, b: u8| a as f64 + (b as f64 - a as f64) * t;
    Color::rgb(l(c1.0, c2.0), l(c1.1, c2.1), l(c1.2, c2.2))
}

/// Залишок зі знаком дільника (завжди невід'ємний для b > 0).
fn floor_mod(a: f64, b: f64) -> f64 {
    a.rem_euclid(b)
}

/// Колір «пікселя» з номером `index` (0..count-1) у момент `t` (секунди від початку ефекту).
/// `unfold` 0..1 — наскільки пікселі вже розійшлися: 0 — усі одного кольору. `base` — власний колір приладу.
pub fn effect_color(effect: &Effect, index: usize, count: usize, t: f64, unfold: f64, base: Color) -> Color {
    let speed = effect.speed;
    let spread = effect.spread * unfold;
    let palette = &effect.colors;
    let count = count.max(1);
    let (fi, fc) = (index as f64, count as f64);
    let offset = fi / fc * spread;
    let phase = t * speed + offset;

    match effect.kind {
        EffectKind::None => base,
        EffectKind::Static => {
            if palette.is_empty() {
                base
            } else {
                rgbc(palette[index % palette.len()])
            }
        }
        EffectKind::Rainbow => {
            let (r, g, b) = hsv_to_rgb(floor_mod(phase, 1.0), 1.0, 1.0);
            Color::rgb(r * 255.0, g * 255.0, b * 255.0)
        }
        EffectKind::Fade => {
            let default = [Rgb(255, 0, 0), Rgb(0, 255, 0), Rgb(0, 0, 255)];
            let pal: &[Rgb] = if palette.is_empty() { &default } else { palette };
            let pos = floor_mod(phase, 1.0) * pal.len() as f64;
            let i = (pos.trunc() as usize) % pal.len();
            let frac = pos - pos.trunc();
            let frac = 0.5 - 0.5 * (std::f64::consts::PI * frac).cos(); // м'які переходи
            lerp(pal[i], pal[(i + 1) % pal.len()], frac)
        }
        EffectKind::Chase => {
            // «голова» пробігає по приладах, позаду — згасаючий хвіст
            let head = floor_mod(t * speed * fc, fc);
            let dist = floor_mod(head - fi, fc);
            let k = (1.0 - dist / (fc * 0.35 * spread + 0.6).max(1.0)).max(0.0);
            let src =
                if palette.is_empty() { base } else { rgbc(palette[((t * speed).trunc() as usize) % palette.len()]) };
            src.scaled(k)
        }
        EffectKind::Pulse => {
            let k = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * phase).cos();
            let src = if palette.is_empty() { base } else { rgbc(palette[(phase.trunc() as usize) % palette.len()]) };
            src.scaled(k)
        }
        EffectKind::Strobe => {
            let on = floor_mod(phase, 1.0) < 0.2;
            let src =
                if palette.is_empty() { base } else { rgbc(palette[((t * speed).trunc() as usize) % palette.len()]) };
            if on { src } else { src.scaled(0.0) }
        }
        EffectKind::Random => {
            let step = (t * speed + offset).trunc() as u64;
            // поки ефект не розійшовся — один випадковий колір на всіх
            let seed_index = if unfold < 1.0 { 0 } else { index as u64 };
            let mut rng = Rng::new(step * 7919 + seed_index * 104729);
            if palette.is_empty() {
                let (r, g, b) = hsv_to_rgb(rng.random(), 1.0, 1.0);
                Color::rgb(r * 255.0, g * 255.0, b * 255.0)
            } else {
                rgbc(*rng.choice(palette))
            }
        }
        EffectKind::Fire => {
            let fi = fi * unfold;
            let n = ((t * speed * 7.3 + fi * 1.7).sin()
                + (t * speed * 13.1 + fi * 3.1).sin()
                + (t * speed * 23.7 + fi * 0.7).sin())
                / 3.0;
            let k = 0.65 + 0.35 * n;
            Color::rgb(255.0 * k, (70.0 + 60.0 * n) * k, 0.0)
        }
    }
}
