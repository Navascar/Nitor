//! Мова інтерфейсу. Ключ перекладу — сам український текст: `t!("Скасувати")`.
//! Переклади лежать у `crates/nitor-core/lang/<мова>/*.tsv` (рядок `український\tпереклад`,
//! `\n` і `\t` — екрановані); `tests/i18n.rs` перевіряє, що кожен `t!` має переклад.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Uk,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Uk, Lang::En];

    /// Код для `config.json` (`prefs.language`).
    pub fn code(self) -> &'static str {
        match self {
            Lang::Uk => "uk",
            Lang::En => "en",
        }
    }

    /// Назва мови нею самою — не перекладається.
    pub fn name(self) -> &'static str {
        match self {
            Lang::Uk => "Українська",
            Lang::En => "English",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code() == code)
    }

    /// Мова з тегу системи (`uk-UA`, `uk_UA.UTF-8`, `en-US`): українська — українська, решта — англійська.
    pub fn from_locale(tag: &str) -> Lang {
        let primary = tag.split(['-', '_', '.']).next().unwrap_or("").to_ascii_lowercase();
        Lang::from_code(&primary).unwrap_or(Lang::En)
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if FORCE_EN.with(|f| f.get()) || LANG.load(Ordering::Relaxed) == Lang::En as u8 { Lang::En } else { Lang::Uk }
}

thread_local! {
    static FORCE_EN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Виконує `f` англійською лише в цьому потоці — для журналу, який завжди англійською.
pub fn english<R>(f: impl FnOnce() -> R) -> R {
    let was = FORCE_EN.with(|c| c.replace(true));
    let r = f();
    FORCE_EN.with(|c| c.set(was));
    r
}

/// Мова системи поза Windows (змінні `LC_ALL`, `LC_MESSAGES`, `LANG`); у Windows її дає `winshell`/`sys`.
pub fn env_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

static EN: &str = include_str!(concat!(env!("OUT_DIR"), "/en.tsv"));

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// Пари `український → переклад` з тексту таблиці (без порожніх рядків і `#`-коментарів).
pub fn parse_table(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, v)| (unescape(k), unescape(v)))
        .collect()
}

/// Таблиця англійської (для перевірок).
pub fn en_table() -> &'static str {
    EN
}

fn en() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    // рядки живуть до кінця програми, тож їх можна «відпустити» один раз
    MAP.get_or_init(|| {
        parse_table(EN)
            .into_iter()
            .map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str())))
            .collect()
    })
}

/// Переклад українського тексту на поточну мову; без перекладу — сам текст.
/// Однаковий український текст з різним змістом розрізняє підказка після `|`: `t!("Скасувати|дія")` —
/// українською «Скасувати», англійською — переклад ключа `Скасувати|дія` (Undo, а не Cancel).
pub fn tr(uk: &'static str) -> &'static str {
    let plain = uk.split_once('|').map_or(uk, |(a, _)| a);
    match lang() {
        Lang::Uk => plain,
        Lang::En => en().get(uk).copied().unwrap_or(plain),
    }
}

/// Форма слова за числом: `plural(n, t!("режим"), t!("режими"), t!("режимів"))`.
/// Англійська: `one` для 1, інакше `many`.
pub fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    if lang() == Lang::En {
        return if n == 1 { one } else { many };
    }
    let (d, h) = (n % 10, n % 100);
    if d == 1 && h != 11 {
        one
    } else if (2..=4).contains(&d) && !(12..=14).contains(&h) {
        few
    } else {
        many
    }
}

/// `t!("Скасувати")` — `&'static str` поточною мовою.
/// `t!("Видалити {n} приладів?", n = count)` — `String`: `{n}` замінюється на `count` (через `Display`).
#[macro_export]
macro_rules! t {
    ($s:literal) => {
        $crate::i18n::tr($s)
    };
    ($s:literal, $($k:ident = $v:expr),+ $(,)?) => {{
        let mut s = $crate::i18n::tr($s).to_string();
        $( s = s.replace(concat!("{", stringify!($k), "}"), &($v).to_string()); )+
        s
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_and_plural() {
        assert_eq!(Lang::from_locale("uk-UA"), Lang::Uk);
        assert_eq!(Lang::from_locale("uk_UA.UTF-8"), Lang::Uk);
        assert_eq!(Lang::from_locale("de-DE"), Lang::En);
        assert_eq!(plural(22, "a", "b", "c"), "b");
        assert_eq!(english(lang), Lang::En);
        assert_eq!(parse_table("# x\nа\\nб\tc\\td\n"), vec![("а\nб".into(), "c\td".into())]);
    }
}
