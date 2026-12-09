//! Оновлення з GitHub Releases: перевірка під час запуску й далі щогодини (без мережі — кожні
//! 10 хвилин), завантаження `Nitor-Setup.exe` і тихе встановлення поверх. Інсталятор чекає, поки
//! програма завершиться, замінює файли й запускає нову версію. Світло під час оновлення не гасне.
//! Інсталятор запускається лише з дійсним підписом `Nitor-Setup.exe.sig` (Ed25519 над SHA-256 файлу):
//! без нього підмінений реліз чи зламаний обліковий запис GitHub не встановить чужу програму.

use nitor_core::t;
use sha2::Digest;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const ASSET_NAME: &str = "Nitor-Setup.exe";
/// Відкритий ключ підпису оновлень (64 hex-символи). Секретна пара — секрет GitHub `NITOR_SIGN_KEY`;
/// `release.yml` не випустить реліз, якщо вони не збігаються.
const SIGN_KEY_HEX: &str = include_str!("../../../assets/update-key.hex");
pub const CHECK_INTERVAL: Duration = Duration::from_secs(3600);
pub const OFFLINE_RETRY: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Installing,
    /// інсталятор запущено — програма завершується
    Restarting,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateInfo {
    pub status: Status,
    /// Перевірка завершилась (будь-як): вікно запуску чекає саме на це.
    pub checked: bool,
    pub available: bool,
    pub current: String,
    pub latest: String,
    pub notes: String,
    pub url: Option<String>,
    pub page: String,
    pub error: String,
    pub progress: String,
    /// Чому автооновлення недоступне.
    pub blocked: Option<String>,
    pub offline: bool,
}

/// Перші три числа версії: «v2.10.1» → [2, 10, 1].
pub fn parse_version(v: &str) -> Vec<u64> {
    let nums: Vec<u64> = v
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(3)
        .filter_map(|s| s.parse().ok())
        .collect();
    if nums.is_empty() { vec![0] } else { nums }
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

/// Що нового — коротко, без markdown (для вікна запуску).
pub fn short_notes(notes: &str, limit: usize) -> String {
    let lines: Vec<String> = notes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).or_else(|| l.strip_prefix('-')) {
            Some(rest) => format!("• {}", rest.trim_start()),
            None => l.to_string(),
        })
        .collect();
    let mut out = lines.iter().take(limit).cloned().collect::<Vec<_>>().join("\n");
    if lines.len() > limit {
        out.push_str("\n…");
    }
    out
}

/// Відсоток із тексту прогресу («Завантаження… 42%»).
pub fn progress_percent(text: &str) -> Option<u32> {
    let i = text.find('%')?;
    let digits: String = text[..i].trim_end().chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    let n: u32 = digits.chars().rev().collect::<String>().parse().ok()?;
    Some(n.min(100))
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(timeout)
        .try_proxy_from_env(true)
        .user_agent(&format!("Nitor/{}", nitor_core::VERSION))
        .build()
}

struct Release {
    latest: String,
    notes: String,
    url: Option<String>,
    page: String,
}

enum CheckError {
    Offline(String),
    Other(String),
}

fn fetch_release() -> Result<Release, CheckError> {
    // перевірка вікна запуску: `NITOR_UPDATE_API` — файл з відповіддю GitHub замість мережі
    let text = match std::env::var_os("NITOR_UPDATE_API") {
        Some(path) => std::fs::read_to_string(path).map_err(|e| CheckError::Other(e.to_string()))?,
        None => fetch_latest_json()?,
    };
    parse_release(text.trim_start_matches('\u{feff}')) // файл з PowerShell може мати BOM
}

/// Відповідь GitHub про останній реліз (`{}` — релізів ще немає).
fn fetch_latest_json() -> Result<String, CheckError> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", nitor_core::GITHUB_REPO);
    let resp = agent(Duration::from_secs(15)).get(&url).set("Accept", "application/vnd.github+json").call();
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Transport(t)) => return Err(CheckError::Offline(t.to_string())),
        Err(ureq::Error::Status(404, _)) => return Ok("{}".into()),
        Err(e) => return Err(CheckError::Other(e.to_string())),
    };
    resp.into_string().map_err(|e| CheckError::Other(e.to_string()))
}

