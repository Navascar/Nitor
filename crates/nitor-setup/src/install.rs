//! Файлові операції встановлення й видалення (без вікон і без Windows API — перевіряються тестами).

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use nitor_core::userdata::{self, Part};

pub const APP_EXE: &str = "nitor.exe";
pub const UNINSTALL_EXE: &str = "Uninstall.exe";
pub const LICENSES: &str = "THIRD_PARTY_LICENSES.md";
pub const LICENSES_TEXT: &str = include_str!("../../../THIRD_PARTY_LICENSES.md");

/// Стиснена програма, вкладена під час збирання.
static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

pub fn payload() -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(PAYLOAD).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.is_empty() {
        return Err("це збірка інсталятора без програми".into());
    }
    Ok(out)
}

/// Розмір програми після встановлення, КБ (для «Параметри → Програми»).
pub fn installed_size_kb(app: &[u8]) -> u32 {
    ((app.len() + LICENSES_TEXT.len()) / 1024) as u32 + 1
}

/// Записує файл через тимчасовий і перейменування (запущений exe можна перейменувати, але не перезаписати).
fn write_replace(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
    if path.exists() {
        let old = path.with_extension("old");
        let _ = std::fs::remove_file(&old);
        if std::fs::rename(path, &old).is_ok() {
            let _ = std::fs::remove_file(&old);
        }
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Копіює програму, деінсталятор (копію `setup`) і ліцензії в теку програми.
pub fn install_files(app_dir: &Path, app: &[u8], setup: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(app_dir).map_err(|e| format!("{}: {e}", app_dir.display()))?;
    write_replace(&app_dir.join(APP_EXE), app)?;
    write_replace(&app_dir.join(UNINSTALL_EXE), setup)?;
    write_replace(&app_dir.join(LICENSES), LICENSES_TEXT.as_bytes())?;
    Ok(())
}

/// Що видалити разом із програмою.
#[derive(Clone, Debug, PartialEq)]
pub enum Removal {
    /// Лише програму: сцени, прилади й налаштування лишаються.
    ProgramOnly,
    /// Програму й вибрані частини даних.
    WithData(BTreeSet<Part>),
}

/// Підсумок видалення.
#[derive(Debug, Default)]
pub struct Removed {
    /// Файл налаштувань лишився (з невидаленими частинами).
    pub data_kept: bool,
    pub failed: Vec<PathBuf>,
}

/// Видаляє програму з теки `app_dir` і дані з `data_dir` (може бути тією самою текою).
/// Деінсталятор, що зараз працює (`except`), видаляється окремо.
pub fn uninstall_files(
    app_dir: &Path,
    data_dir: &Path,
    removal: &Removal,
    except: Option<&Path>,
) -> Result<Removed, String> {
    // захист: видаляємо лише теку, схожу на теку Nitor
    let looks_like = app_dir.join(APP_EXE).exists() || app_dir.join(UNINSTALL_EXE).exists();
    if !looks_like {
        return Err(format!("Тека {} не схожа на теку Nitor — її не видалено.", app_dir.display()));
    }
    let config = data_dir.join("config.json");
    let mut out = Removed::default();
    match removal {
        Removal::ProgramOnly => out.data_kept = config.exists(),
        Removal::WithData(parts) => {
            if !parts.is_empty() {
                let removed = userdata::apply(&config, parts).map_err(|e| format!("Дані не видалено: {e}"))?;
                out.data_kept = !removed;
            } else {
                out.data_kept = config.exists();
            }
        }
    }
    let keep_data = |name: &str| out.data_kept && (name == "config.json");
    let separate = !same_file(app_dir, data_dir);
    let dirs = if separate { vec![app_dir, data_dir] } else { vec![app_dir] };
    for dir in &dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if keep_data(&name) || except.is_some_and(|x| same_file(x, &p)) {
                continue;
            }
            // зіпсовані налаштування, відкладені вбік, — теж дані користувача
            if out.data_kept && name.starts_with("config.broken-") {
                continue;
            }
            // лише файли, які створює сам Nitor: тека могла виявитися чужою (переносний nitor.exe у «Завантаженнях»)
            if !ours(&name) || p.is_dir() {
                continue;
            }
            if std::fs::remove_file(&p).is_err() {
                out.failed.push(p);
            }
        }
    }
    if except.is_none() {
        // тека програми окремо від даних — порожня після видалення; тека даних — лише без даних
        if separate {
            let _ = std::fs::remove_dir(app_dir);
        }
        if !out.data_kept {
            let _ = std::fs::remove_dir(data_dir);
        }
    }
    Ok(out)
}

