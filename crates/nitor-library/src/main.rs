//! Збирає бібліотеку приладів Nitor з відкритих баз описів DMX-приладів.
//!
//! Джерела (локальні клони):
//!   * Open Fixture Library — <https://github.com/OpenLightingProject/open-fixture-library> (MIT)
//!   * QLC+ fixtures        — <https://github.com/mcallegari/qlcplus/tree/master/resources/fixtures> (Apache-2.0)
//!
//! Кожен режим кожного приладу переводиться в ролі каналів програми: кольори (r g b w a uv),
//! dim, strobe, «=N» (фіксоване значення) або zero. Безпечні правила: канал строба/затвора
//! ставиться на «відкрито», макроси та програми — на «без функції», щоб прилад гарантовано
//! слухався кольорів. Беруться прилади, якими програма може керувати: змішування RGB/RGBW/…,
//! CMY-фільтри, колесо кольорів (найближчий слот) або лише диммер (білий прилад).
//!
//! Запуск:
//!   cargo run -p nitor-library -- --ofl ../open-fixture-library/fixtures --qlc ../qlcplus/resources/fixtures
//! Результат: crates/nitor-core/assets/library.json.gz

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

type Modes = Vec<(String, Vec<String>)>;

struct Fx {
    m: String,
    n: String,
    t: String,
    modes: Modes,
}

fn color_role(name: Option<&str>) -> Option<String> {
    let n = name?.trim().to_lowercase();
    let r = match n.as_str() {
        "red" => "r",
        "green" => "g",
        "blue" => "b",
        "white" | "warm white" | "cold white" => "w",
        "amber" => "a",
        "uv" | "ultraviolet" => "uv",
        "cyan" => "c",
        "magenta" => "m",
        "yellow" => "y",
        "lime" | "indigo" | "lavender" | "orange" | "pink" => "zero",
        _ => return None,
    };
    Some(r.into())
}

static NEUTRAL_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)no ?func|no ?effect|^off$|disabled|^none|rgb|manual|dimmer mode|open|default|dmx mode|standard")
        .unwrap()
});

fn fixed(v: i64) -> String {
    let v = v.clamp(0, 255);
    if v == 0 { "zero".into() } else { format!("={v}") }
}

fn usable(roles: &[String]) -> bool {
    let has = |r: &str| roles.iter().any(|x| x == r);
    (has("r") && has("g") && has("b")) || has("w") || roles.iter().any(|x| x.starts_with("wheel:"))
}

/// Канал режиму: роль, таблиця колеса кольорів (`wheel:…`) і вбудовані програми (`macro:…`), якщо є.
#[derive(Clone, Default)]
struct Chan {
    role: String,
    wheel: Option<String>,
    progs: Option<String>,
}

impl Chan {
    fn new(role: String) -> Chan {
        Chan { role, ..Default::default() }
    }
}

/// Ролі режиму: що саме керує кольором, залежить від усіх каналів разом.
/// Є R, G і B — CMY не чіпаємо (світлодіоди змішують самі); інакше — CMY (лише повний набір).
/// Перше колесо кольорів — лише в приладів без світлодіодних кольорів; у решти таке колесо — колірні макроси,
/// тобто пресети. Канал програм, що стоїть на «без програми», стає каналом пресетів. Прилад без жодного
/// кольору, але з диммером, — білий прилад.
fn finish(chans: Vec<Chan>, light: bool) -> Vec<String> {
    let has = |r: &str| chans.iter().any(|c| c.role == r);
    let rgb = has("r") && has("g") && has("b");
    let cmy = !rgb && has("c") && has("m") && has("y");
    // колесо — лише коли світлодіодних кольорів немає зовсім: у LED-приладів це макроси, що заважали б W/A
    let mut wheel = !chans.iter().any(|c| COLOR_ROLES[..6].contains(&c.role.as_str()) && !(cmy && c.role == "w"));
    let mut total = 0;
    let mut out: Vec<String> = chans
        .into_iter()
        .map(|c| match (c.role.as_str(), c.wheel, c.progs) {
            ("c" | "m" | "y", _, _) if !cmy => "zero".into(),
            // білого світлодіода в CMY-голови немає: «білий» там — фільтр температури кольору
            ("w", _, _) if cmy => "zero".into(),
            (_, Some(w), _) if wheel => {
                wheel = false;
                w
            }
            (r, _, Some(p)) if (r == "zero" || r.starts_with('=')) && total < MAX_PROGRAMS => {
                total += p.matches(';').count();
                p
            }
            _ => c.role,
        })
        .collect();
    // швидкість програм без самих програм нічого не робить
    if !out.iter().any(|r| r.starts_with("macro:")) {
        out.iter_mut().filter(|r| *r == "speed").for_each(|r| *r = "zero".into());
    }
    let colored = |r: &String| COLOR_ROLES.contains(&r.as_str()) || r.starts_with("wheel:");
    if light && !out.iter().any(colored) {
        out.iter_mut().filter(|r| *r == "dim").for_each(|r| *r = "w".into());
    }
    out
}

