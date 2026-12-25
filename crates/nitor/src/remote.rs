//! Пульт з телефона: невелика вебсторінка в локальній мережі. Вхід — за PIN режиму оператора;
//! на телефоні те саме, що в режимі оператора: сцени, кольори палітри, групи, майстер, «Очистити»,
//! Blackout і «Спалах». Сторінка генерується тут; JavaScript — лише утримання «Спалаху» й повзунок.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use nitor_core::engine::{FlashSource, StaticSource};
use nitor_core::{Command, Rgb};

use crate::core::Core;

/// Порт пульта за замовчуванням.
pub const PORT: u16 = 8820;
/// Пульт приймає PIN лише від стількох цифр: коротший підбирають мережею за дні чи тижні (режим оператора — від 4).
const PIN_MIN: usize = 6;
/// Невдалих спроб PIN з одного пристрою до паузи.
const TRIES: u32 = 5;
/// Невдалих спроб з усіх пристроїв разом за `ALL_WINDOW` до спільної паузи такої ж довжини.
const ALL_TRIES: u32 = 30;
const ALL_WINDOW: Duration = Duration::from_secs(900);
/// Одночасних з'єднань: усіх і з одного пристрою (браузер відкриває кілька про запас).
const MAX_CONNS: usize = 64;
const MAX_PER_IP: usize = 8;
/// Увесь запит має прийти за цей час: повільний пристрій не тримає пульт (і вимкнення «Спалаху»).
const REQ_TIME: Duration = Duration::from_secs(3);
/// Якщо телефон загубив зв'язок посеред «Спалаху», світло повертається саме.
const FLASH_MAX: Duration = Duration::from_secs(20);

pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start(core: Core, port: u16) -> Result<Server, String> {
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => "зайнятий іншою програмою — виберіть інший".to_string(),
            _ => nitor_core::error::io_text(&e),
        })?;
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel::<Job>();
        let s = stop.clone();
        std::thread::Builder::new()
            .name("remote-accept".into())
            .spawn(move || accept(&listener, &tx, &s))
            .map_err(|e| e.to_string())?;
        // вже тут: якщо другий потік не запуститься, Drop зупинить перший і звільнить порт
        let server = Server { port, stop };
        let s = server.stop.clone();
        std::thread::Builder::new()
            .name("remote".into())
            .spawn(move || serve(&rx, &core, &s))
            .map_err(|e| e.to_string())?;
        log::info!("Пульт з телефона: порт {port}");
        Ok(server)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // accept() чекає без тайм-ауту: з'єднання із собою будить його, і порт звільняється. Не вдалося через повну
        // чергу — його розбудять з'єднання з цієї черги.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_millis(200));
    }
}

/// Захист від підбору PIN. Рахунок окремий для кожного пристрою, щоб один не закривав вхід іншим; спільна межа
/// стримує підбір з багатьох адрес (один пристрій через власні паузи до неї не доходить).
#[derive(Default)]
struct Guard {
    devices: HashMap<IpAddr, Tries>,
    /// Невдалі спроби всіх пристроїв і коли почався їхній рахунок.
    all: u32,
    since: Option<Instant>,
    all_until: Option<Instant>,
}

#[derive(Default)]
struct Tries {
    fails: u32,
    /// Скільки разів поспіль вхід закривався: кожна наступна пауза довша.
    lockouts: u32,
    until: Option<Instant>,
}

impl Guard {
    /// Скільки ще чекати цьому пристрою; `None` — можна пробувати.
    fn wait(&self, ip: IpAddr, now: Instant) -> Option<Duration> {
        let until = self.devices.get(&ip).and_then(|d| d.until).max(self.all_until)?;
        (until > now).then(|| until - now)
    }

    fn fail(&mut self, ip: IpAddr, now: Instant) {
        let d = self.devices.entry(ip).or_default();
        d.fails += 1;
        if d.fails >= TRIES {
            d.fails = 0;
            d.until = Some(now + lock_time(d.lockouts));
            d.lockouts += 1;
        }
        if self.since.is_none_or(|t| now - t > ALL_WINDOW) {
            self.since = Some(now);
            self.all = 0;
        }
        self.all += 1;
        if self.all >= ALL_TRIES {
            self.all = 0;
            self.all_until = Some(now + ALL_WINDOW);
        }
    }