fn parse_release(text: &str) -> Result<Release, CheckError> {
    let rel: serde_json::Value = serde_json::from_str(text).map_err(|e| CheckError::Other(e.to_string()))?;
    let latest = rel["tag_name"].as_str().unwrap_or("").trim_start_matches(['v', 'V']).to_string();
    let url = rel["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"] == ASSET_NAME))
        .and_then(|x| x["browser_download_url"].as_str())
        .map(String::from);
    let notes: String = rel["body"].as_str().unwrap_or("").trim().chars().take(4000).collect();
    let page = rel["html_url"].as_str().unwrap_or("").to_string();
    Ok(Release { latest, notes, url, page })
}

/// Тека, куди встановлено програму (там, де лежить nitor.exe).
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from))
}

/// `None` — можна оновлюватись; інакше пояснення, чому ні.
pub fn can_self_update() -> Option<String> {
    // для перевірки вікна запуску й CI: вважати, що оновлення можна встановити
    if std::env::var_os("NITOR_UPDATE_ALLOW").is_some() {
        return None;
    }
    if !cfg!(windows) {
        return Some(t!("автооновлення доступне лише у версії для Windows").into());
    }
    let dir = exe_dir()?;
    // тека встановлення може бути вибрана в інсталяторі; без запису — тека даних, як раніше
    let installed = crate::winshell::installed_dir().unwrap_or_else(crate::paths::app_dir);
    let same = dir.canonicalize().ok() == installed.canonicalize().ok();
    if !same {
        return Some(t!("програму запущено не з теки встановлення — оновіть її інсталятором").into());
    }
    let probe = dir.join(".write-test");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(probe);
            None
        }
        Err(_) => Some(t!("немає прав на запис у {dir}", dir = dir.display())),
    }
}

#[derive(Default)]
struct Signals {
    check_now: bool,
}

#[derive(Clone)]
pub struct Updater {
    state: Arc<Mutex<UpdateInfo>>,
    wake: Arc<(Mutex<Signals>, Condvar)>,
}

impl Updater {
    pub fn new() -> Updater {
        let info = UpdateInfo {
            current: nitor_core::VERSION.into(),
            page: format!("https://github.com/{}/releases", nitor_core::GITHUB_REPO),
            ..Default::default()
        };
        Updater { state: Arc::new(Mutex::new(info)), wake: Arc::new((Mutex::new(Signals::default()), Condvar::new())) }
    }