/// Програму перенесли з `old` у `new`: прибирає стару копію. Теки даних не торкається: вона може бути й новою текою.
pub fn remove_moved(old: &Path, new: &Path) -> Result<(), String> {
    if same_file(old, new) || !old.join(APP_EXE).exists() {
        return Ok(());
    }
    uninstall_files(old, old, &Removal::ProgramOnly, None).map(|_| ())
}

/// Файл, який кладе в теку програма чи інсталятор (з тимчасовими `.new`/`.old`, журналом і налаштуваннями).
fn ours(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let stem = n.rsplit_once('.').map_or(n.as_str(), |(s, _)| s);
    let installed = [APP_EXE, UNINSTALL_EXE, LICENSES].iter().any(|f| {
        let f = f.to_ascii_lowercase();
        n == f || f.rsplit_once('.').is_some_and(|(s, _)| s == stem && (n.ends_with(".new") || n.ends_with(".old")))
    });
    let data = ["config.json", "config.tmp", "nitor.log", "nitor.log.1", ".write-test"].contains(&n.as_str())
        || (n.starts_with("config.broken-") && n.ends_with(".json"));
    installed || data
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Новий рядок автозапуску, якщо `value` веде на `old` (стару копію) чи на файл, якого вже немає: на звільнений
/// шлях інший користувач комп'ютера міг би покласти свою програму. Параметри після шляху лишаються.
/// Автозапуск іншої наявної копії не чіпаємо (`None`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn moved_autostart(value: &str, old: &Path, new: &Path) -> Option<String> {
    let (exe, args) = match value.trim_start().strip_prefix('"') {
        Some(v) => v.split_once('"')?,
        None => value.split_at(value.to_ascii_lowercase().find(".exe")? + 4),
    };
    let exe = Path::new(exe.trim());
    let stale = exe.is_absolute() && (matches!(exe.try_exists(), Ok(false)) || same_file(exe, old));
    (stale && exe != new).then(|| format!("\"{}\"{args}", new.display()))
}