    fn ok(&mut self, ip: IpAddr) {
        self.devices.remove(&ip);
    }
}

/// Стан пульта: сесії телефонів, захист від підбору PIN, вибрані прилади, «Спалах».
#[derive(Default)]
struct State {
    sessions: Vec<String>,
    guard: Guard,
    /// PIN, за яким увійшли сесії: новий PIN виходить з усіх телефонів.
    pin: Option<String>,
    sel: Vec<String>,
    flash_until: Option<Instant>,
}

/// Місце з'єднання; зайняте, поки живі копії його `Arc`.
#[derive(Default)]
struct Slot {
    /// Запит уже прочитано: таке з'єднання не витісняємо.
    read: AtomicBool,
    evicted: AtomicBool,
}

/// Прочитаний запит чекає на відповідь; `Arc` — зайняте місце пристрою.
type Job = (TcpStream, IpAddr, Req, Arc<Slot>);

/// Чи є місце для ще одного з'єднання з `ip`. Коли зайнято всі, найдавніше з'єднання без запиту поступається:
/// телефон надсилає запит одразу, а мовчазні з'єднання з кількох адрес інакше закрили б йому пульт.
fn has_room(open: &[(IpAddr, Arc<Slot>)], ip: IpAddr) -> bool {
    // витіснені теж рахуємо, поки їхні потоки не завершилися: інакше потоків могло б стати скільки завгодно
    if open.iter().filter(|(i, _)| *i == ip).count() >= MAX_PER_IP {
        return false;
    }
    let mut live = open.iter().map(|(_, s)| s).filter(|s| !s.evicted.load(Ordering::Relaxed));
    if live.clone().count() < MAX_CONNS {
        return true;
    }
    let silent = live.find(|s| !s.read.load(Ordering::Relaxed));
    silent.inspect(|s| s.evicted.store(true, Ordering::Relaxed)).is_some()
}

/// Приймає з'єднання у власному потоці без пауз: зайві відкидаються одразу й не накопичуються в черзі системи,
/// де вони витісняли б з'єднання телефона.
fn accept(listener: &TcpListener, tx: &Sender<Job>, stop: &AtomicBool) {
    let mut open: Vec<(IpAddr, Arc<Slot>)> = vec![];
    while !stop.load(Ordering::Relaxed) {
        let (conn, addr) = match listener.accept() {
            Ok(c) => c,
            // пристрій обірвав з'єднання ще в черзі — чекати нема чого
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset) => continue,
            // решта (наприклад, вичерпані ресурси) — пауза, щоб не крутитися впусту
            Err(_) => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        let ip = addr.ip();
        open.retain(|(_, slot)| Arc::strong_count(slot) > 1);
        if !has_room(&open, ip) {
            continue;
        }
        let slot = Arc::new(Slot::default());
        open.push((ip, slot.clone()));
        let tx = tx.clone();
        let _ = std::thread::Builder::new().name("remote-conn".into()).spawn(move || match receive(conn, &slot) {
            Ok(Some((conn, req))) => {
                let _ = tx.send((conn, ip, req, slot));
            }
            Ok(None) => {}
            Err(e) => log::debug!("Пульт: {e}"),
        });
    }
}

/// Запити читаються в окремих потоках (мовчазне з'єднання нікого не затримує), а виконуються тут по одному.
fn serve(rx: &Receiver<Job>, core: &Core, stop: &AtomicBool) {
    let mut st = State::default();
    while !stop.load(Ordering::Relaxed) {
        if st.flash_until.is_some_and(|t| Instant::now() > t) {
            st.flash_until = None;
            let _ = core.send(Command::Flash(None));
        }
        let first = rx.recv_timeout(Duration::from_millis(20)).ok();
        // не більше за раз, щоб потік запитів не відклав кінець «Спалаху»
        for (mut conn, ip, req, _slot) in first.into_iter().chain(rx.try_iter()).take(MAX_CONNS) {
            if let Err(e) = handle(&mut conn, ip, &req, core, &mut st) {
                log::debug!("Пульт: {e}");
            }
        }
    }
    if st.flash_until.is_some() {
        let _ = core.send(Command::Flash(None));
    }
}