    /// Фонова перевірка: одразу під час запуску, далі щогодини (без мережі — частіше).
    pub fn start(&self) {
        if std::env::var_os("NITOR_NO_UPDATE").is_some() {
            let mut s = self.state.lock().unwrap();
            s.checked = true;
            return;
        }
        let me = self.clone();
        let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
            loop {
                me.check_blocking();
                let wait = if me.info().offline { OFFLINE_RETRY } else { CHECK_INTERVAL };
                let (lock, cv) = &*me.wake;
                let g = lock.lock().unwrap();
                let (mut g, _) = cv.wait_timeout_while(g, wait, |s| !s.check_now).unwrap();
                g.check_now = false;
            }
        });
    }

    pub fn info(&self) -> UpdateInfo {
        self.state.lock().unwrap().clone()
    }

    fn set(&self, f: impl FnOnce(&mut UpdateInfo)) {
        f(&mut self.state.lock().unwrap());
    }

    /// Перевірити зараз (кнопка «Перевірити оновлення»).
    pub fn check(&self) {
        let (lock, cv) = &*self.wake;
        lock.lock().unwrap().check_now = true;
        cv.notify_all();
    }

    fn check_blocking(&self) {
        {
            let mut s = self.state.lock().unwrap();
            if matches!(s.status, Status::Checking | Status::Installing | Status::Restarting) {
                return;
            }
            s.status = Status::Checking;
            s.error.clear();
        }
        let result = fetch_release();
        let blocked = can_self_update();
        self.set(|s| {
            // поки йшла перевірка, могло початися встановлення — його стан не перезаписуємо
            if s.status == Status::Checking {
                s.status = Status::Idle;
            }
            s.checked = true;
            match result {
                Ok(r) => {
                    s.offline = false;
                    s.available = !r.latest.is_empty() && is_newer(&r.latest, &s.current) && r.url.is_some();
                    s.latest = r.latest;
                    s.notes = r.notes;
                    if !matches!(s.status, Status::Installing | Status::Restarting) {
                        s.url = r.url;
                    }
                    if !r.page.is_empty() {
                        s.page = r.page;
                    }
                    s.blocked = blocked;
                }
                Err(CheckError::Offline(e)) => {
                    log::info!("No internet connection, update check postponed ({e})");
                    s.offline = true;
                    s.error = t!("Немає підключення до інтернету").into();
                }
                Err(CheckError::Other(e)) => {
                    log::warn!("Update check failed: {e}");
                    s.error = t!("Не вдалося перевірити оновлення: {e}", e = e);
                }
            }
        });
    }

    /// Завантажити й запустити інсталятор нової версії.
    pub fn apply(&self) {
        let url = {
            let mut s = self.state.lock().unwrap();
            if !s.available || matches!(s.status, Status::Installing | Status::Restarting) {
                return;
            }
            let Some(url) = s.url.clone() else { return };
            s.status = Status::Installing;
            s.error.clear();
            s.progress = t!("Підготовка…").into();
            url
        };
        let me = self.clone();
        let _ = std::thread::Builder::new().name("update-install".into()).spawn(move || match me.install(&url) {
            Ok(()) => me.set(|s| {
                s.status = Status::Restarting;
                s.progress = t!("Перезапуск…").into();
            }),
            Err(e) => {
                log::error!("Update failed: {}", e.log);
                me.set(|s| {
                    s.status = Status::Idle;
                    s.error = t!("Оновлення не вдалося: {e}", e = e);
                });
            }
        });
    }

    fn install(&self, url: &str) -> nitor_core::Result<()> {
        if let Some(reason) = can_self_update() {
            return Err(reason.into());
        }
        self.set(|s| s.progress = t!("Завантаження…").into());
        // підпис лежить у релізі поруч: …/download/vX/Nitor-Setup.exe.sig
        let mut sig = vec![];
        agent(Duration::from_secs(30))
            .get(&format!("{url}.sig"))
            .call()
            .map_err(|e| nitor_core::Error::new(|| t!("не вдалося завантажити підпис оновлення: {e}", e = e)))?
            .into_reader()
            .take(1024)
            .read_to_end(&mut sig)
            .map_err(|e| e.to_string())?;
        let resp = agent(Duration::from_secs(300)).get(url).call().map_err(|e| e.to_string())?;
        let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let path = std::env::temp_dir().join(format!("Nitor-Setup-{}.exe", self.info().latest));
        let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        let mut reader = resp.into_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        let mut hash = sha2::Sha256::new();
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| e.to_string())?;
            hash.update(&buf[..n]);
            done += n as u64;
            if let Some(pct) = (done * 100).checked_div(total) {
                self.set(|s| s.progress = t!("Завантаження… {pct}%", pct = pct));
            }
        }
        drop(file);
        if total > 0 && done != total {
            return Err(nitor_core::Error::new(|| t!("файл оновлення завантажено не повністю").into()));
        }
        if let Err(e) = verify(SIGN_KEY_HEX, &hash.finalize().into(), &sig) {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        self.set(|s| s.progress = t!("Встановлення…").into());
        // інсталятор дочекається завершення цієї програми, замінить файли й запустить нову версію
        std::process::Command::new(&path)
            .args(["/update", "--wait-pid", &std::process::id().to_string()])
            .spawn()
            .map_err(|e| nitor_core::Error::new(|| t!("не вдалося запустити інсталятор: {e}", e = e)))?;
        Ok(())
    }
}

/// Чи підписано файл (його SHA-256) секретним ключем до відкритого `key_hex`.
fn verify(key_hex: &str, digest: &[u8; 32], sig: &[u8]) -> nitor_core::Result<()> {
    use nitor_core::Error;
    let key_hex = key_hex.trim();
    let key: Option<[u8; 32]> = (key_hex.len() == 64)
        .then(|| (0..32).map(|i| u8::from_str_radix(key_hex.get(2 * i..2 * i + 2)?, 16).ok()).collect())
        .flatten()
        .and_then(|v: Vec<u8>| v.try_into().ok());
    let key = key.ok_or_else(|| {
        Error::new(|| {
            t!("у цій версії немає ключа перевірки оновлень — встановіть нову версію зі сторінки релізів").into()
        })
    })?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key)
        .map_err(|_| Error::new(|| t!("неправильний ключ перевірки оновлень").into()))?;
    let sig = ed25519_dalek::Signature::from_slice(sig)
        .map_err(|_| Error::new(|| t!("пошкоджений підпис оновлення").into()))?;
    key.verify_strict(digest, &sig)
        .map_err(|_| Error::new(|| t!("підпис оновлення не збігається — файл не від Nitor, його не запущено").into()))
}

/// Що показувати вікну запуску.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplashPhase {
    Checking,
    Update,
    Installing,
    Failed,
    Open,
}

