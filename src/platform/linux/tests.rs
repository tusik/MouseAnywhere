// These tests take control of a display. Run serially in a disposable Xvfb.
use super::*;
use crate::{
    clipboard::{Change, Clipboard},
    platform::Injector,
    router::{Router, HOME},
    wire::{Link, Packet},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[test]
#[ignore = "requires isolated Xvfb"]
fn xtest_focus_and_release() {
    let desktop = session_screen(false).unwrap().into();
    let mut injector = Injector::default();
    injector.apply(Packet::Focus(true), &desktop);
    injector.apply(Packet::Move(100, 200), &desktop);
    injector.apply(Packet::Button(0, true), &desktop);
    injector.apply(Packet::Key(0xa2, true), &desktop);
    RECEIVER.with(|cell| {
        let d = cell.get().unwrap();
        let pointer = || d.conn.query_pointer(d.root).unwrap().reply().unwrap();
        let p = pointer();
        assert_eq!((p.root_x, p.root_y), (100, 200));
        assert!(p
            .mask
            .contains(x::KeyButMask::BUTTON1 | x::KeyButMask::CONTROL));
        injector.apply(Packet::Focus(false), &desktop);
        injector.apply(Packet::Move(0, 0), &desktop);
        let p = pointer();
        assert_eq!((p.root_x, p.root_y), (100, 200));
        assert!(!p
            .mask
            .intersects(x::KeyButMask::BUTTON1 | x::KeyButMask::CONTROL));
    });
}

#[test]
#[ignore = "requires isolated Xvfb"]
fn edge_crossing_and_emergency_return() {
    let d = Desktop::open().unwrap();
    let mut r = Router::new(d.size);
    r.hotkeys = false;
    let (tx, rx) = crossbeam_channel::unbounded();
    r.add(
        1,
        "peer".into(),
        d.size,
        Link {
            platform: None,
            layout_sync: false,
            fast: tx.clone(),
            normal: tx,
            closed: Arc::default(),
        },
    );
    let router = Arc::new(Mutex::new(r));
    let stop = Arc::new(AtomicBool::new(false));
    let worker = thread::spawn({
        let stop = stop.clone();
        let router = router.clone();
        move || capture(router, stop)
    });

    let center = (d.size.w as i16 / 2, d.size.h as i16 / 2);
    // Keep moving to the edge until capture has observed a local position.
    for _ in 0..50 {
        d.input(x::MOTION_NOTIFY_EVENT, 0, center.0, center.1)
            .unwrap();
        thread::sleep(Duration::from_millis(24));
        d.input(x::MOTION_NOTIFY_EVENT, 0, d.size.w as i16 - 1, center.1)
            .unwrap();
        if rx.recv_timeout(Duration::from_millis(35)) == Ok(Packet::Focus(true)) {
            break;
        }
    }
    let next = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(next(), Packet::Move(4, center.1.into()));
    // The center warp follows successful keyboard and pointer grabs.
    for _ in 0..100 {
        if d.conn
            .query_pointer(d.root)
            .unwrap()
            .reply()
            .unwrap()
            .root_x
            == center.0
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    for key in [0x41, HOME] {
        let code = d.keys.code(key).unwrap();
        d.input(x::KEY_PRESS_EVENT, code, 0, 0).unwrap();
        d.input(x::KEY_RELEASE_EVENT, code, 0, 0).unwrap();
    }
    assert_eq!(next(), Packet::Key(0x41, true));
    assert_eq!(next(), Packet::Key(0x41, false));
    assert_eq!(next(), Packet::Focus(false));
    assert!(!router.lock().unwrap().remote());
    stop.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
}

#[test]
#[ignore = "requires isolated Xvfb"]
fn clipboard_ignores_initial_content_and_own_writes() {
    let mut owner = arboard::Clipboard::new().unwrap();
    owner.set_text("old").unwrap();
    assert_eq!(owner.get_text().unwrap(), "old");
    let mut clip = Clipboard::open().unwrap();
    let poll = |c: &mut Clipboard| c.poll(&[1; 32], true, false);
    assert!(poll(&mut clip).is_none());
    for value in ["first", "second"] {
        owner.set_text(value).unwrap();
        assert_eq!(owner.get_text().unwrap(), value);
        assert!(matches!(poll(&mut clip),Some(Change::Text(s)) if s==value));
    }
    assert!(clip.put("remote".into()));
    assert_eq!(owner.get_text().unwrap(), "remote");
    assert!(poll(&mut clip).is_none());
    let file = tempfile::NamedTempFile::new().unwrap();
    owner.set().file_list(&[file.path()]).unwrap();
    assert_eq!(owner.get().file_list().unwrap(), [file.path()]);
    assert!(matches!(poll(&mut clip), Some(Change::Other)));
}
