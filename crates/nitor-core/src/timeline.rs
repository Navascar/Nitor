//! Шоу під музику: доріжка на кожен прилад, на доріжці — блоки світла (початок, тривалість,
//! яскравість, колір). Поки шоу грає, прилади світять лише блоками; між блоками — темно.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::Rgb;
use crate::{Result, bail};

/// Найкоротший блок, с (коротший строб прилади все одно не встигнуть показати).
pub const MIN_LEN: f64 = 0.02;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// Початок від початку пісні, с.
    pub start: f64,
    /// Тривалість, с.
    pub len: f64,
    /// Яскравість 0..100 %.
    pub level: u8,
    pub color: Rgb,
}

impl Block {
    pub fn end(&self) -> f64 {
        self.start + self.len
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// Файл пісні.
    #[serde(default)]
    pub audio: String,
    /// Темп для сітки й патернів.
    #[serde(default = "d120")]
    pub bpm: f64,
    /// Прилад → його блоки (за часом, без накладань).
    #[serde(default)]
    pub lanes: IndexMap<String, Vec<Block>>,
}

fn d120() -> f64 {
    120.0
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline { audio: String::new(), bpm: 120.0, lanes: IndexMap::new() }
    }
}

/// Готовий патерн, що вставляється в курсор на вибрані доріжки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// Усі доріжки разом на один удар.
    Hit,
    /// Доріжки по черзі зверху вниз, по половині удару.
    ChaseDown,
    /// Доріжки по черзі знизу вгору.
    ChaseUp,
    /// Три короткі спалахи всіма доріжками.
    Strobe3,
    /// Темрява на такт: прибрати блоки.
    Blackout,
}

impl Pattern {
    pub const ALL: [Pattern; 5] =
        [Pattern::Hit, Pattern::ChaseDown, Pattern::ChaseUp, Pattern::Strobe3, Pattern::Blackout];

    pub fn label(self) -> &'static str {
        match self {
            Pattern::Hit => "Загальний удар",
            Pattern::ChaseDown => "Біжучий вогонь вниз",
            Pattern::ChaseUp => "Біжучий вогонь вгору",
            Pattern::Strobe3 => "Строб ×3",
            Pattern::Blackout => "Затемнення на такт",
        }
    }
}

impl Timeline {
    pub fn beat(&self) -> f64 {
        60.0 / self.bpm.clamp(20.0, 400.0)
    }

    /// Кінець останнього блоку, с.
    pub fn end(&self) -> f64 {
        self.lanes.values().flatten().map(Block::end).fold(0.0, f64::max)
    }

    pub fn count(&self) -> usize {
        self.lanes.values().map(Vec::len).sum()
    }

    /// Блок приладу в момент `t`.
    pub fn at(&self, fixture: &str, t: f64) -> Option<&Block> {
        self.lanes.get(fixture)?.iter().find(|b| b.start <= t && t < b.end())
    }

    /// Поставити блок: те, що він перекриває на доріжці, обрізається або прибирається.
    pub fn put(&mut self, fixture: &str, b: Block) {
        self.erase(fixture, b.start, b.end());
        let lane = self.lanes.entry(fixture.to_string()).or_default();
        let i = lane.partition_point(|x| x.start < b.start);
        lane.insert(i, b);
    }

    /// Прибрати світло на доріжці від `a` до `b` (блоки на межі обрізаються).
    pub fn erase(&mut self, fixture: &str, a: f64, b: f64) {
        let Some(lane) = self.lanes.get_mut(fixture) else { return };
        let mut out = Vec::with_capacity(lane.len() + 1);
        for x in lane.drain(..) {
            if x.end() <= a || x.start >= b {
                out.push(x);
                continue;
            }
            if x.start < a && a - x.start >= MIN_LEN {
                out.push(Block { len: a - x.start, ..x });
            }
            if x.end() > b && x.end() - b >= MIN_LEN {
                out.push(Block { start: b, len: x.end() - b, ..x });
            }
        }
        *lane = out;
    }