/// Довше за це на перевірку оновлень не чекаємо (повільний інтернет).
pub const CHECK_WAIT_S: f64 = 20.0;

/// Рішення вікна запуску: `waited_s` — скільки секунд вікно вже відкрите;
/// `requested` — користувач натиснув «Оновити».
pub fn decide(u: &UpdateInfo, waited_s: f64, requested: bool) -> SplashPhase {
    if matches!(u.status, Status::Installing | Status::Restarting) {
        return SplashPhase::Installing;
    }
    if requested {
        return if u.error.is_empty() { SplashPhase::Installing } else { SplashPhase::Failed };
    }
    if !u.checked && waited_s < CHECK_WAIT_S {
        return SplashPhase::Checking;
    }
    if u.available && u.blocked.is_none() {
        return SplashPhase::Update;
    }
    SplashPhase::Open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature() {
        // підписано так само, як у release.yml: openssl pkeyutl -sign -rawin над SHA-256 файлу (тестовий ключ)
        let key = "a06aa842e7df6f9c72399014a4e13e4457b38407a660fabfd68ae1be12b08257";
        let sig: Vec<u8> = (0..64).map(|i| u8::from_str_radix(&"967c1edb64b231fc2edf4c10be8cce7551dff99c2b31ea255e9ab158e889d1894abedbe7b360aee230d0b0695ddebcb7ca44b2ae28758ffcfa512c4401c1750a"[2 * i..2 * i + 2], 16).unwrap()).collect();
        let digest = |b: &[u8]| -> [u8; 32] { sha2::Sha256::digest(b).into() };
        assert_eq!(verify(key, &digest(b"Nitor test installer"), &sig), Ok(()));
        assert!(verify(key, &digest(b"Nitor test installer!"), &sig).is_err(), "інший файл");
        assert!(verify(key, &digest(b"Nitor test installer"), &sig[..63]).is_err(), "обрізаний підпис");
        assert!(verify("", &digest(b"Nitor test installer"), &sig).is_err(), "немає ключа");
    }

    #[test]
    fn versions() {
        assert!(is_newer("2.0.1", "2.0.0"));
        assert!(is_newer("v2.10.0", "2.9.9"));
        assert!(!is_newer("2.0.0", "2.0.0"));
        assert!(!is_newer("1.26.9", "2.0.0"));
        assert!(!is_newer("", "2.0.0"));
        assert_eq!(parse_version("v1.2.3-beta"), vec![1, 2, 3]);
    }

    fn upd() -> UpdateInfo {
        UpdateInfo { checked: true, current: "2.0.0".into(), ..Default::default() }
    }

    #[test]
    fn startup_flow() {
        let mut u = upd();
        u.checked = false;
        assert_eq!(decide(&u, 1.0, false), SplashPhase::Checking);
        assert_eq!(decide(&u, CHECK_WAIT_S + 1.0, false), SplashPhase::Open, "повільний інтернет — не тримаємо");
        assert_eq!(decide(&upd(), 0.0, false), SplashPhase::Open);
        let offline = UpdateInfo { offline: true, error: "Немає підключення".into(), ..upd() };
        assert_eq!(decide(&offline, 0.0, false), SplashPhase::Open);
    }

    #[test]
    fn update_is_required() {
        let u = UpdateInfo { available: true, latest: "9.9.9".into(), ..upd() };
        assert_eq!(decide(&u, 0.0, false), SplashPhase::Update);
        let blocked = UpdateInfo { blocked: Some("немає прав".into()), ..u.clone() };
        assert_eq!(decide(&blocked, 0.0, false), SplashPhase::Open);
        assert_eq!(decide(&u, 0.0, true), SplashPhase::Installing);
        assert_eq!(decide(&UpdateInfo { status: Status::Installing, ..u.clone() }, 0.0, true), SplashPhase::Installing);
        let failed = UpdateInfo { error: "Оновлення не вдалося: мережа".into(), ..u };
        assert_eq!(decide(&failed, 0.0, true), SplashPhase::Failed);
    }

    #[test]
    fn text_helpers() {
        assert_eq!(progress_percent("Завантаження… 42%"), Some(42));
        assert_eq!(progress_percent("Підготовка…"), None);
        assert_eq!(short_notes("## 1.0\n- Перше\n- Друге\n* Третє", 6), "• Перше\n• Друге\n• Третє");
        let many: String = (0..10).map(|i| format!("- {i}\n")).collect();
        assert!(short_notes(&many, 2).ends_with('…'));
    }
}