/// Запит HTTP: метод, шлях, cookie сесії й тіло форми.
#[derive(Debug, PartialEq)]
struct Req {
    method: String,
    path: String,
    token: Option<String>,
    fetch: bool,
    host: Option<String>,
    origin: Option<String>,
    body: String,
}

/// Розбирає запит; `None` — ще не весь (або зламаний).
fn parse(buf: &[u8]) -> Option<Req> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&buf[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let (mut len, mut token, mut fetch, mut host, mut origin) = (0usize, None, false, None, None);
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => len = v.parse().ok()?,
            "x-fetch" => fetch = true,
            "host" => host = Some(v.to_string()),
            "origin" => origin = Some(v.to_string()),
            "cookie" => {
                token = v.split(';').filter_map(|c| c.trim().strip_prefix("nitor=")).next().map(String::from);
            }
            _ => {}
        }
    }
    // без суми `end + 4 + len`: чужий Content-Length може бути будь-яким
    let body = buf.get(end + 4..)?.get(..len)?;
    Some(Req { method, path, token, fetch, host, origin, body: String::from_utf8_lossy(body).into() })
}

/// Запит прийшов на IP-адресу пульта, а форма — з самої сторінки пульта. Інакше це чужий сайт у браузері
/// когось у мережі: через DNS rebinding (`Host` — його домен) чи прямий POST (`Origin` — його адреса).
fn same_origin(req: &Req) -> bool {
    let Some(host) = req.host.as_deref() else { return false };
    let name =
        host.rsplit_once(':').filter(|(h, p)| !h.ends_with(':') && p.parse::<u16>().is_ok()).map_or(host, |(h, _)| h);
    let ip = name.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok();
    (ip || name.eq_ignore_ascii_case("localhost"))
        && req.origin.as_deref().is_none_or(|o| o.eq_ignore_ascii_case(&format!("http://{host}")))
}

/// Значення поля форми `application/x-www-form-urlencoded`.
fn field(body: &str, name: &str) -> Option<String> {
    body.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| decode(v))
    })
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into()
}

/// Читає запит; `None` — не прийшов вчасно, завеликий чи з'єднання витіснили.
fn receive(mut conn: TcpStream, slot: &Slot) -> std::io::Result<Option<(TcpStream, Req)>> {
    conn.set_nonblocking(false)?;
    conn.set_write_timeout(Some(REQ_TIME))?;
    let deadline = Instant::now() + REQ_TIME;
    let mut buf = vec![];
    let mut chunk = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || slot.evicted.load(Ordering::Relaxed) {
            return Ok(None);
        }
        // коротке очікування — щоб помітити витіснення
        conn.set_read_timeout(Some(left.min(Duration::from_millis(100))))?;
        let n = match conn.read(&mut chunk) {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            r => r?,
        };
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(r) = parse(&buf) {
            slot.read.store(true, Ordering::Relaxed);
            return Ok(Some((conn, r)));
        }
        if buf.len() > 16 * 1024 {
            respond(&mut conn, "413 Payload Too Large", "", "")?;
            return Ok(None);
        }
    }
}