/// Пресетів на прилад не більше: далі — сотні фігур лазера чи рухів голови, кнопками їх не вибирають.
// shortcut: решта програм відкидається, якщо попросять — прокручуваний список чи пошук у «Пресетах»
const MAX_PROGRAMS: usize = 64;

/// Програма приладу: DMX-значення, група (c — колір, e — ефект, s — від звуку), колір і назва.
type Prog = (i64, char, Option<String>, String);

/// Роль `macro:НЕЙТРАЛЬ;V:g:RRGGBB:Назва;…` з програм каналу (щонайменше дві різні).
fn macro_role(neutral: &str, progs: Vec<Prog>) -> Option<String> {
    let neutral = if neutral == "zero" { 0 } else { neutral.strip_prefix('=')?.parse().ok()? };
    let mut seen = HashSet::new();
    let list: Vec<String> = progs
        .into_iter()
        .filter(|p| p.0 != neutral && seen.insert(p.3.to_lowercase()))
        .take(MAX_PROGRAMS)
        .map(|(v, g, hex, name)| {
            format!("{}:{g}:{}:{}", v.clamp(0, 255), hex.unwrap_or_default(), name.replace(';', ","))
        })
        .collect();
    (list.len() >= 2).then(|| format!("macro:{neutral};{}", list.join(";")))
}

/// Не програма: «без функції», стоп, скидання, рухи голови, зсув фази тощо.
static NOT_PROGRAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)no ?func|no ?effect|^off$|^none|blackout|reserved|^stop|no rotation|reset|lamp|size=|phase|offset|pan|tilt|^\d+k$|manual|dmx|^open$",
    )
    .unwrap()
});

/// Назва програми українською: поширені слова з баз приладів, номер лишається.
fn program_name(raw: &str) -> String {
    const WORDS: [(&str, &str); 38] = [
        ("colorjump", "Стрибок кольорів"),
        ("colorfade", "Перелив кольорів"),
        ("preprogrammed automatic show no.", "Авто"),
        ("preprogrammed automatic show", "Авто"),
        ("sound controlled program", "Від звуку"),
        ("sound active program", "Від звуку"),
        ("sound active mode", "Від звуку"),
        ("sound active", "Від звуку"),
        ("sound controlled", "Від звуку"),
        ("sound control", "Від звуку"),
        ("sound mode", "Від звуку"),
        ("sound show", "Від звуку"),
        ("music", "Від звуку"),
        ("sound", "Від звуку"),
        ("automatic show", "Авто"),
        ("auto program", "Авто"),
        ("auto show", "Авто"),
        ("automatic", "Авто"),
        ("auto", "Авто"),
        ("built in program", "Програма"),
        ("internal program", "Програма"),
        ("built in effect", "Ефект"),
        ("program", "Програма"),
        ("static pattern", "Візерунок"),
        ("dynamic pattern", "Візерунок"),
        ("pattern", "Візерунок"),
        ("macro", "Макрос"),
        ("effect", "Ефект"),
        ("chase", "Чейз"),
        ("show", "Шоу"),
        ("flow", "Потік"),
        ("color change", "Зміна кольору"),
        ("color fade", "Перелив кольорів"),
        ("random color", "Випадковий колір"),
        ("custom", "Власна програма"),
        ("fx", "Ефект"),
        ("mode", "Режим"),
        ("color", "Колір"),
    ];
    let t = raw.trim();
    // «Sound-active» і «Sound active» — одне й те саме
    let low = t.to_lowercase().replace(['-', '_'], " ");
    for (k, v) in WORDS.iter().chain(&COLOR_NAMES) {
        if let Some(rest) = low.strip_prefix(k) {
            let rest = rest.trim_start_matches([' ', '-', '#', ':']);
            // лише номер чи порожньо — інакше це інша назва, що починається так само
            if rest.chars().all(|c| c.is_ascii_digit() || c == ' ' || c == '.') {
                return format!("{v} {}", rest.trim()).trim().to_string();
            }
        }
    }
    t.to_string()
}

const COLOR_NAMES: [(&str, &str); 12] = [
    ("red", "Червоний"),
    ("green", "Зелений"),
    ("blue", "Синій"),
    ("white", "Білий"),
    ("yellow", "Жовтий"),
    ("cyan", "Блакитний"),
    ("magenta", "Пурпуровий"),
    ("purple", "Фіолетовий"),
    ("violet", "Фіолетовий"),
    ("orange", "Помаранчевий"),
    ("amber", "Бурштиновий"),
    ("pink", "Рожевий"),
];

fn sound(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("sound") || n.contains("music") || n.contains("audio")
}

/// Не світло: «диммер» у таких приладів — подача диму, вентилятор тощо.
fn is_light(category: &str, name: &str) -> bool {
    static NOT_LIGHT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)haze|hazer|fog|smoke|fan|bubble|snow|flame|spark|cryo|fazer").unwrap());
    !NOT_LIGHT.is_match(category) && !NOT_LIGHT.is_match(name)
}

