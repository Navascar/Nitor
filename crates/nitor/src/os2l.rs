//! Сервер OS2L для VirtualDJ: VirtualDJ знаходить його в мережі (mDNS, `_os2l._tcp`) і шле удари та кнопки.
//! Удар — у темп «у такт музиці», натиснута кнопка з назвою сцени — виклик сцени.

use std::io::Read;
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nitor_core::Command;
use nitor_core::os2l::{Os2l, feed};

use crate::core::Core;

/// Одночасних з'єднань OS2L: VirtualDJ тримає одне; решта — щоб чужий пристрій у мережі не вичерпав потоки.
/// Коли місць немає, поступається чуже з'єднання, що досі не надіслало жодного повідомлення OS2L.
const MAX_CONNS: usize = 4;
/// Повідомлень одного з'єднання: стільки поспіль і стільки за секунду. Удари й кнопки діджея йдуть значно рідше,
/// а потік команд забирав би м'ютекс рушія в рендеру світла.
const BURST: f64 = 30.0;
const RATE: f64 = 20.0;

pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
    mdns: Option<mdns_sd::ServiceDaemon>,
}

impl Server {
    pub fn start(core: Core, port: u16) -> Result<Server, String> {
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => "зайнятий іншою програмою — виберіть інший".to_string(),
            _ => nitor_core::error::io_text(&e),
        })?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::Builder::new()
            .name("os2l".into())
            .spawn(move || accept(&listener, &core, &s))
            .map_err(|e| e.to_string())?;
        let mdns = announce(port).map_err(|e| log::warn!("OS2L: не вдалося оголосити в мережі: {e}")).ok();
        log::info!("OS2L: сервер на порту {port}");
        Ok(Server { port, stop, mdns })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(d) = self.mdns.take() {
            let _ = d.shutdown();
        }
    }
}

fn announce(port: u16) -> Result<mdns_sd::ServiceDaemon, mdns_sd::Error> {
    let d = mdns_sd::ServiceDaemon::new()?;
    let host = format!("nitor-{port}.local.");
    let info = mdns_sd::ServiceInfo::new(
        "_os2l._tcp.local.",
        "Nitor",
        &host,
        "",
        port,
        None::<std::collections::HashMap<String, String>>,
    )?
    .enable_addr_auto();
    d.register(info)?;
    Ok(d)
}

/// З'єднання OS2L, поки працює його потік.
struct Conn {
    stream: TcpStream,
    local: bool,
    /// надіслало хоч одне повідомлення OS2L
    spoke: AtomicBool,
}

/// З'єднання з цього ж комп'ютера: адреса відправника — петля або та сама, на яку він підключився
/// (VirtualDJ бере з mDNS мережеву адресу).
fn is_local(peer: IpAddr, own: IpAddr) -> bool {
    peer.is_loopback() || peer == own
}

/// Запас повідомлень з'єднання.
struct Budget {
    left: f64,
    at: Instant,
}

impl Budget {
    fn take(&mut self, now: Instant) -> bool {
        self.left = (self.left + (now - self.at).as_secs_f64() * RATE).min(BURST);
        self.at = now;
        let ok = self.left >= 1.0;
        if ok {
            self.left -= 1.0;
        }
        ok
    }
}

