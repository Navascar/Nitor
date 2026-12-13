//! «Колір з екрана»: прилади світять кольорами країв картинки на моніторі, як фонове підсвічування телевізора.
//! Екран стоїть посередині, прилади — навколо: кожен бере колір з того краю, що в його напрямку від центру екрана.
//! Кадр приходить зменшеним (`Frame`, кілька десятків пікселів у ширину).

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Розмір зменшеного кадру, який готує захоплення екрана.
pub const FRAME_W: usize = 48;
pub const FRAME_H: usize = 27;
/// Розмір екрана, який додають на План, у клітинках плану (16:9).
pub const RECT_SIZE: [i16; 2] = [40, 22];
/// Приблизний розмір плитки приладу на плані в клітинках (плитка ~116 px з проміжком, клітинка 12 px).
// shortcut: справжня ширина плитки залежить від ширини вікна; для напрямку від екрана цього досить —
// якщо прилади біля самого екрана беруть «не той» край, передавати рушію справжні розміри плиток
pub const TILE: [f64; 2] = [9.7, 10.2];

/// Ширина плитки приладу з `n` сегментами в клітинках плану: панель — щонайменше на дві плитки.
pub fn tile_w(n: usize) -> f64 {
    if n <= 1 { TILE[0] } else { TILE[0] * (((24 * n + 27) as f64 / 116.0).ceil()).max(2.0) }
}
/// Стала часу згладжування кольору, секунди.
const TAU: f64 = 0.15;

/// Зменшений кадр екрана: пікселі sRGB рядок за рядком.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

/// Налаштування «Кольору з екрана».
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenSync {
    pub on: bool,
    /// Номер монітора в списку Windows (з 1); `None` — основний.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<usize>,
    /// Екран на Плані: x, y, ширина, висота в клітинках; `None` — не додано (тоді екран — посередині приладів).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<[i16; 4]>,
    /// Прилади, що не беруть колір з екрана (світять як звичайно), — id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
}