const COLOR_ROLES: [&str; 9] = ["r", "g", "b", "w", "a", "uv", "c", "m", "y"];

/// Колір слота колеса за назвою: «Red 308», «Congo blue», «CTO»… `None` — назва не про колір.
fn named_color(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    const NAMES: [(&str, &str); 22] = [
        ("open", "ffffff"),
        ("white", "ffffff"),
        ("clear", "ffffff"),
        ("cto", "ffc58f"),
        ("ctc", "ffc58f"),
        ("warm", "ffc58f"),
        ("ctb", "cfe0ff"),
        ("congo", "3a00a8"),
        ("lavender", "b57edc"),
        ("purple", "8000ff"),
        ("violet", "8000ff"),
        ("uv", "6000ff"),
        ("magenta", "ff00ff"),
        ("pink", "ff60c0"),
        ("orange", "ff8000"),
        ("amber", "ffbf00"),
        ("yellow", "ffff00"),
        ("cyan", "00ffff"),
        ("turquoise", "00ffc0"),
        ("green", "00ff00"),
        ("blue", "0000ff"),
        ("red", "ff0000"),
    ];
    NAMES.iter().find(|(k, _)| n.contains(k)).map(|(_, v)| *v)
}

/// Таблиця колеса з пар (початок діапазону, кінець, колір): лише якщо є хоч один не білий слот.
fn wheel_role(mut slots: Vec<(i64, i64, String)>) -> Option<String> {
    // чорний слот («вимкнено» в макросах) — не колір для світла
    slots.retain(|s| s.2 != "000000");
    if slots.len() < 2 || slots.iter().all(|s| s.2 == "ffffff") {
        return None;
    }
    let list: Vec<String> = slots.iter().map(|(lo, hi, c)| format!("{}={c}", ((lo + hi) / 2).clamp(0, 255))).collect();
    Some(format!("wheel:{}", list.join(",")))
}

fn hex(c: &str) -> Option<String> {
    let h = c.trim().trim_start_matches('#').to_lowercase();
    (h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit())).then_some(h)
}

/// Ціле: число — з відкиданням дробової частини, рядок — розбір.
fn as_int(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0).trunc() as i64),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

// ------------------------------------------------------------------------ OFL --
/// defaultValue: число, «50%» або «x%».
fn ofl_value(v: &Value) -> i64 {
    if v.is_number() {
        return as_int(v);
    }
    static PCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([\d.]+)%").unwrap());
    let s = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    match PCT.captures(&s).and_then(|c| c[1].parse::<f64>().ok()) {
        Some(x) => (x * 2.55).round_ties_even() as i64,
        None => 0,
    }
}

fn ofl_caps(ch: &Value) -> Vec<Value> {
    if let Some(c) = ch.get("capability") {
        let mut c = c.clone();
        if let Some(o) = c.as_object_mut() {
            o.insert("dmxRange".into(), json!([0, 255]));
        }
        return vec![c];
    }
    ch.get("capabilities").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn range0(c: &Value) -> i64 {
    c.get("dmxRange").and_then(|r| r.get(0)).map(as_int).unwrap_or(0)
}

fn s<'a>(c: &'a Value, k: &str) -> Option<&'a str> {
    c.get(k).and_then(Value::as_str)
}

fn ofl_role(ch: Option<&Value>) -> String {
    let Some(ch) = ch else { return "zero".into() };
    let caps = ofl_caps(ch);
    if caps.is_empty() {
        return "zero".into();
    }
    let first = &caps[0];
    let t = s(first, "type");
    if caps.len() == 1 && t == Some("ColorIntensity") {
        return color_role(s(first, "color")).unwrap_or_else(|| "zero".into());
    }
    if caps.len() == 1 && t == Some("Intensity") {
        return "dim".into();
    }
    if caps.iter().all(|c| s(c, "type") == Some("EffectSpeed")) {
        return "speed".into();
    }
    let at0 = caps.iter().find(|c| range0(c) == 0).unwrap_or(first);
    if caps.iter().any(|c| matches!(s(c, "type"), Some("ShutterStrobe" | "StrobeSpeed" | "StrobeDuration"))) {
        let opened =
            caps.iter().find(|c| s(c, "type") == Some("ShutterStrobe") && s(c, "shutterEffect") == Some("Open"));
        if s(at0, "type") == Some("NoFunction") || s(at0, "shutterEffect") == Some("Open") {
            return "strobe".into();
        }
        if let Some(o) = opened {
            return fixed(range0(o));
        }
        return "strobe".into();
    }
    if s(at0, "type") == Some("NoFunction") {
        return "zero".into();
    }
    if let Some(nf) = caps.iter().find(|c| s(c, "type") == Some("NoFunction")) {
        return fixed(range0(nf));
    }
    if t == Some("Intensity") {
        return "dim".into();
    }
    if let Some(d) = ch.get("defaultValue") {
        return fixed(ofl_value(d));
    }
    "zero".into()
}

