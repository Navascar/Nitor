//! «Колір з екрана»: захоплення монітора через Windows Graphics Capture (запасний шлях — GDI), зменшений кадр — у рушій.
//! Лише Windows; на інших системах режим недоступний (повідомлення в налаштуваннях).

use std::sync::{Arc, Mutex};

use crate::core::Core;

/// Не частіше за це рушій отримує кадр: 30 на секунду — досить для світла й не вантажить процесор.
#[cfg(windows)]
const INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

/// Запущене захоплення; зупиняється при знищенні.
pub struct Capture {
    pub monitor: Option<usize>,
    /// Помилка для підказки в інтерфейсі (порожньо — працює).
    pub error: Arc<Mutex<String>>,
    #[cfg(windows)]
    control: Option<imp::Control>,
}

impl Capture {
    /// `monitor` — номер з 1 у списку `monitors()`; `None` — основний монітор.
    pub fn start(core: Core, monitor: Option<usize>) -> Capture {
        let error = Arc::new(Mutex::new(String::new()));
        #[cfg(windows)]
        let control = match imp::start(core, monitor) {
            Ok(c) => Some(c),
            Err(e) => {
                log::warn!("Колір з екрана: {e}");
                *error.lock().unwrap() = e;
                None
            }
        };
        #[cfg(not(windows))]
        {
            let _ = core;
            *error.lock().unwrap() = "захоплення екрана доступне лише у Windows".into();
        }
        log::info!("Колір з екрана: монітор {monitor:?}");
        Capture {
            monitor,
            error,
            #[cfg(windows)]
            control,
        }
    }

    /// Захоплення зупинилося само (монітор від'єднали, помилка відеокарти).
    pub fn finished(&self) -> bool {
        #[cfg(windows)]
        return self.control.as_ref().is_none_or(|c| c.is_finished());
        #[cfg(not(windows))]
        true
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(c) = self.control.take() {
            c.stop();
        }
    }
}

/// Назви моніторів у порядку Windows (номер у налаштуваннях — позиція з 1).
pub fn monitors() -> Vec<String> {
    #[cfg(windows)]
    return windows_capture::monitor::Monitor::enumerate()
        .map(|list| {
            list.iter()
                .enumerate()
                .map(|(i, m)| {
                    m.name().ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Екран {}", i + 1))
                })
                .collect()
        })
        .unwrap_or_default();
    #[cfg(not(windows))]
    vec![]
}

#[cfg(windows)]
mod imp {
    use std::sync::Arc;
    use std::time::Instant;

    use nitor_core::Command;
    use nitor_core::screen::shrink;
    use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
    use windows_capture::frame::Frame;
    use windows_capture::graphics_capture_api::InternalCaptureControl;
    use windows_capture::monitor::Monitor;
    use windows_capture::settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings,
        SecondaryWindowSettings, Settings,
    };

    use crate::core::Core;

    type Error = Box<dyn std::error::Error + Send + Sync>;

    /// Windows Graphics Capture або, якщо відеокарта її не тягне, GDI.
    pub enum Control {
        Wgc(CaptureControl<Handler, Error>),
        Gdi(super::gdi::Gdi),
    }

    impl Control {
        pub fn is_finished(&self) -> bool {
            match self {
                Control::Wgc(c) => c.is_finished(),
                Control::Gdi(g) => g.is_finished(),
            }
        }

        pub fn stop(self) {
            match self {
                Control::Wgc(c) => drop(c.stop()),
                Control::Gdi(g) => g.stop(),
            }
        }
    }

    pub struct Handler {
        core: Core,
        last: Option<Instant>,
    }

    impl GraphicsCaptureApiHandler for Handler {
        type Flags = Core;
        type Error = Error;

        fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
            Ok(Handler { core: ctx.flags, last: None })
        }

        fn on_frame_arrived(&mut self, frame: &mut Frame, _: InternalCaptureControl) -> Result<(), Self::Error> {
            if self.last.is_some_and(|t| t.elapsed() < super::INTERVAL) {
                return Ok(());
            }
            self.last = Some(Instant::now());
            let mut buf = frame.buffer()?;
            let (w, h, pitch) = (buf.width() as usize, buf.height() as usize, buf.row_pitch() as usize);
            // shortcut: кадр копіюється з відеокарти цілим (4K — ~33 МБ); якщо навантаження завелике —
            // зменшувати на відеокарті (мип-рівні) перед копіюванням
            if let Some(small) = shrink(buf.as_raw_buffer(), w, h, pitch) {
                let _ = self.core.send(Command::ScreenFrame(Arc::new(small)));
            }
            Ok(())
        }
    }

    pub fn start(core: Core, monitor: Option<usize>) -> Result<Control, String> {
        let pick = || match monitor {
            Some(i) => Monitor::from_index(i).map_err(|_| format!("монітор {i} не знайдено")),
            None => Monitor::primary().map_err(|_| "основний монітор не знайдено".to_string()),
        };
        let settings = |m, cursor, border| {
            Settings::new(
                m,
                cursor,
                border,
                SecondaryWindowSettings::Default,
                MinimumUpdateIntervalSettings::Default,
                DirtyRegionSettings::Default,
                ColorFormat::Rgba8,
                core.clone(),
            )
        };
        // без курсора й жовтої рамки захоплення: ніякої позначки на екрані. Windows 10 рамку прибрати
        // не дозволяє, а старі відеокарти, віртуальні машини й віддалений робочий стіл не мають Direct3D 11 —
        // тоді знімаємо екран через GDI (повільніше, але працює всюди)
        let m = pick()?;
        match Handler::start_free_threaded(settings(
            m,
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::WithoutBorder,
        )) {
            Ok(c) => Ok(Control::Wgc(c)),
            Err(e) => {
                log::warn!("Колір з екрана: Windows Graphics Capture недоступне ({e}), знімаю через GDI");
                super::gdi::start(core, m.as_raw_hmonitor())
                    .map(Control::Gdi)
                    .map_err(|g| format!("не вдалося захопити екран: {e}; {g}"))
            }
        }
    }
}

