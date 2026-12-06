//! Windows notification-area (tray) icon implemented with raw Win32 calls.
//! A dedicated thread owns a hidden window and its message loop. The UI polls
//! the atomic flags each frame; no new dependencies are required.

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::OnceLock;

    use eframe::egui;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
        DispatchMessageW, GetCursorPos, GetMessageW, KillTimer, MF_STRING, MSG, RegisterClassW,
        SetForegroundWindow, SetTimer, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
        TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
        WM_RBUTTONUP, WM_TIMER, WNDCLASSW, PostQuitMessage, PostMessageW,
    };

    const TRAY_MESSAGE: u32 = WM_APP + 1;
    const MENU_OPEN: usize = 1;
    const MENU_EXIT: usize = 2;
    const ICON_ID: u32 = 1;
    const TIMER_ID: usize = 1;

    static SHOW_REQUEST: AtomicBool = AtomicBool::new(false);
    static EXIT_REQUEST: AtomicBool = AtomicBool::new(false);
    static HIDDEN: AtomicBool = AtomicBool::new(false);
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static HWND_VALUE: AtomicIsize = AtomicIsize::new(0);
    static CTX: OnceLock<egui::Context> = OnceLock::new();

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn repaint() {
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
    }

    unsafe fn notify_data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = ICON_ID;
        data
    }

    unsafe fn show_menu(hwnd: HWND, ko: bool) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let open = wide(if ko { "열기" } else { "Open" });
            let exit = wide(if ko { "종료" } else { "Exit" });
            AppendMenuW(menu, MF_STRING, MENU_OPEN, open.as_ptr());
            AppendMenuW(menu, MF_STRING, MENU_EXIT, exit.as_ptr());
            let mut point = POINT { x: 0, y: 0 };
            GetCursorPos(&mut point);
            // Required so the menu closes when the user clicks elsewhere.
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            match command as usize {
                MENU_OPEN => {
                    SHOW_REQUEST.store(true, Ordering::Release);
                    repaint();
                }
                MENU_EXIT => {
                    EXIT_REQUEST.store(true, Ordering::Release);
                    repaint();
                }
                _ => {}
            }
        }
    }

    static KOREAN: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                TRAY_MESSAGE => {
                    match (lparam as u32) & 0xFFFF {
                        WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                            SHOW_REQUEST.store(true, Ordering::Release);
                            repaint();
                        }
                        WM_RBUTTONUP => show_menu(hwnd, KOREAN.load(Ordering::Relaxed)),
                        _ => {}
                    }
                    0
                }
                WM_TIMER => {
                    // Keep the hidden window ticking so monitoring continues.
                    if HIDDEN.load(Ordering::Relaxed) {
                        repaint();
                    }
                    0
                }
                WM_CLOSE => {
                    KillTimer(hwnd, TIMER_ID);
                    let data = notify_data(hwnd);
                    Shell_NotifyIconW(NIM_DELETE, &data);
                    DefWindowProcW(hwnd, msg, wparam, lparam);
                    0
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }

    pub fn is_running() -> bool {
        RUNNING.load(Ordering::Acquire)
    }

    pub fn start(ctx: &egui::Context, icon: egui::IconData, korean: bool) {
        if RUNNING.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = CTX.set(ctx.clone());
        KOREAN.store(korean, Ordering::Relaxed);
        let tip = if korean { "채널 감시 실행 중" } else { "Channel watch running" };
        let spawned = std::thread::Builder::new().name("tray-icon".into()).spawn(move || unsafe {
            let class_name = wide("YtDlpGuiTrayWindow");
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(wnd_proc);
            class.lpszClassName = class_name.as_ptr();
            RegisterClassW(&class);
            let title = wide("yt-dlp-gui tray");
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                RUNNING.store(false, Ordering::Release);
                return;
            }
            // Icon from RGBA (BGRA order, alpha channel drives transparency).
            let mut bgra = Vec::with_capacity(icon.rgba.len());
            for px in icon.rgba.chunks_exact(4) {
                bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
            let and_mask = vec![0u8; (icon.width as usize).div_ceil(8) * icon.height as usize];
            let hicon = CreateIcon(
                std::ptr::null_mut(),
                icon.width as i32,
                icon.height as i32,
                1,
                32,
                and_mask.as_ptr(),
                bgra.as_ptr(),
            );
            let mut data = notify_data(hwnd);
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            data.uCallbackMessage = TRAY_MESSAGE;
            data.hIcon = hicon;
            for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
                *slot = unit;
            }
            Shell_NotifyIconW(NIM_ADD, &data);
            HWND_VALUE.store(hwnd as isize, Ordering::Release);
            SetTimer(hwnd, TIMER_ID, 1000, None);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            RUNNING.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            RUNNING.store(false, Ordering::Release);
        }
    }

    pub fn set_hidden(hidden: bool) {
        HIDDEN.store(hidden, Ordering::Relaxed);
    }

    pub fn take_show_request() -> bool {
        SHOW_REQUEST.swap(false, Ordering::AcqRel)
    }

    pub fn take_exit_request() -> bool {
        EXIT_REQUEST.swap(false, Ordering::AcqRel)
    }

    /// Removes the icon and ends the tray thread.
    pub fn shutdown() {
        let hwnd = HWND_VALUE.swap(0, Ordering::AcqRel);
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
            }
            // Give the tray thread a moment to delete the icon before exit.
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use eframe::egui;
    pub fn is_running() -> bool { false }
    pub fn start(_ctx: &egui::Context, _icon: egui::IconData, _korean: bool) {}
    pub fn set_hidden(_hidden: bool) {}
    pub fn take_show_request() -> bool { false }
    pub fn take_exit_request() -> bool { false }
    pub fn shutdown() {}
}

pub(crate) use imp::*;