/// Колесо кольорів OFL: слоти `WheelSlot` з точним номером і `ColorPreset` з кольором.
fn ofl_wheel(fx: &Value, name: &str, ch: &Value) -> Option<String> {
    let mut slots = vec![];
    for c in ofl_caps(ch) {
        let r = c.get("dmxRange").and_then(Value::as_array);
        let (lo, hi) = r.map_or((0, 255), |r| (r.first().map_or(0, as_int), r.get(1).map_or(255, as_int)));
        let color = match s(&c, "type") {
            Some("WheelSlot") => {
                let Some(n) = c.get("slotNumber").and_then(Value::as_i64) else { continue };
                let wheel = s(&c, "wheel").unwrap_or(name);
                let slot = fx.get("wheels")?.get(wheel)?.get("slots")?.get((n - 1).max(0) as usize)?;
                match s(slot, "type") {
                    Some("Open") => Some("ffffff".to_string()),
                    Some("Color") => slot
                        .get("colors")
                        .and_then(|c| c.get(0))
                        .and_then(Value::as_str)
                        .and_then(hex)
                        .or_else(|| s(slot, "name").and_then(named_color).map(String::from)),
                    _ => None,
                }
            }
            Some("ColorPreset") => c
                .get("colors")
                .and_then(Value::as_array)
                .filter(|a| a.len() == 1)
                .and_then(|a| a[0].as_str())
                .and_then(hex)
                .or_else(|| s(&c, "comment").and_then(named_color).map(String::from)),
            _ => None,
        };
        if let Some(color) = color {
            slots.push((lo, hi, color));
        }
    }
    wheel_role(slots)
}

/// Програми каналу OFL: ефекти (авто, від звуку, стрибок кольорів…) і колірні макроси.
fn ofl_programs(ch: &Value) -> Vec<Prog> {
    let mut out = vec![];
    for c in ofl_caps(ch) {
        let r = c.get("dmxRange").and_then(Value::as_array);
        let (lo, hi) = r.map_or((0, 255), |r| (r.first().map_or(0, as_int), r.get(1).map_or(255, as_int)));
        let v = (lo + hi) / 2;
        match s(&c, "type") {
            Some("Effect") => {
                let raw = s(&c, "effectName").or(s(&c, "effectPreset")).unwrap_or("");
                if raw.is_empty() || NOT_PROGRAM.is_match(raw) {
                    continue;
                }
                let g = if c.get("soundControlled").and_then(Value::as_bool) == Some(true) || sound(raw) {
                    's'
                } else {
                    'e'
                };
                out.push((v, g, None, program_name(raw)));
            }
            Some("ColorPreset") => {
                let cols = c.get("colors").and_then(Value::as_array);
                let hex = cols.filter(|a| a.len() == 1).and_then(|a| a[0].as_str()).and_then(hex);
                let raw = s(&c, "comment").unwrap_or("");
                if raw.is_empty() || NOT_PROGRAM.is_match(raw) {
                    continue;
                }
                out.push((v, 'c', hex, program_name(raw)));
            }
            _ => {}
        }
    }
    out
}

fn ofl_pixel_count(fx: &Value, repeat: Option<&Value>) -> usize {
    if let Some(Value::Array(a)) = repeat {
        return a.len();
    }
    let m = fx.get("matrix").cloned().unwrap_or(json!({}));
    if repeat.and_then(Value::as_str) == Some("eachPixelGroup") {
        return m.get("pixelGroups").and_then(Value::as_object).map_or(0, |g| g.len()).max(1);
    }
    if let Some(keys) = m.get("pixelKeys").and_then(Value::as_array) {
        let truthy = |x: &Value| match x {
            Value::Null => false,
            Value::String(s) => !s.is_empty(),
            Value::Bool(b) => *b,
            _ => true,
        };
        return keys
            .iter()
            .flat_map(|z| z.as_array().cloned().unwrap_or_default())
            .flat_map(|y| y.as_array().cloned().unwrap_or_default())
            .filter(truthy)
            .count();
    }
    if let Some(pc) = m.get("pixelCount").and_then(Value::as_array) {
        let mut v: Vec<i64> = pc.iter().map(as_int).collect();
        v.extend([1, 1, 1]);
        return (v[0] * v[1] * v[2]).max(0) as usize;
    }
    1
}

/// Файли `тека/*.ext`, відсортовані за частинами шляху.
fn glob2(root: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(dirs) = std::fs::read_dir(root) else { return out };
    for d in dirs.flatten() {
        if !d.path().is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(d.path()) else { continue };
        for f in files.flatten() {
            let p = f.path();
            if p.is_file() && p.extension().is_some_and(|e| e == ext) {
                out.push(p);
            }
        }
    }
    out.sort_by(|a, b| {
        let parts = |p: &Path| -> (String, String) {
            (
                p.parent().and_then(|x| x.file_name()).unwrap_or_default().to_string_lossy().into(),
                p.file_name().unwrap_or_default().to_string_lossy().into(),
            )
        };
        parts(a).cmp(&parts(b))
    });
    out
}