/// Текст «Дані залишено: сцени, прилади…» для вікна видалення.
pub fn kept_parts(removal: &Removal) -> Vec<&'static str> {
    match removal {
        Removal::ProgramOnly => vec![],
        Removal::WithData(parts) => Part::ALL.iter().filter(|p| !parts.contains(p)).map(|p| p.label()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(p, b"x").unwrap();
    }

    #[test]
    fn install_writes_files_and_replaces() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Nitor");
        install_files(&app, b"app-v1", b"setup").unwrap();
        install_files(&app, b"app-v2", b"setup2").unwrap();
        assert_eq!(std::fs::read(app.join(APP_EXE)).unwrap(), b"app-v2");
        assert_eq!(std::fs::read(app.join(UNINSTALL_EXE)).unwrap(), b"setup2");
        assert!(app.join(LICENSES).exists());
        assert!(!app.join("nitor.new").exists() && !app.join("nitor.old").exists());
    }

    #[test]
    fn autostart_follows_moved_program() {
        let d = tempfile::tempdir().unwrap();
        let exe = |dir: &str| d.path().join(dir).join(APP_EXE);
        let (old, new, other, gone) = (exe("old"), exe("new"), exe("other"), exe("gone"));
        [&old, &new, &other].into_iter().for_each(|p| touch(p));
        let q = |p: &Path, args: &str| format!("\"{}\"{args}", p.display());
        assert_eq!(moved_autostart(&q(&old, ""), &old, &new), Some(q(&new, "")));
        assert_eq!(moved_autostart(&q(&gone, " --config \"a b\""), &old, &new), Some(q(&new, " --config \"a b\"")));
        assert_eq!(moved_autostart(&format!("{} -v", gone.display()), &old, &new), Some(q(&new, " -v")), "без лапок");
        assert_eq!(moved_autostart(&q(&other, " -v"), &old, &new), None, "автозапуск іншої копії");
        assert_eq!(moved_autostart(&q(&new, ""), &old, &new), None);
        assert_eq!(moved_autostart("\"nitor.exe\"", &old, &new), None, "неповний шлях");
        assert_eq!(moved_autostart("", &old, &new), None);
    }

    /// Перенесення з власної теки назад у стандартну, де лежать і дані: щойно встановлене лишається.
    #[test]
    fn moving_into_data_folder_keeps_new_program() {
        let d = tempfile::tempdir().unwrap();
        let (old, data) = (d.path().join("old"), d.path().join("Nitor"));
        install_files(&old, b"a", b"s").unwrap();
        touch(&data.join("config.json"));
        install_files(&data, b"b", b"s").unwrap();
        remove_moved(&old, &data).unwrap();
        assert!(!old.exists());
        assert!(data.join(APP_EXE).exists() && data.join("config.json").exists());
        // та сама тека, записана інакше
        remove_moved(&data.join("..").join("Nitor"), &data).unwrap();
        assert!(data.join(APP_EXE).exists());
    }

    #[test]
    fn uninstall_program_only_keeps_data() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Nitor");
        install_files(&app, b"a", b"s").unwrap();
        touch(&app.join("config.json"));
        touch(&app.join("nitor.log"));
        let r = uninstall_files(&app, &app, &Removal::ProgramOnly, None).unwrap();
        assert!(r.data_kept && r.failed.is_empty());
        let left: Vec<String> =
            std::fs::read_dir(&app).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        assert_eq!(left, ["config.json"]);
    }

    #[test]
    fn uninstall_from_custom_folder_keeps_data_elsewhere() {
        let d = tempfile::tempdir().unwrap();
        let (app, data) = (d.path().join("Programs/Nitor"), d.path().join("Data/Nitor"));
        install_files(&app, b"a", b"s").unwrap();
        touch(&data.join("config.json"));
        let r = uninstall_files(&app, &data, &Removal::ProgramOnly, None).unwrap();
        assert!(r.data_kept && r.failed.is_empty());
        assert!(!app.exists() && data.join("config.json").exists());
    }

    #[test]
    fn uninstall_with_all_data_removes_folder() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Nitor");
        install_files(&app, b"a", b"s").unwrap();
        touch(&app.join("config.json"));
        let parts: BTreeSet<Part> = Part::ALL.into_iter().collect();
        let r = uninstall_files(&app, &app, &Removal::WithData(parts), None).unwrap();
        assert!(!r.data_kept);
        assert!(!app.exists());
    }

    #[test]
    fn uninstall_some_parts_keeps_rest() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Nitor");
        install_files(&app, b"a", b"s").unwrap();
        std::fs::write(
            app.join("config.json"),
            r#"{"version":2,"scenes":{"S":{"fixtures":{}}},"fixtures":[{"id":"a","name":"A","address":1,"profile":"RGB (3 кан.)"}]}"#,
        )
        .unwrap();
        let parts: BTreeSet<Part> = [Part::Scenes].into_iter().collect();
        let r = uninstall_files(&app, &app, &Removal::WithData(parts.clone()), None).unwrap();
        assert!(r.data_kept);
        let cfg = std::fs::read_to_string(app.join("config.json")).unwrap();
        assert!(!cfg.contains("\"scenes\"") && cfg.contains("fixtures"));
        assert_eq!(kept_parts(&Removal::WithData(parts)).len(), 4);
    }

    #[test]
    fn refuses_foreign_folder() {
        let d = tempfile::tempdir().unwrap();
        touch(&d.path().join("important.docx"));
        assert!(uninstall_files(d.path(), d.path(), &Removal::ProgramOnly, None).is_err());
        assert!(d.path().join("important.docx").exists());
    }

    #[test]
    fn uninstall_leaves_foreign_files() {
        // переносний nitor.exe у теці з чужими файлами: видаляється лише своє
        let d = tempfile::tempdir().unwrap();
        for f in ["nitor.exe", "nitor.log", "config.broken-1.json", "photo.jpg", "Docs/report.docx", "nitor.exe.bak"] {
            touch(&d.path().join(f));
        }
        let r = uninstall_files(d.path(), d.path(), &Removal::WithData(Part::ALL.into_iter().collect()), None).unwrap();
        assert!(r.failed.is_empty());
        let mut left: Vec<String> =
            std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        left.sort();
        assert_eq!(left, ["Docs", "nitor.exe.bak", "photo.jpg"]);
        assert!(ours("Uninstall.old") && ours("THIRD_PARTY_LICENSES.new") && ours("NITOR.EXE") && !ours("nitor.txt"));
    }

    #[test]
    fn running_uninstaller_is_skipped() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Nitor");
        install_files(&app, b"a", b"s").unwrap();
        let me = app.join(UNINSTALL_EXE);
        uninstall_files(&app, &app, &Removal::WithData(Part::ALL.into_iter().collect()), Some(&me)).unwrap();
        assert!(me.exists() && !app.join(APP_EXE).exists());
    }
}