/// Запасне захоплення через GDI: екран зменшується `StretchBlt` одразу до малого кадру.
#[cfg(windows)]
mod gdi {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::JoinHandle;

    use nitor_core::Command;
    use nitor_core::screen::{FRAME_H, FRAME_W, shrink};
    use windows_sys::Win32::Graphics::Gdi::*;

    use crate::core::Core;

    /// Розмір проміжного кадру: `shrink` бере по 4×4 точки на клітинку.
    const W: i32 = (FRAME_W * 4) as i32;
    const H: i32 = (FRAME_H * 4) as i32;

    pub struct Gdi {
        stop: Arc<AtomicBool>,
        thread: JoinHandle<()>,
    }

    impl Gdi {
        pub fn is_finished(&self) -> bool {
            self.thread.is_finished()
        }

        pub fn stop(self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = self.thread.join();
        }
    }

    fn rect(mon: HMONITOR) -> Option<windows_sys::Win32::Foundation::RECT> {
        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        (unsafe { GetMonitorInfoW(mon, &mut mi) } != 0).then_some(mi.rcMonitor)
    }

    pub fn start(core: Core, mon: *mut std::ffi::c_void) -> Result<Gdi, String> {
        rect(mon as HMONITOR).ok_or("монітор не знайдено")?;
        // HMONITOR — ручка на весь сеанс, не вказівник на пам'ять: у потік передається як число
        let mon = mon as usize;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || unsafe {
            let mon = mon as HMONITOR;
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = W;
            bmi.bmiHeader.biHeight = -H; // рядки згори вниз
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if screen.is_null() || mem.is_null() || bmp.is_null() {
                log::warn!("Колір з екрана: GDI недоступний");
            } else {
                let old = SelectObject(mem, bmp);
                // HALFTONE усереднює точки під час зменшення, а не викидає їх
                SetStretchBltMode(mem, HALFTONE);
                SetBrushOrgEx(mem, 0, 0, std::ptr::null_mut());
                while !flag.load(Ordering::Relaxed) {
                    let Some(r) = rect(mon) else { break };
                    let (sw, sh) = (r.right - r.left, r.bottom - r.top);
                    // невдача (екран блокування, запит UAC) — пропускаємо кадр
                    if StretchBlt(mem, 0, 0, W, H, screen, r.left, r.top, sw, sh, SRCCOPY) != 0 {
                        let mut px = std::slice::from_raw_parts(bits as *const u8, (W * H * 4) as usize).to_vec();
                        px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2)); // BGRA → RGBA
                        if let Some(small) = shrink(&px, W as usize, H as usize, W as usize * 4) {
                            let _ = core.send(Command::ScreenFrame(Arc::new(small)));
                        }
                    }
                    std::thread::sleep(super::INTERVAL);
                }
                SelectObject(mem, old);
            }
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            if !mem.is_null() {
                DeleteDC(mem);
            }
            if !screen.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen);
            }
        });
        Ok(Gdi { stop, thread })
    }
}