fn load_ofl(root: &Path) -> Vec<Fx> {
    let mut out = vec![];
    let makers: Value = std::fs::read_to_string(root.join("manufacturers.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(json!({}));
    for path in glob2(root, "json") {
        let dir = path.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().to_string();
        let maker = makers.get(&dir).and_then(|m| m.get("name")).and_then(Value::as_str).unwrap_or(&dir).to_string();
        let Some(fx) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            continue;
        };
        let empty = Map::new();
        let chans = fx.get("availableChannels").and_then(Value::as_object).unwrap_or(&empty);
        let mut fine: HashSet<String> = HashSet::new();
        for ch in chans.values() {
            for a in ch.get("fineChannelAliases").and_then(Value::as_array).into_iter().flatten() {
                if let Some(a) = a.as_str() {
                    fine.insert(a.into());
                }
            }
            for a in ch.get("switchChannels").and_then(Value::as_object).into_iter().flatten() {
                fine.insert(a.0.clone());
            }
        }
        let templates = fx.get("templateChannels").and_then(Value::as_object).unwrap_or(&empty);
        let cats = fx.get("categories").map(|c| c.to_string()).unwrap_or_default();
        let light = is_light(&cats, s(&fx, "name").unwrap_or(""));
        let mut modes: Modes = vec![];
        for mode in fx.get("modes").and_then(Value::as_array).into_iter().flatten() {
            let mut roles: Vec<Chan> = vec![];
            for item in mode.get("channels").and_then(Value::as_array).into_iter().flatten() {
                if item.get("insert").and_then(Value::as_str) == Some("matrixChannels") {
                    let count = ofl_pixel_count(&fx, item.get("repeatFor"));
                    let tpl_roles: Vec<String> = item
                        .get("templateChannels")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|t| {
                            let t = t.as_str().unwrap_or("");
                            ofl_role(if fine.contains(t) { None } else { templates.get(t) })
                        })
                        .collect();
                    if item.get("channelOrder").and_then(Value::as_str) == Some("perChannel") {
                        for r in &tpl_roles {
                            roles.extend(std::iter::repeat_n(Chan::new(r.clone()), count));
                        }
                    } else {
                        for _ in 0..count {
                            roles.extend(tpl_roles.iter().map(|r| Chan::new(r.clone())));
                        }
                    }
                } else {
                    match item.as_str() {
                        None => roles.push(Chan::new("zero".into())),
                        Some(name) if fine.contains(name) => roles.push(Chan::new("zero".into())),
                        Some(name) => {
                            let ch = chans.get(name);
                            let role = ofl_role(ch);
                            roles.push(Chan {
                                wheel: ch.and_then(|ch| ofl_wheel(&fx, name, ch)),
                                progs: ch.and_then(|ch| macro_role(&role, ofl_programs(ch))),
                                role,
                            });
                        }
                    }
                }
            }
            let roles = finish(roles, light);
            if !roles.is_empty() && usable(&roles) && roles.len() <= 512 {
                let name = s(mode, "shortName")
                    .filter(|x| !x.is_empty())
                    .or(s(mode, "name").filter(|x| !x.is_empty()))
                    .map(String::from)
                    .unwrap_or_else(|| format!("{}ch", roles.len()));
                modes.push((name, roles));
            }
        }
        if !modes.is_empty() {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
            let name = s(&fx, "name").map(String::from).unwrap_or(stem);
            let cat = fx
                .get("categories")
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty())
                .and_then(|a| a[0].as_str())
                .unwrap_or("");
            let t = fixture_type(cat, &name, &modes);
            out.push(Fx { m: maker, n: name, t, modes });
        }
    }
    out
}

// ----------------------------------------------------------------------- QLC+ --
fn qlc_color(preset: &str) -> Option<&'static str> {
    Some(match preset {
        "IntensityRed" => "r",
        "IntensityGreen" => "g",
        "IntensityBlue" => "b",
        "IntensityWhite" | "IntensityWarmWhite" | "IntensityColdWhite" => "w",
        "IntensityAmber" => "a",
        "IntensityUV" => "uv",
        "IntensityDimmer" | "IntensityMasterDimmer" => "dim",
        "IntensityCyan" => "c",
        "IntensityMagenta" => "m",
        "IntensityYellow" => "y",
        "IntensityLime" | "IntensityIndigo" => "zero",
        _ => return None,
    })
}

fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text(n: Option<roxmltree::Node>) -> String {
    n.and_then(|n| n.text()).unwrap_or("").trim().to_string()
}

