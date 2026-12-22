//! Інтеграція з Windows: одна копія програми, ідентифікатор для панелі задач, автозапуск,
//! місцевий час для розкладу.
//!
//! Друга копія не запускається: вона показує попередження й на прохання користувача просить
//! уже відкриту показати своє вікно (подія `Local\Nitor.Show`).

/// Ідентифікатор програми для панелі задач (той самий записує інсталятор у ярлики).
pub const APP_ID: &str = "Navascar.Nitor";

#[cfg(windows)]
mod imp {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct Guard(HANDLE);

    unsafe impl Send for Guard {}

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// `Some` — ця копія перша; `None` — програма вже працює.
    pub fn single_instance() -> Option<Guard> {
        let name = wide(r"Local\Nitor.App");
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if h.is_null() {
                return Some(Guard(h));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                return None;
            }
            Some(Guard(h))
        }
    }

    /// Просить уже відкриту копію показати своє вікно.
    pub fn signal_existing() {
        let name = wide(r"Local\Nitor.Show");
        unsafe {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !h.is_null() {
                SetEvent(h);
                CloseHandle(h);
            }
        }
    }

    /// Слухає запити «покажи вікно» від інших копій.
    pub fn listen_show(flag: Arc<AtomicBool>, ctx: egui::Context) {
        listen(r"Local\Nitor.Show", flag, ctx);
    }

    /// Слухає запит інсталятора «заверши роботу» (встановлення або видалення поверх запущеної програми).
    pub fn listen_quit(flag: Arc<AtomicBool>, ctx: egui::Context) {
        listen(r"Local\Nitor.Quit", flag, ctx);
    }

    fn listen(event: &str, flag: Arc<AtomicBool>, ctx: egui::Context) {
        let name = wide(event);
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        if h.is_null() {
            return;
        }
        let h = h as usize;
        let _ = std::thread::Builder::new().name("event".into()).spawn(move || {
            loop {
                if unsafe { WaitForSingleObject(h as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                    flag.store(true, Ordering::Relaxed);
                    ctx.request_repaint();
                } else {
                    break;
                }
            }
        });
    }

    /// Робоча область основного монітора (без панелі задач) у точках інтерфейсу: де вона й якого розміру.
    pub fn work_area() -> Option<egui::Rect> {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) };
        if ok == 0 {
            return None;
        }
        // поки winit не ввімкнув DPI-обізнаність, і розміри, і DPI — «віртуальні» (96); потім — справжні
        let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.0;
        let size = egui::vec2((r.right - r.left) as f32, (r.bottom - r.top) as f32) / scale;
        let min = egui::pos2(r.left as f32, r.top as f32) / scale;
        (size.x > 0.0 && size.y > 0.0).then_some(egui::Rect::from_min_size(min, size))
    }

    /// Розгорнуте вікно відновлюється до `size` (точки) по центру робочої області. Вікно створюємо
    /// одразу на всю робочу область і розгортаємо вже після появи (без анімації й білого спалаху), тож
    /// Windows запам'ятала б для «Відновити» весь екран — виправляємо розмір відновлення без руху вікна.
    pub fn set_restore_size(hwnd: isize, size: egui::Vec2) {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowPlacement, SPI_GETWORKAREA, SetWindowPlacement, SystemParametersInfoW, WINDOWPLACEMENT,
        };
        let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
        let mut wp: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        let mut area = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let ok = unsafe {
            GetWindowPlacement(hwnd, &mut wp) != 0
                && SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) != 0
        };
        if !ok {
            return;
        }
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let (w, h) = ((size.x * scale) as i32, (size.y * scale) as i32);
        // rcNormalPosition — у координатах робочої області (відносно її лівого верхнього кута)
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        let (left, top) = (((aw - w) / 2).max(0), ((ah - h) / 2).max(0));
        wp.rcNormalPosition = RECT { left, top, right: left + w.min(aw), bottom: top + h.min(ah) };
        unsafe { SetWindowPlacement(hwnd, &wp) };
    }

    /// У Windows вимкнено ефекти анімації (Спеціальні можливості → Візуальні ефекти).
    pub fn system_reduce_motion() -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let mut on: i32 = 1;
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut on as *mut i32).cast(), 0) };
        ok != 0 && on == 0
    }

    pub fn set_app_id() {
        let id = wide(super::APP_ID);
        unsafe {
            SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
        }
    }

    /// Зсув місцевого часу від UTC, хвилини (з урахуванням літнього часу).
    pub fn local_offset_min() -> i32 {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
        let (mut l, mut u): (SYSTEMTIME, SYSTEMTIME) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        unsafe {
            GetLocalTime(&mut l);
            GetSystemTime(&mut u);
        }
        let min = |t: &SYSTEMTIME| {
            nitor_core::schedule::days_from_civil(t.wYear as i64, t.wMonth as u32, t.wDay as u32) * 1440
                + t.wHour as i64 * 60
                + t.wMinute as i64
        };
        (min(&l) - min(&u)) as i32
    }

    /// Запускає цю ж програму з правами адміністратора (запит UAC) для встановлення драйвера WinUSB
    /// і чекає на результат. `Ok` — драйвер встановлено.
    pub fn install_winusb_elevated() -> Result<(), String> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
        use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let (file, verb, args) = (wide(&exe.to_string_lossy()), wide("runas"), wide("--install-winusb"));
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = args.as_ptr();
        if unsafe { ShellExecuteExW(&mut info) } == 0 || info.hProcess.is_null() {
            return Err("встановлення скасовано".into());
        }
        let mut code = 1u32;
        unsafe {
            WaitForSingleObject(info.hProcess, INFINITE);
            GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
        }
        if code == 0 { Ok(()) } else { Err("Windows не встановила драйвер".into()) }
    }

    /// Прив'язує до uDMX (USB 16C0:05DC) вбудований у Windows драйвер WinUSB (`winusb.inf`, підписаний
    /// Microsoft) — те саме, що вибрати «WinUsb Device» у Диспетчері пристроїв. Потрібні права адміністратора.
    // shortcut: не перевірено на справжньому Windows, якщо не спрацює — підписаний INF із власним сертифікатом
    pub fn install_winusb() -> Result<(), String> {
        use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
        // клас «USBDevice» — у ньому драйвер WinUSB
        use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
        const USBDEVICE: &str = "{88BAE032-5A81-49F0-BC3D-A4FF138216D6}";
        let last = || std::io::Error::last_os_error().to_string();
        unsafe {
            let devs = SetupDiGetClassDevsW(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_ALLCLASSES | DIGCF_PRESENT,
            );
            if devs as isize == -1 {
                return Err(last());
            }
            let mut result = Err("uDMX не знайдено".to_string());
            let mut i = 0;
            loop {
                let mut data: SP_DEVINFO_DATA = std::mem::zeroed();
                data.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
                if SetupDiEnumDeviceInfo(devs, i, &mut data) == 0 {
                    break;
                }
                i += 1;
                let mut buf = [0u16; 1024];
                let ok = SetupDiGetDeviceRegistryPropertyW(
                    devs,
                    &data,
                    SPDRP_HARDWAREID,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 2) as u32,
                    std::ptr::null_mut(),
                );
                let ids = String::from_utf16_lossy(&buf).to_uppercase();
                if ok == 0 || !ids.contains("USB\\VID_16C0&PID_05DC") {
                    continue;
                }
                result = (|| {
                    let class = wide(USBDEVICE);
                    if SetupDiSetDeviceRegistryPropertyW(
                        devs,
                        &mut data,
                        SPDRP_CLASSGUID,
                        class.as_ptr().cast(),
                        (class.len() * 2) as u32,
                    ) == 0
                    {
                        return Err(format!("клас пристрою: {}", last()));
                    }
                    let mut params: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
                    params.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
                    if SetupDiGetDeviceInstallParamsW(devs, &data, &mut params) == 0 {
                        return Err(last());
                    }
                    // тека Windows — від самої системи: змінну SystemRoot міг підмінити інший процес користувача
                    let mut dir = [0u16; 260];
                    let n = GetSystemWindowsDirectoryW(dir.as_mut_ptr(), dir.len() as u32) as usize;
                    let tail = wide(r"\INF\winusb.inf");
                    if n == 0 || n + tail.len() > params.DriverPath.len() {
                        return Err("не знайдено теки Windows".into());
                    }
                    let inf = [&dir[..n], &tail].concat();
                    params.DriverPath[..inf.len()].copy_from_slice(&inf);
                    params.Flags |= DI_ENUMSINGLEINF;
                    params.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
                    if SetupDiSetDeviceInstallParamsW(devs, &data, &params) == 0 {
                        return Err(last());
                    }
                    if SetupDiBuildDriverInfoList(devs, &mut data, SPDIT_CLASSDRIVER) == 0 {
                        return Err(format!("список драйверів: {}", last()));
                    }
                    let mut drv: SP_DRVINFO_DATA_V2_W = std::mem::zeroed();
                    drv.cbSize = std::mem::size_of::<SP_DRVINFO_DATA_V2_W>() as u32;
                    if SetupDiEnumDriverInfoW(devs, &data, SPDIT_CLASSDRIVER, 0, &mut drv) == 0 {
                        return Err("у Windows не знайдено драйвера WinUSB".into());
                    }
                    let mut reboot = 0;
                    if DiInstallDevice(std::ptr::null_mut(), devs, &data, &drv, 0, &mut reboot) == 0 {
                        return Err(format!("встановлення: {}", last()));
                    }
                    Ok(())
                })();
                break;
            }
            SetupDiDestroyDeviceInfoList(devs);
            result
        }
    }

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    /// Nitor запускається разом із Windows.
    pub fn autostart() -> bool {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY).and_then(|k| k.get_value::<String, _>("Nitor")).is_ok()
    }

    /// Відкриває провідник із виділеним файлом.
    pub fn reveal(path: &str) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        // explorer не розбирає «/select,» у лапках, тож шлях беремо в лапки окремо
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn set_autostart(on: bool) -> Result<(), String> {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY).map_err(|e| e.to_string())?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            k.set_value("Nitor", &format!("\"{}\"", exe.display())).map_err(|e| e.to_string())
        } else {
            match k.delete_value("Nitor") {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        }
    }

    /// Ярлик на цей nitor.exe на робочому столі чи в меню «Пуск» (з ідентифікатором програми, як в інсталяторі).
    pub fn create_shortcut(start_menu: bool) -> Result<std::path::PathBuf, String> {
        use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            IPersistFile,
        };
        use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
        use windows::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
        };
        use windows::core::{HSTRING, Interface, PROPVARIANT};
        let e = |e: windows::core::Error| e.message();
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        unsafe {
            let id = if start_menu { &FOLDERID_Programs } else { &FOLDERID_Desktop };
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(e)?;
            let dir = p.to_string().map_err(|e| e.to_string());
            CoTaskMemFree(Some(p.0 as _));
            let link = std::path::PathBuf::from(dir?).join("Nitor.lnk");
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(e)?;
            sl.SetPath(&HSTRING::from(exe.as_os_str())).map_err(e)?;
            if let Some(d) = exe.parent() {
                sl.SetWorkingDirectory(&HSTRING::from(d.as_os_str())).map_err(e)?;
            }
            sl.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0).map_err(e)?;
            sl.SetDescription(&HSTRING::from("Nitor — керування RGB-прожекторами")).map_err(e)?;
            let store: IPropertyStore = sl.cast().map_err(e)?;
            store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(super::APP_ID)).map_err(e)?;
            store.Commit().map_err(e)?;
            if let Some(d) = link.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let pf: IPersistFile = sl.cast().map_err(e)?;
            pf.Save(&HSTRING::from(link.as_os_str()), true).map_err(e)?;
            Ok(link)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    pub struct Guard;

    pub fn single_instance() -> Option<Guard> {
        Some(Guard)
    }

    pub fn signal_existing() {}

    pub fn listen_show(_flag: Arc<AtomicBool>, _ctx: egui::Context) {}

    pub fn listen_quit(_flag: Arc<AtomicBool>, _ctx: egui::Context) {}

    pub fn work_area() -> Option<egui::Rect> {
        None
    }

    pub fn set_restore_size(_hwnd: isize, _size: egui::Vec2) {}

    pub fn set_app_id() {
        let _ = super::APP_ID;
    }

    pub fn system_reduce_motion() -> bool {
        false
    }

    // shortcut: без Windows вважаємо місцевий час UTC (програма — для Windows), для розробки на Linux цього досить
    pub fn local_offset_min() -> i32 {
        0
    }

    pub fn autostart() -> bool {
        false
    }

    /// Відкриває теку файлу.
    pub fn reveal(path: &str) -> Result<(), String> {
        let dir = std::path::Path::new(path).parent().unwrap_or(std::path::Path::new("."));
        std::process::Command::new("xdg-open").arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn install_winusb_elevated() -> Result<(), String> {
        Err("драйвер WinUSB потрібен лише у Windows".into())
    }

    pub fn install_winusb() -> Result<(), String> {
        install_winusb_elevated()
    }

    pub fn set_autostart(_on: bool) -> Result<(), String> {
        Err("автозапуск доступний лише у Windows".into())
    }

    pub fn create_shortcut(_start_menu: bool) -> Result<std::path::PathBuf, String> {
        Err("ярлики доступні лише у Windows".into())
    }
}

pub use imp::*;
