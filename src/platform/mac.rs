use crate::i18n::Message;
use crate::{
    desktop::{Desktop, Monitor},
    router::Shared,
    wire::{Packet, Screen},
};
use std::{
    collections::HashSet,
    ffi::c_void,
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
type Ref = *mut c_void;

#[derive(Clone, Copy)]
#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
struct Rect {
    origin: Point,
    width: f64,
    height: f64,
}
type Callback = unsafe extern "C" fn(Ref, u32, Ref, Ref) -> Ref;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionDeclareUserActivity(
        name: *const objc2_foundation::NSString,
        user_type: u32,
        assertion_id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion_id: u32) -> i32;
}

#[derive(Default)]
pub(super) struct DisplayWake {
    assertion: u32,
}

impl DisplayWake {
    pub(super) fn wake(&mut self) -> bool {
        // The user is at the physical display. IOKit times out the activity using
        // the display sleep setting and expects the last ID on subsequent calls.
        const USER_ACTIVE_LOCAL: u32 = 0;
        let name = objc2_foundation::ns_string!("MouseAnywhere pointer entered display");
        unsafe {
            IOPMAssertionDeclareUserActivity(name, USER_ACTIVE_LOCAL, &mut self.assertion) == 0
        }
    }
}

impl Drop for DisplayWake {
    fn drop(&mut self) {
        if self.assertion != 0 {
            unsafe { IOPMAssertionRelease(self.assertion) };
        }
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> Rect;
    fn CGWarpMouseCursorPosition(pt: Point) -> i32;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        cb: Callback,
        ctx: Ref,
    ) -> Ref;
    fn CGEventTapEnable(tap: Ref, on: bool);
    fn CGEventGetIntegerValueField(e: Ref, field: u32) -> i64;
    fn CGEventGetLocation(e: Ref) -> Point;
    fn CGEventGetFlags(e: Ref) -> u64;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventSetFlags(e: Ref, flags: u64);
    fn CGEventCreateMouseEvent(source: Ref, kind: u32, pt: Point, button: u32) -> Ref;
    fn CGEventCreateScrollWheelEvent2(
        source: Ref,
        units: u32,
        count: u32,
        y: i32,
        x: i32,
        z: i32,
    ) -> Ref;
    fn CGEventPost(tap: u32, event: Ref);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(loop_ref: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(loop_ref: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, once: bool) -> i32;
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRelease(object: Ref);
}

// Index is the Quartz hardware keycode. Values are the shared virtual key numbers.
const KEYS: [u16; 128] = [
    65, 83, 68, 70, 72, 71, 90, 88, 67, 86, 0, 66, 81, 87, 69, 82, 89, 84, 49, 50, 51, 52, 54, 53,
    187, 57, 55, 189, 56, 48, 221, 79, 85, 219, 73, 80, 13, 76, 74, 222, 75, 186, 220, 188, 191,
    78, 77, 190, 9, 32, 192, 8, 0, 27, 92, 91, 160, 20, 164, 162, 161, 165, 163, 0, 128, 110, 0,
    106, 0, 107, 0, 144, 175, 174, 173, 111, 13, 0, 109, 129, 130, 0, 96, 97, 98, 99, 100, 101,
    102, 103, 131, 104, 105, 0, 0, 0, 116, 117, 118, 114, 119, 120, 0, 122, 0, 124, 127, 125, 0,
    121, 0, 123, 0, 126, 45, 36, 33, 46, 115, 35, 113, 34, 112, 37, 39, 40, 38, 0,
];

fn flags(k: u16) -> u64 {
    match k {
        20 => 1 << 16,
        160 | 161 => 1 << 17,
        162 | 163 => 1 << 18,
        164 | 165 => 1 << 19,
        91 | 92 => 1 << 20,
        _ => 0,
    }
}
pub(super) fn desktop() -> Desktop {
    let mut ids = [0; 64];
    let mut count = 0;
    if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) } == 0 {
        let monitors = ids[..count as usize]
            .iter()
            .map(|&id| {
                let r = unsafe { CGDisplayBounds(id) };
                Monitor {
                    left: r.origin.x as i32,
                    top: r.origin.y as i32,
                    right: (r.origin.x + r.width) as i32,
                    bottom: (r.origin.y + r.height) as i32,
                }
            })
            .collect();
        if let Some(desktop) = Desktop::from_monitors(monitors) {
            return desktop;
        }
    }
    let bounds = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    Screen {
        w: bounds.width as i32,
        h: bounds.height as i32,
    }
    .into()
}
pub fn clipboard_revision() -> u64 {
    objc2::rc::autoreleasepool(|_| {
        objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u64
    })
}
pub fn has_file_list() -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
    objc2::rc::autoreleasepool(|_| {
        NSPasteboard::generalPasteboard()
            .types()
            .is_some_and(|types| types.containsObject(unsafe { NSPasteboardTypeFileURL }))
    })
}
pub fn check_receiver_access() -> Result<(), Message> {
    if unsafe { CGPreflightPostEventAccess() } {
        Ok(())
    } else {
        Err(Message::MacAccess)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Control,
    Monitor,
}

impl Permission {
    fn settings_url(self) -> String {
        let pane = if objc2::available!(macos = 13.0) {
            "com.apple.settings.PrivacySecurity.extension"
        } else {
            "com.apple.preference.security"
        };
        let anchor = match self {
            Self::Control => "Privacy_Accessibility",
            Self::Monitor => "Privacy_ListenEvent",
        };
        format!("x-apple.systempreferences:{pane}?{anchor}")
    }

    fn open_settings(self) -> bool {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};
        objc2::rc::autoreleasepool(|_| {
            NSURL::URLWithString(&NSString::from_str(&self.settings_url()))
                .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
        })
    }

    fn allowed(self) -> bool {
        unsafe {
            match self {
                Self::Control => CGPreflightPostEventAccess(),
                Self::Monitor => CGPreflightListenEventAccess(),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessAction {
    Idle,
    SettingsOpened(Permission),
    OpenFailed(Permission),
}

pub struct AccessReport {
    pub post: bool,
    pub listen: Option<bool>,
    pub executable: std::path::PathBuf,
    pub action: AccessAction,
}

impl AccessReport {
    pub fn ready(&self) -> bool {
        self.post && self.listen != Some(false)
    }

    pub fn app_path(&self) -> &std::path::Path {
        self.executable
            .ancestors()
            .find(|p| p.extension().is_some_and(|ext| ext == "app"))
            .unwrap_or(&self.executable)
    }

    pub fn reveal_in_finder(&self) {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSArray, NSString, NSURL};
        objc2::rc::autoreleasepool(|_| {
            let path = NSString::from_str(&self.app_path().to_string_lossy());
            let url = NSURL::fileURLWithPath(&path);
            NSWorkspace::sharedWorkspace()
                .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
        });
    }

    // Only the corresponding button may trigger a system prompt.
    pub fn request(&mut self, permission: Permission) {
        self.request_with(
            permission,
            |p| {
                p.allowed()
                    || unsafe {
                        match p {
                            Permission::Control => CGRequestPostEventAccess(),
                            Permission::Monitor => CGRequestListenEventAccess(),
                        }
                    }
            },
            Permission::open_settings,
        );
    }

    fn request_with(
        &mut self,
        permission: Permission,
        request: impl FnOnce(Permission) -> bool,
        open: impl FnOnce(Permission) -> bool,
    ) {
        let allowed = match permission {
            Permission::Control => &mut self.post,
            Permission::Monitor => match &mut self.listen {
                Some(listen) => listen,
                None => return,
            },
        };
        if *allowed {
            return;
        }
        *allowed = request(permission);
        // macOS may remember a denial and return without showing another prompt.
        self.action = if *allowed {
            AccessAction::Idle
        } else if open(permission) {
            AccessAction::SettingsOpened(permission)
        } else {
            AccessAction::OpenFailed(permission)
        };
    }
}

pub fn access_report(controller: bool) -> AccessReport {
    AccessReport {
        post: Permission::Control.allowed(),
        listen: controller.then(|| Permission::Monitor.allowed()),
        executable: std::env::current_exe().unwrap_or_default(),
        action: AccessAction::Idle,
    }
}

struct Context {
    router: Shared,
    tap: Ref,
}
unsafe extern "C" fn callback(_: Ref, kind: u32, event: Ref, user: Ref) -> Ref {
    let ctx = &*(user as *const Context);
    if kind >= 0xfffffffe {
        if let Ok(mut r) = ctx.router.lock() {
            r.home();
        }
        CGEventTapEnable(ctx.tap, true);
        return event;
    }
    if event.is_null() {
        return event;
    }
    let Ok(mut r) = ctx.router.lock() else {
        return event;
    };
    let field = |f| CGEventGetIntegerValueField(event, f) as i32;
    let block = match kind {
        5..=7 | 27 => {
            let p = CGEventGetLocation(event);
            r.motion(p.x.floor() as i32, p.y.floor() as i32, field(4), field(5))
        }
        1..=4 | 25 | 26 => {
            let b = field(3);
            if (0..3).contains(&b) {
                r.input(Packet::Button(b as u8, matches!(kind, 1 | 3 | 25)))
            } else {
                r.remote()
            }
        }
        10..=12 => {
            let k = KEYS.get(field(9) as usize).copied().unwrap_or(0);
            let down = kind == 10 || (kind == 12 && CGEventGetFlags(event) & flags(k) != 0);
            if k == 0 {
                r.remote()
            } else {
                r.input(Packet::Key(k, down))
            }
        }
        22 => r.input(Packet::Wheel(
            field(12).saturating_mul(-120),
            field(11).saturating_mul(120),
        )),
        _ => false,
    };
    if let Some(p) = r.warp.take() {
        CGWarpMouseCursorPosition(point(p));
    }
    if block {
        null_mut()
    } else {
        event
    }
}

pub fn capture(router: Shared, stop: Arc<AtomicBool>) -> Result<(), Message> {
    unsafe {
        let mut ctx = Context {
            router,
            tap: null_mut(),
        };
        let mask = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27]
            .iter()
            .fold(0u64, |acc, k| acc | (1u64 << k));
        ctx.tap = CGEventTapCreate(1, 0, 0, mask, callback, (&mut ctx as *mut Context).cast());
        if ctx.tap.is_null() {
            let reason = if !CGPreflightPostEventAccess() {
                Message::MacControl
            } else if !CGPreflightListenEventAccess() {
                Message::MacMonitor
            } else {
                Message::MacLocked
            };
            return Err(reason);
        }
        let source = CFMachPortCreateRunLoopSource(null_mut(), ctx.tap, 0);
        if source.is_null() {
            CFRelease(ctx.tap);
            return Err(Message::MacListener);
        }
        let run = CFRunLoopGetCurrent();
        CFRunLoopAddSource(run, source, kCFRunLoopDefaultMode);
        CGEventTapEnable(ctx.tap, true);
        while !stop.load(Ordering::Acquire) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
            if let Ok(mut r) = ctx.router.lock() {
                if let Some(p) = r.warp.take() {
                    CGWarpMouseCursorPosition(point(p));
                }
            }
        }
        CGEventTapEnable(ctx.tap, false);
        CFRunLoopRemoveSource(run, source, kCFRunLoopDefaultMode);
        CFMachPortInvalidate(ctx.tap);
        CFRelease(source);
        CFRelease(ctx.tap);
        Ok(())
    }
}
fn point((x, y): (i32, i32)) -> Point {
    Point {
        x: x as f64,
        y: y as f64,
    }
}
unsafe fn post(e: Ref) {
    if !e.is_null() {
        CGEventPost(0, e);
        CFRelease(e);
    }
}
pub(super) fn key(k: u16, down: bool, held: &HashSet<u16>) {
    let Some(code) = KEYS.iter().position(|&v| v == k) else {
        return;
    };
    unsafe {
        let e = CGEventCreateKeyboardEvent(null_mut(), code as u16, down);
        if !e.is_null() {
            CGEventSetFlags(e, held.iter().fold(0, |f, &v| f | flags(v)));
            post(e);
        }
    }
}
pub(super) fn button(b: u8, down: bool, pos: (i32, i32)) {
    let kind = [1, 3, 25][b as usize] + u32::from(!down);
    unsafe {
        post(CGEventCreateMouseEvent(
            null_mut(),
            kind,
            point(pos),
            b as u32,
        ));
    }
}
pub(super) fn move_to(pos: (i32, i32), buttons: &HashSet<u8>) {
    let (kind, b) = match buttons.iter().min() {
        Some(0) => (6, 0),
        Some(1) => (7, 1),
        Some(2) => (27, 2),
        _ => (5, 0),
    };
    unsafe {
        post(CGEventCreateMouseEvent(null_mut(), kind, point(pos), b));
    }
}
pub(super) fn wheel(x: i32, y: i32) {
    unsafe {
        post(CGEventCreateScrollWheelEvent2(
            null_mut(),
            0,
            2,
            y / 3,
            -x / 3,
            0,
        ));
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    fn report(listen: Option<bool>) -> AccessReport {
        AccessReport {
            post: false,
            listen,
            executable: "/Applications/MouseAnywhere.app/Contents/MacOS/MouseAnywhere".into(),
            action: AccessAction::Idle,
        }
    }

    #[test]
    fn receiver_only_requests_control_and_reveals_the_bundle() {
        let mut r = report(None);
        assert_eq!(
            r.app_path(),
            std::path::Path::new("/Applications/MouseAnywhere.app")
        );
        r.request_with(Permission::Monitor, |_| panic!(), |_| panic!());
        assert!(!r.ready());
        r.request_with(Permission::Control, |_| true, |_| panic!());
        assert!(r.ready());
        r.request_with(Permission::Control, |_| panic!(), |_| panic!());
    }

    #[test]
    fn host_permissions_have_separate_prompts_and_settings() {
        let mut r = report(Some(false));
        for p in [Permission::Control, Permission::Monitor] {
            assert!(!r.ready());
            r.request_with(p, |_| false, |target| target == p);
            assert_eq!(r.action, AccessAction::SettingsOpened(p));
            r.request_with(p, |_| false, |_| false);
            assert_eq!(r.action, AccessAction::OpenFailed(p));
            r.request_with(p, |target| target == p, |_| panic!());
            assert_eq!(r.action, AccessAction::Idle);
        }
        assert!(r.ready());
        assert!(Permission::Control
            .settings_url()
            .ends_with("?Privacy_Accessibility"));
        assert!(Permission::Monitor
            .settings_url()
            .ends_with("?Privacy_ListenEvent"));
    }

    #[test]
    #[ignore = "opens the macOS privacy pane for manual inspection"]
    fn reveal_control_settings() {
        assert!(Permission::Control.open_settings());
    }
}