fn qlc_role(ch: roxmltree::Node) -> String {
    let preset = ch.attribute("Preset").unwrap_or("");
    if let Some(r) = qlc_color(preset) {
        return r.into();
    }
    let name = ch.attribute("Name").unwrap_or("").to_lowercase();
    // швидкість програм (не рухів голови)
    if !preset.ends_with("Fine")
        && (preset.starts_with("Speed") || text(child(ch, "Group")) == "Speed")
        && !["pan", "tilt", "move", "rot", "gobo", "prism", "wheel"].iter().any(|w| name.contains(w))
    {
        return "speed".into();
    }
    if preset.ends_with("Fine") || preset.starts_with("Position") || preset.starts_with("Speed") {
        return "zero".into();
    }
    let group = child(ch, "Group");
    let gname = text(group);
    if gname == "Intensity" {
        if group.and_then(|g| g.attribute("Byte")) == Some("1") {
            return "zero".into();
        }
        let col = child(ch, "Colour").and_then(|c| c.text());
        return color_role(col).unwrap_or_else(|| "dim".into());
    }
    let caps: Vec<(i64, i64, String, String)> = ch
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "Capability")
        .map(|c| {
            let num = |k: &str, d: i64| c.attribute(k).map_or(d, |v| v.trim().parse().unwrap_or(0));
            (
                num("Min", 0),
                num("Max", 255),
                c.attribute("Preset").unwrap_or("").into(),
                c.text().unwrap_or("").trim().into(),
            )
        })
        .collect();
    let at0 = caps.iter().find(|c| c.0 == 0);
    let neutral = |c: &(i64, i64, String, String)| c.2 == "NoFunction" || NEUTRAL_TEXT.is_match(&c.3);
    if gname == "Shutter" || caps.iter().any(|c| c.2.starts_with("Shutter") || c.2.starts_with("Strobe")) {
        if let Some(a) = at0 {
            if a.2 == "ShutterOpen" || a.2 == "NoFunction" || NEUTRAL_TEXT.is_match(&a.3) {
                return "strobe".into();
            }
        }
        if let Some(o) = caps.iter().find(|c| c.2 == "ShutterOpen") {
            return fixed(o.0);
        }
        return "strobe".into();
    }
    if let Some(a) = at0 {
        if a.2 == "NoFunction" || a.2 == "ShutterOpen" || NEUTRAL_TEXT.is_match(&a.3) {
            return "zero".into();
        }
    }
    if let Some(n) = caps.iter().find(|c| neutral(c)) {
        return fixed(n.0);
    }
    if let Some(d) = ch.attribute("Default").filter(|d| !d.is_empty()) {
        return fixed(d.trim().parse().unwrap_or(0));
    }
    "zero".into()
}

/// Колесо кольорів QLC+: можливості з кольором (`Res1`/`Color`) або з назвою кольору.
fn qlc_wheel(ch: roxmltree::Node) -> Option<String> {
    if text(child(ch, "Group")) != "Colour" {
        return None;
    }
    let slots = ch
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "Capability")
        .filter(|c| c.attribute("Preset") != Some("ColorDoubleMacro") && c.attribute("Res2").is_none())
        .filter_map(|c| {
            let num = |k: &str, d: i64| c.attribute(k).map_or(d, |v| v.trim().parse().unwrap_or(0));
            let color = c
                .attribute("Res1")
                .or(c.attribute("Color"))
                .and_then(hex)
                .or_else(|| named_color(c.text().unwrap_or("")).map(String::from))?;
            Some((num("Min", 0), num("Max", 255), color))
        })
        .collect();
    wheel_role(slots)
}

/// Програми каналу QLC+ (групи «Effect» і «Colour»): назва — текст можливості.
fn qlc_programs(ch: roxmltree::Node) -> Vec<Prog> {
    let group = text(child(ch, "Group"));
    if group != "Effect" && group != "Colour" {
        return vec![];
    }
    ch.children()
        .filter(|c| c.is_element() && c.tag_name().name() == "Capability")
        .filter_map(|c| {
            let num = |k: &str, d: i64| c.attribute(k).map_or(d, |v| v.trim().parse().unwrap_or(0));
            let raw = c.text().unwrap_or("").trim();
            if raw.is_empty() || NOT_PROGRAM.is_match(raw) || c.attribute("Preset") == Some("ShutterOpen") {
                return None;
            }
            let v = (num("Min", 0) + num("Max", 255)) / 2;
            let one = c.attribute("Res2").is_none();
            let hex = c.attribute("Res1").or(c.attribute("Color")).and_then(hex).filter(|_| one);
            let g = if group == "Colour" && (hex.is_some() || named_color(raw).is_some()) {
                'c'
            } else if sound(raw) {
                's'
            } else {
                'e'
            };
            Some((v, g, hex, program_name(raw)))
        })
        .collect()
}

