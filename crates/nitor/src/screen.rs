//! «Колір з екрана»: захоплення монітора через Windows Graphics Capture, зменшений кадр — у рушій.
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
            let _ = c.stop();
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
    pub type Control = CaptureControl<Handler, Error>;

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
        // не дозволяє, тому там — пояснення замість рамки
        Handler::start_free_threaded(settings(
            pick()?,
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::WithoutBorder,
        ))
        .map_err(|e| match e {
            windows_capture::capture::GraphicsCaptureApiError::GraphicsCaptureApiError(
                windows_capture::graphics_capture_api::Error::BorderConfigUnsupported,
            ) => "потрібна Windows 11 (Windows 10 малює жовту рамку навколо екрана)".into(),
            e => e.to_string(),
        })
        .map_err(|e| format!("не вдалося захопити екран: {e}"))
    }
}
