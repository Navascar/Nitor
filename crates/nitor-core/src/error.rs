use crate::t;
use std::fmt;

/// Помилка дії користувача або даних: `text` — мовою інтерфейсу (його показує інтерфейс),
/// `log` — англійською для журналу.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub text: String,
    pub log: String,
}

impl Error {
    /// Текст, однаковий для показу й журналу (системний, назва порту тощо).
    pub fn msg(s: impl Into<String>) -> Error {
        let text = s.into();
        Error { log: text.clone(), text }
    }

    /// `f` обчислюється двічі: мовою інтерфейсу й англійською.
    pub fn new(f: impl Fn() -> String) -> Error {
        Error { text: f(), log: crate::i18n::english(&f) }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::new(|| io_text(&e))
    }
}

/// Текст системної помилки українською (англійський текст ОС — лише для невідомих випадків).
pub fn io_text(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    let t = match e.kind() {
        K::NotFound => t!("не знайдено"),
        K::PermissionDenied => t!("немає доступу"),
        K::AlreadyExists => t!("вже існує"),
        K::AddrInUse => t!("адресу вже зайнято іншою програмою"),
        K::AddrNotAvailable => t!("адреса недоступна на цьому комп'ютері"),
        K::ConnectionRefused => t!("з'єднання відхилено"),
        K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe => t!("з'єднання розірвано"),
        K::NotConnected => t!("немає з'єднання"),
        K::NetworkUnreachable => t!("мережа недоступна"),
        K::HostUnreachable => t!("вузол мережі недоступний"),
        K::TimedOut => t!("пристрій не відповідає"),
        K::InvalidInput => t!("неправильні параметри"),
        K::InvalidData => t!("пошкоджені дані"),
        K::UnexpectedEof => t!("файл обрізаний"),
        K::StorageFull => t!("на диску немає місця"),
        K::ReadOnlyFilesystem => t!("диск лише для читання"),
        K::OutOfMemory => t!("недостатньо пам'яті"),
        _ => return e.to_string(),
    };
    t.to_string()
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::msg(e.to_string())
    }
}

/// `bail!("текст {}", x)` — повернути помилку з функції.
#[macro_export]
macro_rules! bail {
    ($($arg:tt)*) => { return Err($crate::Error::new(|| format!($($arg)*))) };
}

/// Створити помилку без виходу з функції.
#[macro_export]
macro_rules! err {
    ($($arg:tt)*) => { $crate::Error::new(|| format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_text_is_english() {
        let e = crate::err!("{}: {}", "COM3", crate::t!("сокет закрито"));
        assert_eq!((e.text.as_str(), e.log.as_str()), ("COM3: сокет закрито", "COM3: socket closed"));
    }
}
