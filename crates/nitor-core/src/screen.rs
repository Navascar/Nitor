//! «Колір з екрана»: прилади світять кольорами країв картинки на моніторі, як фонове підсвічування телевізора.
//! Кадр приходить зменшеним (`Frame`, кілька десятків пікселів у ширину) — тут лише рахуємо кольори зон.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Розмір зменшеного кадру, який готує захоплення екрана.
pub const FRAME_W: usize = 48;
pub const FRAME_H: usize = 27;

/// Зменшений кадр екрана: пікселі sRGB рядок за рядком.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

/// Звідки прилад бере колір: смуга вздовж краю екрана чи вся картинка.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Zone {
    #[default]
    Whole,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// Середина екрана (половина ширини й висоти).
    Center,
    /// Прилад не підсвічує екран — світить як звичайно.
    Off,
}

impl Zone {
    pub const ALL: [Zone; 11] = [
        Zone::Whole,
        Zone::TopLeft,
        Zone::Top,
        Zone::TopRight,
        Zone::Left,
        Zone::Center,
        Zone::Right,
        Zone::BottomLeft,
        Zone::Bottom,
        Zone::BottomRight,
        Zone::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Zone::Whole => "Увесь екран",
            Zone::Left => "Ліворуч",
            Zone::Right => "Праворуч",
            Zone::Top => "Згори",
            Zone::Bottom => "Знизу",
            Zone::TopLeft => "Згори ліворуч",
            Zone::TopRight => "Згори праворуч",
            Zone::BottomLeft => "Знизу ліворуч",
            Zone::BottomRight => "Знизу праворуч",
            Zone::Center => "Середина",
            Zone::Off => "Не брати",
        }
    }
}

/// Як швидко світло встигає за картинкою.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pace {
    /// М'які переходи.
    Smooth,
    #[default]
    Normal,
    /// Майже без затримки.
    Fast,
}

impl Pace {
    /// Стала часу згладжування, секунди.
    pub fn tau(self) -> f64 {
        match self {
            Pace::Smooth => 0.6,
            Pace::Normal => 0.25,
            Pace::Fast => 0.06,
        }
    }
}

/// Налаштування «Кольору з екрана».
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenSync {
    pub on: bool,
    /// Номер монітора в списку Windows; `None` — основний.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<usize>,
    pub pace: Pace,
    /// Зона приладу за id; прилад без запису — «Увесь екран».
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub zones: IndexMap<String, Zone>,
}

impl ScreenSync {
    pub fn is_default(&self) -> bool {
        *self == ScreenSync::default()
    }

    pub fn zone(&self, id: &str) -> Zone {
        self.zones.get(id).copied().unwrap_or_default()
    }
}