fn load_qlc(root: &Path) -> Vec<Fx> {
    let mut out = vec![];
    for path in glob2(root, "qxf") {
        let Ok(xml) = std::fs::read_to_string(&path) else { continue };
        let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
        let Ok(doc) = roxmltree::Document::parse_with_options(&xml, opts) else { continue };
        let t = doc.root_element();
        let dir = path.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().to_string();
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let maker = child(t, "Manufacturer").and_then(|n| n.text()).map(|s| s.trim().to_string()).unwrap_or(dir);
        let model = child(t, "Model").and_then(|n| n.text()).map(|s| s.trim().to_string()).unwrap_or(stem);
        let mut chans = std::collections::HashMap::new();
        for c in t.children().filter(|c| c.is_element() && c.tag_name().name() == "Channel") {
            let role = qlc_role(c);
            let chan = Chan { wheel: qlc_wheel(c), progs: macro_role(&role, qlc_programs(c)), role };
            chans.insert(c.attribute("Name").unwrap_or("").to_string(), chan);
        }
        let light = is_light(child(t, "Type").and_then(|n| n.text()).unwrap_or(""), &model);
        let mut modes: Modes = vec![];
        for mode in t.children().filter(|c| c.is_element() && c.tag_name().name() == "Mode") {
            let mut items: Vec<(i64, String)> = mode
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "Channel")
                .map(|c| {
                    (
                        c.attribute("Number").map_or(0, |v| v.trim().parse().unwrap_or(0)),
                        c.text().unwrap_or("").trim().into(),
                    )
                })
                .collect();
            items.sort();
            let roles = finish(
                items.iter().map(|(_, n)| chans.get(n).cloned().unwrap_or_else(|| Chan::new("zero".into()))).collect(),
                light,
            );
            if !roles.is_empty() && usable(&roles) {
                let name = mode
                    .attribute("Name")
                    .filter(|n| !n.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("{}ch", roles.len()));
                modes.push((name, roles));
            }
        }
        if !modes.is_empty() {
            let ty = child(t, "Type").and_then(|n| n.text()).unwrap_or("");
            let t = fixture_type(ty, &model, &modes);
            out.push(Fx { m: maker, n: model, t, modes });
        }
    }
    out
}

// ------------------------------------------------------------------------ тип --
fn fixture_type(raw: &str, name: &str, modes: &Modes) -> String {
    let t = match raw.trim().to_lowercase().as_str() {
        "color changer" | "dimmer" => "par",
        "pixel bar" | "led bar (beams)" | "led bar (pixels)" => "bar",
        "moving head" => "head",
        "strobe" | "blinder" => "strobe",
        "matrix" => "matrix",
        "flower" | "effect" | "scanner" | "barrel scanner" | "laser" | "fan" => "effect",
        _ => "other",
    };
    static BAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bbar\b|batten|strip|tube|pixel").unwrap());
    static PANEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"matrix|panel|blinder").unwrap());
    let n = name.to_lowercase();
    if (t == "par" || t == "other") && BAR.is_match(&n) {
        return "bar".into();
    }
    if (t == "par" || t == "other") && PANEL.is_match(&n) {
        return if n.contains("matrix") || n.contains("panel") { "matrix" } else { "strobe" }.into();
    }
    if t == "par" && modes.iter().map(|m| m.1.iter().filter(|r| *r == "r").count()).max().unwrap_or(0) >= 4 {
        return "bar".into();
    }
    t.into()
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect()
}

/// Наскільки повно програма керує кольором приладу: RGB > CMY > колесо > лише білий.
fn rank(fx: &Fx) -> u8 {
    let all = || fx.modes.iter().flat_map(|m| m.1.iter());
    if all().any(|r| r == "r") {
        3
    } else if all().any(|r| r == "c") {
        2
    } else if all().any(|r| r.starts_with("wheel:")) {
        1
    } else {
        0
    }
}

fn build(ofl: &Path, qlc: &Path) -> (usize, usize, Vec<Fx>) {
    let (o, q) = (load_ofl(ofl), load_qlc(qlc));
    let (no, nq) = (o.len(), q.len());
    let mut seen: std::collections::HashMap<(String, String), usize> = Default::default();
    let mut merged: Vec<Fx> = vec![];
    for fx in o.into_iter().chain(q) {
        // OFL має пріоритет (точніша схема), якщо керує кольором не гірше за QLC+
        match seen.entry((norm(&fx.m), norm(&fx.n))) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(merged.len());
                merged.push(fx);
            }
            std::collections::hash_map::Entry::Occupied(e) => {
                if rank(&fx) > rank(&merged[*e.get()]) {
                    merged[*e.get()] = fx;
                }
            }
        }
    }
    merged.sort_by_key(|f| (f.m.to_lowercase(), f.n.to_lowercase()));
    (no, nq, merged)
}

