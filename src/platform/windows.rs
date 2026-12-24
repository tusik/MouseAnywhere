use crate::i18n::Message;
use crate::{
    desktop::{Desktop, Monitor},
    router::Shared,
    wire::{Packet, Screen},
};
use std::{
    cell::RefCell,
    collections::HashSet,
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use windows_sys::Win32::{
    Foundation::{BOOL, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
    System::{
        LibraryLoader::GetModuleHandleW,
        Power::{SetThreadExecutionState, ES_DISPLAY_REQUIRED},
    },
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Default)]
pub(super) struct DisplayWake;

impl DisplayWake {
    pub(super) fn wake(&mut self) -> bool {
        // Without ES_CONTINUOUS this only resets the display idle timer once.
        unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) != 0 }
    }
}

pub(super) fn desktop() -> Desktop {
    unsafe extern "system" fn collect(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
        let monitors = &mut *(data as *mut Vec<Monitor>);
        let r = &*rect;
        monitors.push(Monitor {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        });
        1
    }
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut monitors = Vec::new();
        if EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(collect),
            std::ptr::addr_of_mut!(monitors) as LPARAM,
        ) != 0
        {
            if let Some(desktop) = Desktop::from_monitors(monitors) {
                return desktop;
            }
        }
        Screen {
            w: GetSystemMetrics(SM_CXSCREEN),
            h: GetSystemMetrics(SM_CYSCREEN),
        }
        .into()
    }
}
pub fn check_receiver_access() -> Result<(), Message> {
    Ok(())
}
pub fn clipboard_revision() -> u64 {
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() as u64 }
}
pub fn has_file_list() -> bool {
    const CF_HDROP: u32 = 15;
    unsafe { windows_sys::Win32::System::DataExchange::IsClipboardFormatAvailable(CF_HDROP) != 0 }
}

thread_local! {static ROUTE:RefCell<Option<Shared>>=const {RefCell::new(None)};}

fn route(f: impl FnOnce(&mut crate::router::Router) -> bool) -> bool {
    ROUTE.with_borrow(|slot| {
        let Some(router) = slot else { return false };
        let Ok(mut r) = router.lock() else {
            return false;
        };
        let handled = f(&mut r);
        let warp = r.warp.take();
        drop(r);
        if let Some((x, y)) = warp {
            unsafe {
                SetCursorPos(x, y);
            }
        }
        handled
    })
}

unsafe extern "system" fn keyboard_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let e = &*(l as *const KBDLLHOOKSTRUCT);
        if e.flags & LLKHF_INJECTED == 0
            && route(|r| r.input(Packet::Key(e.vkCode as u16, e.flags & LLKHF_UP == 0)))
        {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}

unsafe extern "system" fn mouse_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let e = &*(l as *const MSLLHOOKSTRUCT);
        if e.flags & LLMHF_INJECTED == 0
            && route(|r| {
                let msg = w as u32;
                let scroll = (e.mouseData as i32) >> 16;
                match msg {
                    WM_MOUSEMOVE => {
                        let mut prev: POINT = zeroed();
                        if GetCursorPos(&mut prev) == 0 {
                            return false;
                        }
                        r.motion(e.pt.x, e.pt.y, e.pt.x - prev.x, e.pt.y - prev.y)
                    }
                    WM_LBUTTONDOWN | WM_LBUTTONUP => {
                        r.input(Packet::Button(0, msg == WM_LBUTTONDOWN))
                    }
                    WM_RBUTTONDOWN | WM_RBUTTONUP => {
                        r.input(Packet::Button(1, msg == WM_RBUTTONDOWN))
                    }
                    WM_MBUTTONDOWN | WM_MBUTTONUP => {
                        r.input(Packet::Button(2, msg == WM_MBUTTONDOWN))
                    }
                    WM_MOUSEWHEEL => r.input(Packet::Wheel(0, scroll)),
                    WM_MOUSEHWHEEL => r.input(Packet::Wheel(scroll, 0)),
                    _ => r.remote(),
                }
            })
        {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}

// Keep the two low-level hooks on a dedicated message thread. Never do network I/O here.
pub fn capture(router: Shared, stop: Arc<AtomicBool>) -> Result<(), Message> {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        ROUTE.set(Some(router));
        let module = GetModuleHandleW(null_mut());
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0);
        let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0);
        let timer = SetTimer(null_mut(), 0, 50, None);
        let mut ok = !mouse.is_null() && !keyboard.is_null() && timer != 0;
        let mut msg: MSG = zeroed();
        while ok && !stop.load(Ordering::Acquire) {
            ok = GetMessageW(&mut msg, null_mut(), 0, 0) > 0;
            if msg.message == WM_TIMER {
                route(|_| false);
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(mouse);
        UnhookWindowsHookEx(keyboard);
        KillTimer(null_mut(), timer);
        ROUTE.set(None);
        if !ok {
            return Err(Message::WindowsAccess);
        }
    }
    Ok(())
}

fn mouse(flags: u32, data: i32) {
    unsafe {
        let mut event: INPUT = zeroed();
        event.r#type = INPUT_MOUSE;
        event.Anonymous.mi.dwFlags = flags;
        event.Anonymous.mi.mouseData = data as u32;
        SendInput(1, &event, size_of::<INPUT>() as i32);
    }
}
pub(super) fn move_to((x, y): (i32, i32), _: &HashSet<u8>) {
    unsafe {
        SetCursorPos(x, y);
    }
}
pub(super) fn key(k: u16, down: bool, _: &HashSet<u16>) {
    unsafe {
        let mut event: INPUT = zeroed();
        event.r#type = INPUT_KEYBOARD;
        event.Anonymous.ki.wVk = k;
        let ext = matches!(
            k,
            0x21..=0x28 | 0x2d | 0x2e | 0x5b | 0x5c | 0x6f | 0xa3 | 0xa5
        );
        event.Anonymous.ki.dwFlags =
            if ext { KEYEVENTF_EXTENDEDKEY } else { 0 } | if down { 0 } else { KEYEVENTF_KEYUP };
        SendInput(1, &event, size_of::<INPUT>() as i32);
    }
}
pub(super) fn button(b: u8, down: bool, _: (i32, i32)) {
    let flags = match (b, down) {
        (0, true) => MOUSEEVENTF_LEFTDOWN,
        (0, false) => MOUSEEVENTF_LEFTUP,
        (1, true) => MOUSEEVENTF_RIGHTDOWN,
        (1, false) => MOUSEEVENTF_RIGHTUP,
        (_, true) => MOUSEEVENTF_MIDDLEDOWN,
        (_, false) => MOUSEEVENTF_MIDDLEUP,
    };
    mouse(flags, 0)
}
pub(super) fn wheel(x: i32, y: i32) {
    if y != 0 {
        mouse(MOUSEEVENTF_WHEEL, y)
    }
    if x != 0 {
        mouse(MOUSEEVENTF_HWHEEL, x)
    }
}