fn to_lin(v: u8) -> f64 {
    let v = v as f64 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    255.0 * if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Межі картинки без чорних смуг кіно (рядки й стовпці, де все майже чорне): `(x0, x1, y0, y1)`, кінці не входять.
fn content(f: &Frame) -> Option<(usize, usize, usize, usize)> {
    let lit = |x: usize, y: usize| f.px[y * f.w + x].iter().any(|&c| c > 24);
    let rows: Vec<usize> = (0..f.h).filter(|&y| (0..f.w).any(|x| lit(x, y))).collect();
    let cols: Vec<usize> = (0..f.w).filter(|&x| (0..f.h).any(|y| lit(x, y))).collect();
    Some((*cols.first()?, cols.last()? + 1, *rows.first()?, rows.last()? + 1))
}

/// Колір сегмента `k` з `n` у зоні: смуга завглибшки чверть картинки, поділена вздовж краю
/// (ліворуч і праворуч — згори вниз, згори, знизу й увесь екран — зліва направо).
/// Усереднення в лінійному світлі; насичені яскраві пікселі важать більше, щоб сіре тло не «сірило» колір.
pub fn sample(f: &Frame, zone: Zone, k: usize, n: usize) -> [f64; 3] {
    if f.w * f.h != f.px.len() {
        return [0.0; 3];
    }
    let Some((x0, x1, y0, y1)) = content(f) else { return [0.0; 3] };
    let (cw, ch) = (x1 - x0, y1 - y0);
    let (dw, dh) = (cw.div_ceil(4), ch.div_ceil(4));
    let (n, k) = (n.max(1), k.min(n.max(1) - 1));
    let part = |a: usize, b: usize| (a + (b - a) * k / n, (a + (b - a) * (k + 1) / n).max(a + (b - a) * k / n + 1));
    let (xs, ys) = match zone {
        Zone::Left => ((x0, x0 + dw), part(y0, y1)),
        Zone::Right => ((x1 - dw, x1), part(y0, y1)),
        Zone::Top => (part(x0, x1), (y0, y0 + dh)),
        Zone::Bottom => (part(x0, x1), (y1 - dh, y1)),
        Zone::TopLeft => (part(x0, x0 + dw), (y0, y0 + dh)),
        Zone::TopRight => (part(x1 - dw, x1), (y0, y0 + dh)),
        Zone::BottomLeft => (part(x0, x0 + dw), (y1 - dh, y1)),
        Zone::BottomRight => (part(x1 - dw, x1), (y1 - dh, y1)),
        Zone::Center => (part(x0 + cw / 4, x1 - cw / 4), (y0 + ch / 4, y1 - ch / 4)),
        Zone::Whole | Zone::Off => (part(x0, x1), (y0, y1)),
    };
    let (mut sum, mut wsum) = ([0.0; 3], 0.0);
    for y in ys.0..ys.1.min(f.h) {
        for x in xs.0..xs.1.min(f.w) {
            let p = f.px[y * f.w + x];
            let (hi, lo) = (*p.iter().max().unwrap() as f64, *p.iter().min().unwrap() as f64);
            let sat = if hi > 0.0 { (hi - lo) / hi } else { 0.0 };
            let wt = 1.0 + 4.0 * sat * hi / 255.0;
            for c in 0..3 {
                sum[c] += to_lin(p[c]) * wt;
            }
            wsum += wt;
        }
    }
    if wsum == 0.0 {
        return [0.0; 3];
    }
    sum.map(|s| to_srgb(s / wsum))
}

/// Зменшує кадр RGBA (рядки по `pitch` байтів) до `FRAME_W`×`FRAME_H`: у клітинці — середнє 4×4 точок.
/// `None` — розміри не сходяться з буфером.
pub fn shrink(raw: &[u8], w: usize, h: usize, pitch: usize) -> Option<Frame> {
    if w == 0 || h == 0 || pitch < w * 4 || raw.len() < pitch * (h - 1) + w * 4 {
        return None;
    }
    let mut px = Vec::with_capacity(FRAME_W * FRAME_H);
    for cy in 0..FRAME_H {
        for cx in 0..FRAME_W {
            let mut sum = [0u32; 3];
            for sy in 0..4 {
                for sx in 0..4 {
                    // середини підклітинок: індекс завжди менший за ширину й висоту
                    let x = ((cx * 4 + sx) * 2 + 1) * w / (FRAME_W * 8);
                    let y = ((cy * 4 + sy) * 2 + 1) * h / (FRAME_H * 8);
                    let i = y * pitch + x * 4;
                    for c in 0..3 {
                        sum[c] += raw[i + c] as u32;
                    }
                }
            }
            px.push(sum.map(|v| (v / 16) as u8));
        }
    }
    Some(Frame { w: FRAME_W, h: FRAME_H, px })
}

/// Крок згладжування: наскільки наблизитися до нового кольору за `dt` секунд.
pub fn ease(pace: Pace, dt: f64) -> f64 {
    1.0 - (-dt.max(0.0) / pace.tau()).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Frame {
        Frame { w, h, px: (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect() }
    }

    fn near(a: [f64; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y as f64).abs() < 1.5)
    }

    #[test]
    fn zones_take_their_edge() {
        // ліва половина червона, права синя
        let f = frame(16, 9, |x, _| if x < 8 { [255, 0, 0] } else { [0, 0, 255] });
        assert!(near(sample(&f, Zone::Left, 0, 1), [255, 0, 0]));
        assert!(near(sample(&f, Zone::Right, 0, 1), [0, 0, 255]));
        // стрічка з двох сегментів уздовж верхнього краю: зліва червоне, справа синє
        assert!(near(sample(&f, Zone::Top, 0, 2), [255, 0, 0]));
        assert!(near(sample(&f, Zone::Top, 1, 2), [0, 0, 255]));
    }

    #[test]
    fn corners_and_center() {
        // чверті різних кольорів, біла середина
        let f = frame(16, 16, |x, y| match (x, y) {
            (4..12, 4..12) => [255, 255, 255],
            (0..8, 0..8) => [255, 0, 0],
            (8.., 0..8) => [0, 255, 0],
            (0..8, _) => [0, 0, 255],
            _ => [255, 255, 0],
        });
        assert!(near(sample(&f, Zone::TopLeft, 0, 1), [255, 0, 0]));
        assert!(near(sample(&f, Zone::TopRight, 0, 1), [0, 255, 0]));
        assert!(near(sample(&f, Zone::BottomLeft, 0, 1), [0, 0, 255]));
        assert!(near(sample(&f, Zone::BottomRight, 0, 1), [255, 255, 0]));
        assert!(near(sample(&f, Zone::Center, 0, 1), [255, 255, 255]));
        assert!(Zone::ALL.iter().all(|z| !z.label().is_empty()));
    }

    #[test]
    fn letterbox_and_black() {
        // чорні смуги згори й знизу не роблять верхню зону чорною
        let f = frame(16, 9, |_, y| if (2..7).contains(&y) { [0, 200, 0] } else { [0, 0, 0] });
        assert!(near(sample(&f, Zone::Top, 0, 1), [0, 200, 0]));
        assert_eq!(sample(&frame(4, 4, |_, _| [0, 0, 0]), Zone::Whole, 0, 1), [0.0; 3], "чорний екран — темно");
        assert_eq!(sample(&Frame { w: 4, h: 4, px: vec![] }, Zone::Whole, 0, 1), [0.0; 3], "зіпсований кадр");
    }

    #[test]
    fn color_beats_grey_background() {
        // невелика червона пляма на сірому: колір помітно червоніший за сірий
        let f = frame(10, 10, |x, y| if x < 3 && y < 3 { [255, 0, 0] } else { [128, 128, 128] });
        let c = sample(&f, Zone::Whole, 0, 1);
        assert!(c[0] > c[1] + 40.0, "{c:?}");
    }

    #[test]
    fn shrinks_rgba_with_padding() {
        // 100×60, рядок з 16 байтами вирівнювання; ліва половина червона, права синя
        let (w, h, pitch) = (100, 60, 416);
        let mut raw = vec![7u8; pitch * h];
        for y in 0..h {
            for x in 0..w {
                let c = if x < 50 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
                raw[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&c);
            }
        }
        let f = shrink(&raw, w, h, pitch).unwrap();
        assert_eq!((f.w, f.h, f.px.len()), (FRAME_W, FRAME_H, FRAME_W * FRAME_H));
        assert_eq!((f.px[0], f.px[FRAME_W - 1]), ([255, 0, 0], [0, 0, 255]));
        assert!(shrink(&raw[..100], w, h, pitch).is_none(), "короткий буфер");
        assert!(shrink(&raw, w, h, 10).is_none(), "рядок коротший за ширину");
        // крихітний екран: точки не виходять за межі
        assert!(shrink(&[1, 2, 3, 4], 1, 1, 4).is_some());
    }

    #[test]
    fn easing_and_config() {
        assert!(ease(Pace::Fast, 0.025) > ease(Pace::Smooth, 0.025));
        assert_eq!(ease(Pace::Normal, 0.0), 0.0);
        let s: ScreenSync = serde_json::from_str(r#"{"on":true,"zones":{"a":"left"}}"#).unwrap();
        assert_eq!((s.zone("a"), s.zone("b"), s.pace), (Zone::Left, Zone::Whole, Pace::Normal));
    }
}