impl ScreenSync {
    pub fn is_default(&self) -> bool {
        *self == ScreenSync::default()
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

/// Колір біля точки краю екрана `uv` (0..1 по ширині й висоті): квадрат на чверть картинки навколо точки.
/// Усереднення в лінійному світлі; насичені яскраві пікселі важать більше, щоб сіре тло не «сірило» колір.
pub fn sample_at(f: &Frame, uv: [f64; 2]) -> [f64; 3] {
    if f.w * f.h != f.px.len() {
        return [0.0; 3];
    }
    let Some((x0, x1, y0, y1)) = content(f) else { return [0.0; 3] };
    let span = |a: usize, b: usize, t: f64| {
        let len = (b - a) as f64;
        let c = a as f64 + t.clamp(0.0, 1.0) * len;
        let lo = (c - len / 8.0).floor().max(a as f64) as usize;
        let hi = ((c + len / 8.0).ceil() as usize).min(b);
        (lo.min(b - 1), hi.max(lo.min(b - 1) + 1))
    };
    let (xs, ys) = (span(x0, x1, uv[0]), span(y0, y1, uv[1]));
    let (mut sum, mut wsum) = ([0.0; 3], 0.0);
    for y in ys.0..ys.1 {
        for x in xs.0..xs.1 {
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
    sum.map(|s| to_srgb(s / wsum))
}

/// Точка на краю екрана за часткою периметра `t` (0..1) за годинниковою стрілкою від лівого верхнього кута.
pub fn perimeter(t: f64) -> [f64; 2] {
    let t = t.rem_euclid(1.0) * 4.0;
    match t as u8 {
        0 => [t, 0.0],
        1 => [1.0, t - 1.0],
        2 => [3.0 - t, 1.0],
        _ => [0.0, 4.0 - t],
    }
}

/// Точка на краю екрана в напрямку `d` від його центру (екран півшириною `hw` і піввисотою `hh`).
fn toward(d: [f64; 2], hw: f64, hh: f64) -> [f64; 2] {
    let s = (d[0].abs() / hw).max(d[1].abs() / hh);
    if s < 1e-9 {
        return [0.5, 0.5];
    }
    [0.5 + d[0] / (2.0 * hw * s), 0.5 + d[1] / (2.0 * hh * s)]
}

/// Прилад для розкладу кольорів: id, плитки на плані (лівий верхній кут, клітинки; порожньо — не розставлений),
/// кількість сегментів.
pub type Spot<'a> = (&'a str, Vec<[i16; 2]>, usize);

/// Звідки кожен сегмент кожного приладу бере колір: точки краю екрана (0..1), по одній на плитку приладу —
/// кілька плиток (дублі на плані, ті самі канали) світять середнім кольором.
/// Розставлені на плані прилади — у своєму напрямку від центру екрана (доданого на План, інакше — середини приладів);
/// нерозставлені — рівномірно по периметру за годинниковою стрілкою, у порядку списку.
pub fn layout(fx: &[Spot], rect: Option<[i16; 4]>) -> IndexMap<String, Vec<Vec<[f64; 2]>>> {
    let centre = |p: [i16; 2], k: usize, n: usize| {
        // сегменти панелі — уздовж плитки
        let w = tile_w(n);
        [p[0] as f64 + w * (k as f64 + 0.5) / n as f64, p[1] as f64 + TILE[1] / 2.0]
    };
    let placed: Vec<[f64; 2]> = fx.iter().flat_map(|f| f.1.iter()).map(|&p| centre(p, 0, 1)).collect();
    let (c, hw, hh) = match rect {
        Some([x, y, w, h]) => {
            ([x as f64 + w as f64 / 2.0, y as f64 + h as f64 / 2.0], (w.max(1) as f64) / 2.0, (h.max(1) as f64) / 2.0)
        }
        None => {
            let (lo, hi) = placed.iter().fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
                ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
            });
            ([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0], 16.0, 9.0)
        }
    };
    let free = fx.iter().filter(|f| f.1.is_empty()).count();
    let mut j = 0;
    let mut out = IndexMap::new();
    for (id, tiles, n) in fx {
        let n = (*n).max(1);
        let pts = if tiles.is_empty() {
            j += 1;
            (0..n).map(|k| vec![perimeter((j as f64 - 1.0 + (k as f64 + 0.5) / n as f64) / free as f64)]).collect()
        } else {
            (0..n)
                .map(|k| {
                    let q = tiles.iter().map(|&p| centre(p, k, n));
                    q.map(|q| toward([q[0] - c[0], q[1] - c[1]], hw, hh)).collect()
                })
                .collect()
        };
        out.insert(id.to_string(), pts);
    }
    out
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
pub fn ease(dt: f64) -> f64 {
    1.0 - (-dt.max(0.0) / TAU).exp()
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

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn samples_edges_corners_and_letterbox() {
        // ліва половина червона, права синя; згори й знизу чорні смуги кіно
        let f = frame(16, 13, |x, y| match (x, y) {
            (_, 0..2) | (_, 11..) => [0, 0, 0],
            (0..8, _) => [255, 0, 0],
            _ => [0, 0, 255],
        });
        assert!(near(sample_at(&f, [0.0, 0.5]), [255, 0, 0]));
        assert!(near(sample_at(&f, [1.0, 0.0]), [0, 0, 255]), "кут праворуч згори — без чорної смуги");
        assert!(near(sample_at(&f, [0.0, 1.0]), [255, 0, 0]));
        assert_eq!(sample_at(&frame(4, 4, |_, _| [0, 0, 0]), [0.5, 0.0]), [0.0; 3], "чорний екран — темно");
        assert_eq!(sample_at(&Frame { w: 4, h: 4, px: vec![] }, [0.5, 0.5]), [0.0; 3], "зіпсований кадр");
        // невелика червона пляма на сірому: колір помітно червоніший за сірий
        let g = frame(10, 10, |x, y| if x < 3 && y < 3 { [255, 0, 0] } else { [128, 128, 128] });
        let c = sample_at(&g, [0.0, 0.0]);
        assert!(c[0] > c[1] + 40.0, "{c:?}");
    }

    #[test]
    fn fixtures_take_the_nearest_edge() {
        // екран 32×18 у клітинках 20..52 × 10..28; прилади ліворуч, праворуч, над ним і в кутку
        let rect = Some([20, 10, 32, 18]);
        let fx = [
            ("l", vec![[0, 15]], 1),
            ("r", vec![[60, 15]], 1),
            ("t", vec![[30, 0]], 1),
            ("c", vec![[0, 0]], 1),
            ("two", vec![[0, 15], [60, 15]], 1),
        ];
        let m = layout(&fx, rect);
        let at = |id: &str| m[id][0][0];
        assert!(at("l")[0] == 0.0 && (at("l")[1] - 0.5).abs() < 0.2, "{:?}", m["l"]);
        assert!(at("r")[0] == 1.0, "{:?}", m["r"]);
        assert!(at("t")[1] == 0.0, "{:?}", m["t"]);
        assert!(at("c")[0] < 0.2 && at("c")[1] < 0.2, "кут — біля кута: {:?}", m["c"]);
        // дубль плитки — ще одна точка для того самого сегмента
        assert!(m["two"][0].len() == 2 && m["two"][0][0][0] == 0.0 && m["two"][0][1][0] == 1.0);
        // панель з трьох сегментів над екраном: зліва направо
        let bar = layout(&[("b", vec![[24, 0]], 3)], rect);
        assert!(bar["b"][0][0][0] < bar["b"][1][0][0] && bar["b"][1][0][0] < bar["b"][2][0][0]);
    }

    #[test]
    fn unplaced_go_around_and_centre_is_middle() {
        // нерозставлені — за годинниковою стрілкою: згори, праворуч, знизу, ліворуч
        let fx = [("a", vec![], 1), ("b", vec![], 1), ("c", vec![], 1), ("d", vec![], 1)];
        let m = layout(&fx, None);
        assert!(close(m["a"][0][0], [0.5, 0.0]) && close(m["b"][0][0], [1.0, 0.5]));
        assert!(close(m["c"][0][0], [0.5, 1.0]) && close(m["d"][0][0], [0.0, 0.5]));
        // без доданого екрана центр — посередині розставлених приладів
        let m = layout(&[("l", vec![[0, 0]], 1), ("r", vec![[40, 0]], 1)], None);
        assert_eq!((m["l"][0][0][0], m["r"][0][0][0]), (0.0, 1.0));
        assert!(close(perimeter(0.0), [0.0, 0.0]) && close(perimeter(0.875), [0.0, 0.5]));
        assert_eq!(ease(0.0), 0.0);
        let s: ScreenSync = serde_json::from_str(r#"{"on":true,"zones":{"a":"left"},"pace":"fast"}"#).unwrap();
        assert!(s.on && s.rect.is_none(), "старі поля не заважають");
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
}