fn to_json(list: &[Fx]) -> String {
    let fixtures: Vec<Value> = list
        .iter()
        .map(|f| {
            json!({"m": f.m, "n": f.n, "t": f.t,
                   "modes": f.modes.iter().map(|(n, r)| json!([n, r])).collect::<Vec<_>>()})
        })
        .collect();
    // ліцензії джерел — у THIRD_PARTY_LICENSES.md
    serde_json::to_string(&json!({ "fixtures": fixtures })).unwrap()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut ofl, mut qlc, mut out) = (None, None, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--ofl" => ofl = args.next().map(PathBuf::from),
            "--qlc" => qlc = args.next().map(PathBuf::from),
            "--out" => out = args.next().map(PathBuf::from),
            _ => {
                eprintln!("невідомий параметр {a}");
                std::process::exit(2);
            }
        }
    }
    let (Some(ofl), Some(qlc)) = (ofl, qlc) else {
        eprintln!(
            "використання: nitor-library --ofl <тека fixtures OFL> --qlc <тека resources/fixtures QLC+> [--out файл]"
        );
        std::process::exit(2);
    };
    let out =
        out.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../nitor-core/assets/library.json.gz"));
    let (no, nq, merged) = build(&ofl, &qlc);
    let json = to_json(&merged);
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(json.as_bytes()).unwrap();
    let gz = enc.finish().unwrap();
    std::fs::write(&out, &gz).unwrap_or_else(|e| panic!("не вдалося записати {}: {e}", out.display()));
    let modes: usize = merged.iter().map(|f| f.modes.len()).sum();
    println!(
        "OFL: {no}, QLC+: {nq}, разом без дублікатів: {} приладів, {modes} режимів → {} ({} КБ)",
        merged.len(),
        out.display(),
        gz.len() / 1024
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles() {
        assert_eq!(fixed(0), "zero");
        assert_eq!(fixed(300), "=255");
        assert_eq!(ofl_value(&json!("50%")), 127, "round(50 * 2.55)");
        assert_eq!(ofl_value(&json!(17.9)), 17);
        let strobe = json!({"capabilities": [
            {"dmxRange": [0, 9], "type": "ShutterStrobe", "shutterEffect": "Closed"},
            {"dmxRange": [10, 19], "type": "ShutterStrobe", "shutterEffect": "Open"},
            {"dmxRange": [20, 255], "type": "ShutterStrobe", "shutterEffect": "Strobe"}]});
        assert_eq!(ofl_role(Some(&strobe)), "=10", "затвор — на «відкрито»");
        let red = json!({"capability": {"type": "ColorIntensity", "color": "Red"}});
        assert_eq!(ofl_role(Some(&red)), "r");
        assert_eq!(ofl_role(None), "zero");
    }

    #[test]
    fn color_control() {
        let ch = |v: &[&str]| v.iter().map(|r| Chan::new(r.to_string())).collect::<Vec<Chan>>();
        let wheel = wheel_role(vec![(0, 9, "ffffff".into()), (10, 19, "ff0000".into()), (20, 29, "000000".into())]);
        assert_eq!(wheel.as_deref(), Some("wheel:4=ffffff,14=ff0000"), "середина діапазону, без чорного");
        let mut head = ch(&["dim", "c", "m", "y", "w"]);
        head.push(Chan { wheel: wheel.clone(), ..Chan::new("zero".into()) });
        assert_eq!(finish(head, true), ["dim", "c", "m", "y", "zero", "wheel:4=ffffff,14=ff0000"]);
        let mut led = ch(&["r", "g", "b", "c"]);
        led.push(Chan { wheel, ..Chan::new("zero".into()) });
        assert_eq!(
            finish(led, true),
            ["r", "g", "b", "zero", "zero"],
            "у LED колесо — макроси, блакитний — світлодіод"
        );
        assert_eq!(finish(ch(&["dim", "dim"]), true), ["w", "w"], "диммерний блок — білі сегменти");
        assert_eq!(finish(ch(&["dim"]), false), ["dim"], "димова машина — не світло");
        assert!(!is_light("Hazer", "JEM K1"));
        assert_eq!(program_name("Sound active program 3"), "Від звуку 3");
        assert_eq!(program_name("ColorJump"), "Стрибок кольорів");
        assert_eq!(program_name("Sound-active program"), "Від звуку");
        assert_eq!(program_name("White 2"), "Білий 2");
        assert_eq!(program_name("Congo Blue"), "Congo Blue", "назви фільтрів — як на приладі");
        assert_eq!(program_name("Auto Show"), "Авто");
        assert_eq!(program_name("Program Selection"), "Program Selection", "не номер — назва лишається");
        let progs = vec![
            (0, 'e', None, "Off".into()),
            (60, 'c', Some("ff0000".into()), "Червоний".into()),
            (120, 's', None, "Від звуку".into()),
        ];
        assert_eq!(macro_role("zero", progs.clone()).as_deref(), Some("macro:0;60:c:ff0000:Червоний;120:s::Від звуку"));
        assert_eq!(macro_role("strobe", progs), None, "канал без значення «без програми» — не пресети");
        let mut rgb = ch(&["r", "g", "b", "speed"]);
        rgb.push(Chan { progs: Some("macro:0;1:e::А;2:e::Б".into()), ..Chan::new("zero".into()) });
        assert_eq!(finish(rgb, true)[3..], ["speed", "macro:0;1:e::А;2:e::Б"]);
        assert_eq!(finish(ch(&["r", "g", "b", "speed"]), true)[3], "zero", "швидкість без програм — нуль");
        assert_eq!(named_color("Congo Blue 181"), Some("3a00a8"));
    }

    #[test]
    fn types() {
        let modes: Modes = vec![("3ch".into(), vec!["r".into(), "g".into(), "b".into()])];
        assert_eq!(fixture_type("Color Changer", "LED Bar 240", &modes), "bar");
        assert_eq!(fixture_type("Other", "LED Panel", &modes), "matrix");
        assert_eq!(fixture_type("Moving Head", "Spot", &modes), "head");
        assert_eq!(norm("ADJ Mega-Bar"), "adjmegabar");
    }
}