fn handle(conn: &mut TcpStream, ip: IpAddr, req: &Req, core: &Core, st: &mut State) -> std::io::Result<()> {
    if !same_origin(req) {
        return respond(conn, "403 Forbidden", "", "Відкрийте пульт за IP-адресою комп'ютера");
    }
    let pin = core.lock().engine.pin.clone();
    if st.pin != pin {
        st.sessions.clear();
        st.pin = pin;
    }
    let authed = req.token.as_ref().is_some_and(|t| st.sessions.contains(t));
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") if authed => respond(conn, "200 OK", "", &page(core, st)),
        ("GET", "/") => respond(conn, "200 OK", "", &login(None)),
        ("POST", "/login") => {
            if let Some(t) = st.guard.wait(ip, Instant::now()) {
                let min = t.as_secs().div_ceil(60).max(1);
                let text = format!("Забагато спроб. Зачекайте {min} хв.");
                return respond(conn, "200 OK", "", &login(Some(&text)));
            }
            let pin = field(&req.body, "pin").unwrap_or_default();
            // відповідь залежить лише від довжини введеного, тож нічого не каже про сам PIN
            let short = pin.trim().len() < PIN_MIN;
            let ok = !short && {
                let s = core.lock();
                s.engine.pin.is_some() && s.engine.pin_ok(&pin)
            };
            if !ok {
                st.guard.fail(ip, Instant::now());
                let text = if short {
                    "PIN для пульта — від 6 цифр. Якщо ваш коротший, задайте новий на комп'ютері."
                } else {
                    "Неправильний PIN."
                };
                return respond(conn, "200 OK", "", &login(Some(text)));
            }
            st.guard.ok(ip);
            let token = uuid::Uuid::new_v4().simple().to_string();
            st.sessions.push(token.clone());
            if st.sessions.len() > 16 {
                st.sessions.remove(0);
            }
            let cookie = format!("Set-Cookie: nitor={token}; HttpOnly; SameSite=Strict; Path=/\r\nLocation: /\r\n");
            respond(conn, "303 See Other", &cookie, "")
        }
        ("POST", "/act") if authed => {
            act(core, st, &req.body);
            if req.fetch {
                respond(conn, "204 No Content", "", "")
            } else {
                respond(conn, "303 See Other", "Location: /\r\n", "")
            }
        }
        ("POST", _) => respond(conn, "303 See Other", "Location: /\r\n", ""),
        _ => respond(conn, "404 Not Found", "", "Не знайдено"),
    }
}

/// Пауза після `n`-ї поспіль серії невдалих PIN: 1, 5, далі 15 хв — підбір PIN стає довгим.
fn lock_time(n: u32) -> Duration {
    Duration::from_secs([60, 300, 900][n.min(2) as usize])
}

fn respond(conn: &mut TcpStream, status: &str, extra: &str, body: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\n{extra}Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    conn.write_all(head.as_bytes())?;
    conn.write_all(body.as_bytes())
}