fn accept(listener: &TcpListener, core: &Core, stop: &Arc<AtomicBool>) {
    let mut conns: Vec<Arc<Conn>> = vec![];
    while !stop.load(Ordering::Relaxed) {
        let Ok((stream, addr)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let local = stream.local_addr().is_ok_and(|own| is_local(addr.ip(), own.ip()));
        if !local && !core.lock().engine.os2l_lan {
            log::debug!("OS2L: {addr} відхилено — дозволено лише цей комп'ютер");
            continue;
        }
        // потік з'єднання завершився — його копії `Arc` вже немає
        conns.retain(|c| Arc::strong_count(c) > 1);
        if conns.len() >= MAX_CONNS {
            let Some(i) = conns.iter().position(|c| !c.local && !c.spoke.load(Ordering::Relaxed)) else {
                log::warn!("OS2L: забагато з'єднань, {addr} відхилено");
                continue;
            };
            let _ = conns.remove(i).stream.shutdown(Shutdown::Both);
        }
        log::info!("OS2L: підключився {addr}");
        let conn = Arc::new(Conn { stream, local, spoke: AtomicBool::new(false) });
        let (c, core, stop) = (conn.clone(), core.clone(), stop.clone());
        let spawned = std::thread::Builder::new().name("os2l-conn".into()).spawn(move || {
            read(&c, &core, &stop);
            log::info!("OS2L: {addr} від'єднався");
        });
        if spawned.is_ok() {
            conns.push(conn);
        }
    }
}

/// Читає повідомлення з'єднання, поки воно відкрите й дозволене.
fn read(conn: &Conn, core: &Core, stop: &AtomicBool) {
    // у Windows прийняте з'єднання успадковує неблокувальний режим слухача
    let _ = conn.stream.set_nonblocking(false);
    let _ = conn.stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buf = String::new();
    let mut raw: Vec<u8> = vec![];
    let mut chunk = [0u8; 4096];
    let mut budget = Budget { left: BURST, at: Instant::now() };
    let mut greeted = false;
    // доступ з мережі могли вимкнути посеред з'єднання
    while !stop.load(Ordering::Relaxed) && (conn.local || core.lock().engine.os2l_lan) {
        match (&conn.stream).read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                // OS2L починається з «{», а HTTP і TLS з браузера — ніколи: інакше будь-яка сторінка слала б команди
                if !greeted {
                    match chunk[..n].iter().find(|b| !b.is_ascii_whitespace()) {
                        Some(b'{') => greeted = true,
                        Some(_) => {
                            log::warn!("OS2L: це не повідомлення OS2L — з'єднання закрито");
                            let _ = conn.stream.shutdown(Shutdown::Both);
                            break;
                        }
                        None => {}
                    }
                }
                // літера UTF-8 може розірватися між шматками — недочитаний кінець чекає наступного
                raw.extend_from_slice(&chunk[..n]);
                let ok = match std::str::from_utf8(&raw) {
                    Ok(_) => raw.len(),
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    Err(_) => raw.len(),
                };
                buf.push_str(&String::from_utf8_lossy(&raw[..ok]));
                raw.drain(..ok);
                let mut flood = false;
                for m in feed(&mut buf) {
                    conn.spoke.store(true, Ordering::Relaxed);
                    if budget.take(Instant::now()) {
                        handle(core, m);
                    } else {
                        flood = true;
                    }
                }
                // зайве відкинуто; пауза стримує й самого відправника
                if flood {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
    }
}

fn handle(core: &Core, m: Os2l) {
    let r = match m {
        Os2l::Beat => core.send(Command::Beat(core.now())),
        // кнопка VirtualDJ з назвою сцени — сцена; інші кнопки пропускаємо
        Os2l::Button(name, true) if core.lock().engine.show.scenes.contains_key(&name) => {
            core.send(Command::RecallScene { name, fade: 0.0 })
        }
        Os2l::Button(..) => Ok(None),
    };
    if let Err(e) = r {
        log::warn!("OS2L: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn local_only_by_address() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(is_local(ip("127.0.0.1"), ip("127.0.0.1")));
        assert!(is_local(ip("192.168.1.5"), ip("192.168.1.5")), "VirtualDJ на цьому ж комп'ютері через адресу з mDNS");
        assert!(!is_local(ip("192.168.1.9"), ip("192.168.1.5")));
    }

    #[test]
    fn browser_request_is_not_os2l() {
        let mut e = nitor_core::Engine::new();
        e.output_cfg = nitor_core::outputs::OutputConfig::None;
        let core = Core::start(e);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // чи дійшло з надісланого хоч одне повідомлення OS2L
        let spoke = |sent: String| {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.write_all(sent.as_bytes()).unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            let conn = Conn { stream: listener.accept().unwrap().0, local: true, spoke: AtomicBool::new(false) };
            read(&conn, &core, &AtomicBool::new(false));
            conn.spoke.into_inner()
        };
        let beat = r#"{"evt":"beat"}"#;
        assert!(spoke(format!(" \r\n{beat}")));
        // набивка пробілами доводить JSON до окремого читання, вже без заголовка HTTP
        assert!(!spoke(format!("POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n{}{beat}", " ".repeat(8192))));
        core.shutdown(false);
    }

    #[test]
    fn budget_passes_dj_and_stops_flood() {
        let t = Instant::now();
        let mut b = Budget { left: BURST, at: t };
        assert!((0..600).all(|i| b.take(t + Duration::from_millis(i * 100))), "10 повідомлень за секунду проходять");
        let mut b = Budget { left: BURST, at: t };
        let passed = (0..10_000).filter(|i| b.take(t + Duration::from_micros(i * 100))).count();
        assert!((40..=51).contains(&passed), "за секунду потоку пройшло {passed}");
    }
}