    /// Вставити патерн з моменту `t` на доріжки `fixtures` (у їхньому порядку).
    pub fn pattern(&mut self, p: Pattern, fixtures: &[String], t: f64, level: u8, color: Rgb) {
        let beat = self.beat();
        let block = |start: f64, len: f64| Block { start, len, level, color };
        let n = fixtures.len();
        for (i, f) in fixtures.iter().enumerate() {
            match p {
                Pattern::Hit => self.put(f, block(t, beat)),
                Pattern::ChaseDown => self.put(f, block(t + i as f64 * beat / 2.0, beat / 2.0)),
                Pattern::ChaseUp => self.put(f, block(t + (n - 1 - i) as f64 * beat / 2.0, beat / 2.0)),
                Pattern::Strobe3 => {
                    for k in 0..3 {
                        self.put(f, block(t + k as f64 * beat / 2.0, beat / 4.0));
                    }
                }
                Pattern::Blackout => self.erase(f, t, t + 4.0 * beat),
            }
        }
    }

    /// Перевірка відкритого файлу шоу.
    pub fn check(mut self) -> Result<Timeline> {
        if !self.bpm.is_finite() || !(20.0..=400.0).contains(&self.bpm) {
            bail!("темп має бути від 20 до 400 ударів за хвилину");
        }
        for lane in self.lanes.values_mut() {
            lane.retain(|b| b.start.is_finite() && b.len.is_finite() && b.start >= 0.0 && b.len >= MIN_LEN);
            for b in lane.iter_mut() {
                b.level = b.level.min(100);
            }
            lane.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb(255, 0, 0);

    fn b(start: f64, len: f64) -> Block {
        Block { start, len, level: 100, color: RED }
    }

    #[test]
    fn put_cuts_what_it_covers() {
        let mut t = Timeline::default();
        t.put("a", b(0.0, 4.0));
        t.put("a", b(1.0, 1.0));
        let lane = &t.lanes["a"];
        assert_eq!(lane.len(), 3);
        assert_eq!((lane[0].start, lane[0].len), (0.0, 1.0));
        assert_eq!((lane[1].start, lane[1].len), (1.0, 1.0));
        assert_eq!((lane[2].start, lane[2].len), (2.0, 2.0));
        assert_eq!(t.at("a", 1.5).map(|x| x.start), Some(1.0));
        assert!(t.at("a", 4.0).is_none());
    }

    #[test]
    fn patterns_follow_tempo() {
        let mut t = Timeline { bpm: 120.0, ..Default::default() };
        let f: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        t.pattern(Pattern::ChaseDown, &f, 10.0, 50, RED);
        assert_eq!(t.lanes["c"][0].start, 10.5);
        t.pattern(Pattern::ChaseUp, &f, 20.0, 50, RED);
        assert_eq!(t.lanes["b"][1].start, 20.25);
        t.pattern(Pattern::Strobe3, &f, 30.0, 50, RED);
        assert_eq!(t.lanes["b"].len(), 5);
        t.pattern(Pattern::Blackout, &f, 9.0, 0, RED);
        assert_eq!(t.lanes["a"].len(), 4);
        assert_eq!(t.end(), 30.625);
    }

    #[test]
    fn check_drops_broken_blocks() {
        let json = r##"{"bpm":128,"lanes":{"a":[{"start":2,"len":1,"level":250,"color":"#ff0000"},
            {"start":-1,"len":1,"level":5,"color":"#ff0000"},{"start":0,"len":0.5,"level":5,"color":"#00ff00"}]}}"##;
        let t: Timeline = serde_json::from_str(json).unwrap();
        let t = t.check().unwrap();
        assert_eq!(t.lanes["a"].len(), 2);
        assert_eq!(t.lanes["a"][0].start, 0.0);
        assert_eq!(t.lanes["a"][1].level, 100);
        assert!(Timeline { bpm: 1000.0, ..Default::default() }.check().is_err());
    }
}
