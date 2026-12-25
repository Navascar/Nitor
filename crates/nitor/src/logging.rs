//! Журнал `nitor.log` у теці програми (до 1 МБ, потім `nitor.log.1`).

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

struct FileLog {
    path: PathBuf,
    file: Mutex<Option<std::fs::File>>,
    level: log::LevelFilter,
}

const MAX: u64 = 1024 * 1024;
/// Найдовше повідомлення в байтах: один запис не має витісняти з журналу решту.
const MAX_MSG: usize = 2048;

/// Повідомлення одним рядком: чужий текст (назва з мережі) з новим рядком не підробить запис журналу.
fn one_line(msg: &str) -> String {
    let mut out = String::new();
    for c in msg.chars() {
        if out.len() >= MAX_MSG {
            out.push('…');
            break;
        }
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= self.level && (m.target().starts_with("nitor") || m.level() <= log::Level::Warn)
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let line = format!("{} [{}] {}: {}\n", secs, r.level(), r.target(), one_line(&r.args().to_string()));
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
        let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if f.as_ref().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() > MAX) {
            *f = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
        }
        if f.is_none() {
            *f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).ok();
        }
        if let Some(file) = f.as_mut() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

pub fn init(path: PathBuf, verbose: bool) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let level = if verbose { log::LevelFilter::Debug } else { log::LevelFilter::Info };
    let logger = Box::leak(Box::new(FileLog { path, file: Mutex::new(None), level }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Log;

    #[test]
    fn message_stays_one_short_line() {
        let path = std::env::temp_dir().join(format!("nitor-log-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let l = FileLog { path: path.clone(), file: Mutex::new(None), level: log::LevelFilter::Info };
        let write = |m: &str| {
            l.log(&log::Record::builder().level(log::Level::Warn).target("nitor").args(format_args!("{m}")).build())
        };
        write("сцену «x\r\n1 [INFO] nitor: y\u{85}\u{2028}» не знайдено: C:\\Nitor, зв'язок");
        write(&"\n".repeat(16 * 1024));
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let lines: Vec<_> = text.split_terminator('\n').collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(
            lines[0].ends_with(r"сцену «x\r\n1 [INFO] nitor: y\u{85}\u{2028}» не знайдено: C:\Nitor, зв'язок"),
            "{text}"
        );
        assert!(lines[1].len() < MAX_MSG + 100 && lines[1].ends_with('…'));
    }
}