/// Дія з телефона.
fn act(core: &Core, st: &mut State, body: &str) {
    let a = field(body, "a").unwrap_or_default();
    let v = field(body, "v").unwrap_or_default();
    let ids = st.sel.clone();
    let cmd = if let Some(n) = a.strip_prefix("static:").and_then(|n| n.parse().ok()) {
        Some(Command::StaticColor { ids, source: StaticSource::Index(n) })
    } else if let Some(name) = a.strip_prefix("scene:") {
        Some(Command::RecallScene { name: name.into(), fade: 1.0 })
    } else if let Some(name) = a.strip_prefix("group:") {
        let g = core.lock().engine.show.groups.get(name).cloned().unwrap_or_default();
        st.sel = if st.sel == g { vec![] } else { g };
        None
    } else {
        match a.as_str() {
            "all" => {
                st.sel.clear();
                None
            }
            "clear" => Some(Command::Clear { ids }),
            "blackout" => Some(Command::Blackout(None)),
            "master" => v.parse().ok().map(Command::SetMaster),
            "flash" if v == "1" => {
                st.flash_until = Some(Instant::now() + FLASH_MAX);
                Some(Command::Flash(Some(FlashSource::Color { ids, source: crate::app::FLASH_WHITE })))
            }
            "flash" => {
                st.flash_until = None;
                Some(Command::Flash(None))
            }
            _ => None,
        }
    };
    if let Some(c) = cmd {
        // помилку (сцени чи кольору вже немає) не журналюємо на жодному рівні: інакше телефон витіснить нею інші записи
        let _ = core.send_remote(c);
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

/// Кольори сторінки — з токенів теми програми.
fn css() -> String {
    use nitor_ui::theme::*;
    let h = |c: egui::Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    format!(
        "*{{box-sizing:border-box}}:root{{color-scheme:dark}}\
         body{{margin:0;padding:16px max(16px,env(safe-area-inset-right)) 16px max(16px,env(safe-area-inset-left));\
         background:{bg};color:{text};font:16px system-ui,sans-serif;-webkit-tap-highlight-color:transparent}}h2{{font-size:15px;color:{muted};margin:20px 0 8px;font-weight:600}}\
         form{{margin:0}}.row{{display:flex;flex-wrap:wrap;gap:8px}}\
         button{{font:inherit;min-height:48px;padding:0 16px;border-radius:10px;border:1px solid {line};\
         background:{raised};color:{text};flex:1 1 140px;touch-action:manipulation;overflow-wrap:break-word;hyphens:auto;\
         transition:transform 90ms ease-out}}button:active{{transform:translateY(1px) scale(.985)}}\
         button:focus-visible,input:focus-visible{{outline:2px solid {accent};outline-offset:2px}}\
         button.on{{border-color:{accent};color:{accent}}}\
         button.danger{{border-color:{danger};color:{danger}}}button.danger.on{{background:{danger_fill};\
         border-color:{danger_fill};color:#fff}}#flash{{user-select:none;-webkit-user-select:none;\
         -webkit-touch-callout:none}}label{{display:flex;justify-content:space-between}}\
         @media (prefers-reduced-motion:reduce){{button{{transition:none}}button:active{{transform:none}}}}.colors button{{flex:1 1 30%;font-weight:600;padding:0 6px;font-size:15px}}\
         button.primary{{background:{accent_fill};border-color:{accent_fill};color:#fff;width:100%}}\
         input[type=range]{{width:100%;accent-color:{accent}}}input[type=password]{{font:inherit;width:100%;\
         min-height:48px;border-radius:10px;border:1px solid {line};background:{raised};color:{text};padding:0 12px}}\
         .err{{color:{danger}}}.muted{{color:{muted};font-size:14px}}",
        bg = h(BG),
        text = h(TEXT),
        muted = h(MUTED),
        line = h(LINE_STRONG),
        raised = h(RAISED),
        accent = h(ACCENT),
        danger = h(DANGER),
        danger_fill = h(DANGER_STRONG),
        accent_fill = h(ACCENT_STRONG),
    )
}

fn html(body: &str) -> String {
    format!(
        "<!doctype html><html lang=uk><head><meta charset=utf-8><meta name=viewport \
         content=\"width=device-width,initial-scale=1,viewport-fit=cover\"><meta name=theme-color content=\"{}\">\
         <title>Nitor</title><style>{}</style></head>\
         <body>{body}</body></html>",
        {
            let c = nitor_ui::theme::BG;
            format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
        },
        css()
    )
}

fn login(err: Option<&str>) -> String {
    let err = err.map_or(String::new(), |e| format!("<p class=err>{e}</p>"));
    html(&format!(
        "<h1>Nitor</h1>{err}<form method=post action=/login>\
         <p><label for=pin class=muted>PIN режиму оператора</label></p>\
         <input type=password id=pin name=pin inputmode=numeric autofocus autocomplete=off><p></p>\
         <button class=primary>Увійти</button></form>"
    ))
}

fn page(core: &Core, st: &State) -> String {
    let (master, blackout, colors, scenes, groups, active) = {
        let s = core.lock();
        let sh = &s.engine.show;
        (
            sh.master,
            sh.blackout,
            sh.static_colors.clone(),
            sh.scenes.keys().cloned().collect::<Vec<_>>(),
            sh.groups.clone(),
            s.engine.active_scene.clone(),
        )
    };
    let pct = (master as f32 / 2.55).round();
    let btn = |a: &str, label: &str, class: &str, style: &str| {
        // стан «увімкнено» чує й екранний диктор
        let pressed = if class.split(' ').any(|c| c == "on") { " aria-pressed=true" } else { "" };
        format!(
            "<button name=a value=\"{}\" class=\"{class}\" style=\"{style}\"{pressed}>{}</button>",
            esc(a),
            esc(label)
        )
    };
    let mut b = String::from("<h1>Nitor</h1>");
    b += &format!(
        "<form method=post action=/act><input type=hidden name=a value=master><h2>Майстер {pct}\u{a0}%</h2>\
         <input type=range name=v min=0 max=255 value={master} aria-label=Майстер \
         aria-valuetext=\"{pct} %\" onchange=\"this.form.submit()\"></form>"
    );
    b += "<h2>Світло</h2><form method=post action=/act class=row>";
    b += "<button type=button id=flash>Спалах</button>";
    b += &btn("clear", "Очистити", "", "");
    b += &btn("blackout", "Blackout", if blackout { "danger on" } else { "danger" }, "");
    b += "</form>";
    if !groups.is_empty() {
        b += "<h2>Групи</h2><form method=post action=/act class=row>";
        b += &btn("all", "Усі прилади", if st.sel.is_empty() { "on" } else { "" }, "");
        for (name, ids) in &groups {
            b += &btn(&format!("group:{name}"), name, if !ids.is_empty() && st.sel == *ids { "on" } else { "" }, "");
        }
        b += "</form>";
    }
    b += "<h2>Кольори</h2><form method=post action=/act class=\"row colors\">";
    for (i, c) in colors.iter().enumerate() {
        let fg = crate::app::readable_text(c.hex);
        let style = format!("background:{};color:{}", hex(c.hex), hex(Rgb(fg.r(), fg.g(), fg.b())));
        b += &btn(&format!("static:{i}"), &c.name, "", &style);
    }
    b += "</form>";
    if !scenes.is_empty() {
        b += "<h2>Сцени</h2><form method=post action=/act class=row>";
        for s in &scenes {
            b += &btn(&format!("scene:{s}"), s, if active.as_deref() == Some(s.as_str()) { "on" } else { "" }, "");
        }
        b += "</form>";
    }
    // «Спалах» світить, поки кнопку тримають; «вимкнути» йде лише після відповіді на «увімкнути», щоб не обігнало його
    b += "<script>const f=document.getElementById('flash');let q=Promise.resolve();const s=v=>q=q.catch(()=>{}).then(()=>fetch('/act',{method:'POST',\
          headers:{'Content-Type':'application/x-www-form-urlencoded','X-Fetch':'1'},body:'a=flash&v='+v}));\
          f.addEventListener('pointerdown',e=>{e.preventDefault();s(1)});\
          ['pointerup','pointercancel','pointerleave'].forEach(n=>f.addEventListener(n,()=>s(0)));</script>";
    html(&b)
}

/// Адреса комп'ютера в локальній мережі (без жодного запиту назовні: UDP лише вибирає маршрут).
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_guard_is_per_device() {
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        let t = Instant::now();
        let mut g = Guard::default();
        (0..TRIES).for_each(|_| g.fail(ip(1), t));
        assert_eq!(g.wait(ip(1), t), Some(Duration::from_secs(60)));
        assert_eq!(g.wait(ip(2), t), None, "чужі помилки не закривають вхід");
        assert_eq!(g.wait(ip(1), t + Duration::from_secs(61)), None);
        // один наполегливий пристрій не доходить до спільної межі
        let mut g = Guard::default();
        for s in 0..7200 {
            let now = t + Duration::from_secs(s);
            if g.wait(ip(1), now).is_none() {
                g.fail(ip(1), now);
            }
            assert_eq!(g.wait(ip(2), now), None, "секунда {s}");
        }
        // багато адрес разом — спільна пауза
        let mut g = Guard::default();
        (0..ALL_TRIES as u8).for_each(|n| g.fail(ip(n), t));
        assert_eq!(g.wait(ip(200), t), Some(ALL_WINDOW));
    }

    #[test]
    fn silent_connections_do_not_block() {
        let mut e = nitor_core::Engine::new();
        e.output_cfg = nitor_core::outputs::OutputConfig::None;
        e.handle(Command::SetPin("123456".into()), 0.0).unwrap();
        let core = Core::start(e);
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let _srv = Server::start(core.clone(), port).unwrap();
        let ask = |pin: &str| {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let body = format!("pin={pin}");
            write!(c, "POST /login HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                .unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out
        };
        let _silent: Vec<_> = (0..5).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        let t = Instant::now();
        assert!(ask("000000").contains("Неправильний PIN"));
        assert!(ask("123456").contains("Set-Cookie: nitor="));
        assert!(t.elapsed() < Duration::from_secs(2), "мовчазні з'єднання затримали пульт: {:?}", t.elapsed());
        // правильний, але короткий PIN режиму оператора пульт не відкриває
        core.send(Command::SetPin("12345".into())).unwrap();
        let out = ask("12345");
        assert!(out.contains("від 6 цифр") && !out.contains("Set-Cookie"), "{out}");
        core.shutdown(false);
    }

    #[test]
    fn full_pool_evicts_oldest_silent() {
        let ip = |n: usize| IpAddr::from([10, 0, 0, (n / MAX_PER_IP) as u8]);
        let mut open: Vec<_> = (0..MAX_CONNS).map(|n| (ip(n), Arc::new(Slot::default()))).collect();
        let phone = IpAddr::from([10, 0, 1, 1]);
        open[0].1.read.store(true, Ordering::Relaxed);
        assert!(!has_room(&open, ip(0)), "дев'яте з однієї адреси — відмова без витіснення");
        assert!(open.iter().all(|(_, s)| !s.evicted.load(Ordering::Relaxed)));
        assert!(has_room(&open, phone));
        let evicted: Vec<_> = (0..MAX_CONNS).filter(|&n| open[n].1.evicted.load(Ordering::Relaxed)).collect();
        assert_eq!(evicted, [1], "найдавніше без запиту; прочитаний запит не чіпаємо");
        assert!(!has_room(&open, ip(1)), "витіснене ще рахується за своєю адресою");
        open.iter().for_each(|(_, s)| s.read.store(true, Ordering::Relaxed));
        open.push((phone, Arc::default()));
        open.last().unwrap().1.read.store(true, Ordering::Relaxed);
        assert!(!has_room(&open, phone), "усі зайняті запитами — відмова");
    }

    #[test]
    fn excess_connections_are_dropped_without_serve_loop() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let server = Server { port: addr.port(), stop: stop.clone() };
        let (tx, _rx) = channel();
        let acceptor = std::thread::spawn(move || accept(&listener, &tx, &stop));
        let _held: Vec<_> = (0..MAX_PER_IP).map(|_| TcpStream::connect(addr).unwrap()).collect();
        let t = Instant::now();
        for n in 0..500 {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            assert!(matches!(c.read(&mut [0]), Ok(0)), "зайве з'єднання {n} не закрите");
        }
        assert!(t.elapsed() < Duration::from_secs(2), "приймання з паузами: {:?}", t.elapsed());
        drop(server);
        let t = Instant::now();
        while !acceptor.is_finished() {
            assert!(t.elapsed() < Duration::from_secs(2), "вимкнений пульт досі тримає порт");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn parses_requests_and_forms() {
        let raw = b"POST /act HTTP/1.1\r\nHost: x\r\nCookie: a=1; nitor=abc\r\nContent-Length: 28\r\nX-Fetch: 1\r\n\r\na=scene%3A%D0%A5%D0%BE%D1%80";
        assert_eq!(parse(&raw[..raw.len() - 5]), None, "тіло ще не дійшло");
        assert_eq!(parse(b"POST / HTTP/1.1\r\nContent-Length: 18446744073709551615\r\n\r\n"), None);
        let r = parse(raw).unwrap();
        assert_eq!(
            (r.method.as_str(), r.path.as_str(), r.token.as_deref(), r.fetch),
            ("POST", "/act", Some("abc"), true)
        );
        assert_eq!(field(&r.body, "a").as_deref(), Some("scene:Хор"));
        assert_eq!(
            field("a=group%3A%D0%9B%D1%96%D0%B2%D0%B0+%D1%81%D1%82%D0%BE%D1%80%D0%BE%D0%BD%D0%B0", "a").as_deref(),
            Some("group:Ліва сторона")
        );
        assert_eq!(field("pin=12%", "pin").as_deref(), Some("12%"), "зламане кодування не падає");
        assert_eq!(
            [0, 1, 2, 9].map(|n| lock_time(n).as_secs()),
            [60, 300, 900, 900],
            "кожна серія помилок — довша пауза"
        );
        assert_eq!(esc("<b \"x\">&"), "&lt;b &quot;x&quot;&gt;&amp;");
        let req = |h: &str| parse(format!("POST /login HTTP/1.1\r\n{h}\r\n\r\n").as_bytes()).unwrap();
        for ok in [
            "Host: 192.168.1.5:8820",
            "Host: 192.168.1.5",
            "Host: [fe80::1]:8820",
            "Host: localhost:8820",
            "Host: 10.0.0.2:8820\r\nOrigin: http://10.0.0.2:8820",
        ] {
            assert!(same_origin(&req(ok)), "{ok}");
        }
        for bad in [
            "X: 1",
            "Host: evil.example:8820",
            "Host: 192.168.1.5.evil.example",
            "Host: 10.0.0.2:8820\r\nOrigin: http://evil.example",
            "Host: 10.0.0.2:8820\r\nOrigin: null",
        ] {
            assert!(!same_origin(&req(bad)), "{bad}");
        }
    }
}
