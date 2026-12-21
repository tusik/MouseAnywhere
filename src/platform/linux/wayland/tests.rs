// Exercise real D-Bus wire signatures and EI frames on a private session bus.
// No compositor, user permission dialog or real input devices are involved.
use super::*;
use crate::router::Router;
use portal::Response;
use reis::{
    eis,
    handshake::EisHandshaker,
    request::{EisRequest, EisRequestConverter},
    PendingRequestResult,
};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};
use zbus::{
    message::Header,
    zvariant::{OwnedFd, OwnedObjectPath, Value},
    Connection as Bus,
};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SESSION: &str = "/org/freedesktop/portal/desktop/session/test/mock";

struct Remote {
    socket: Mutex<Option<UnixStream>>,
    deny: Arc<AtomicBool>,
}

async fn respond(
    bus: &Bus,
    header: Header<'_>,
    options: Response,
    status: u32,
    result: Response,
) -> OwnedObjectPath {
    let sender = header
        .sender()
        .unwrap()
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let token = <&str>::try_from(&options["handle_token"]).unwrap();
    let path = OwnedObjectPath::try_from(format!("{PATH}/request/{sender}/{token}")).unwrap();
    bus.emit_signal(
        None::<&str>,
        &path,
        "org.freedesktop.portal.Request",
        "Response",
        &(status, result),
    )
    .await
    .unwrap();
    path
}

fn session() -> Response {
    Response::from([(
        "session_handle".into(),
        Value::from(SESSION).try_into().unwrap(),
    )])
}

#[zbus::interface(name = "org.freedesktop.portal.RemoteDesktop")]
impl Remote {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    async fn create_session(
        &self,
        options: Response,
        #[zbus(connection)] bus: &Bus,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        respond(bus, header, options, 0, session()).await
    }
    async fn select_devices(
        &self,
        path: OwnedObjectPath,
        options: Response,
        #[zbus(connection)] bus: &Bus,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert_eq!(path.as_str(), SESSION);
        assert_eq!(u32::try_from(&options["types"]).unwrap(), 3);
        respond(bus, header, options, 0, Response::new()).await
    }
    async fn start(
        &self,
        _path: OwnedObjectPath,
        _parent: &str,
        options: Response,
        #[zbus(connection)] bus: &Bus,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        respond(
            bus,
            header,
            options,
            u32::from(self.deny.load(Ordering::Acquire)),
            Response::from([("devices".into(), 3_u32.into())]),
        )
        .await
    }
    #[zbus(name = "ConnectToEIS")]
    fn connect(&self, _path: OwnedObjectPath, _options: Response) -> OwnedFd {
        let socket = self.socket.lock().unwrap().take().unwrap();
        std::os::fd::OwnedFd::from(socket).into()
    }
}

fn request(ctx: &eis::Context) -> eis::Request {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(result) = ctx.pending_request() {
            if let PendingRequestResult::Request(req) = result {
                return req;
            }
            panic!("invalid EI request");
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for EI request"
        );
        ctx.read().unwrap();
        thread::sleep(Duration::from_millis(1));
    }
}

fn server(socket: UnixStream) -> (eis::Context, EisRequestConverter, reis::request::Device) {
    socket.set_nonblocking(true).unwrap();
    let ctx = eis::Context::new(socket).unwrap();
    let mut handshake = EisHandshaker::new(&ctx, 1);
    let response = loop {
        if let Some(r) = handshake.handle_request(request(&ctx)).unwrap() {
            break r;
        }
    };
    let mut server = EisRequestConverter::new(&ctx, response, 1);
    let caps = Cap::Keyboard | Cap::Pointer | Cap::PointerAbsolute | Cap::Button | Cap::Scroll;
    let seat = server.handle().add_seat(Some("test"), caps);
    ctx.flush().unwrap();
    loop {
        server.handle_request(request(&ctx)).unwrap();
        if let Some(EisRequest::Bind(bind)) = server.next_request() {
            let device = seat.add_device(
                Some("mock"),
                eis::device::DeviceType::Virtual,
                bind.capabilities,
                |d| {
                    d.device().region(10, 20, 800, 600, 1.);
                },
            );
            device.resumed();
            ctx.flush().unwrap();
            return (ctx, server, device);
        }
    }
}

#[test]
#[ignore = "requires dbus-run-session"]
fn private_bus_receiver() {
    assert!(std::env::var_os("MOUSEANYWHERE_PRIVATE_TEST_BUS").is_some());
    let (socket, peer) = UnixStream::pair().unwrap();
    let deny = Arc::new(AtomicBool::new(true));
    let bus = block_on(
        zbus::connection::Builder::session()
            .unwrap()
            .name(NAME)
            .unwrap()
            .serve_at(
                PATH,
                Remote {
                    socket: Mutex::new(Some(socket)),
                    deny: deny.clone(),
                },
            )
            .unwrap()
            .build(),
    )
    .unwrap();
    let stop = AtomicBool::new(false);
    assert!(matches!(
        Wayland::open(false, &stop),
        Err(Message::WaylandDenied)
    ));
    deny.store(false, Ordering::Release);
    let (done, wait) = crossbeam_channel::bounded(1);
    let worker = thread::spawn(move || {
        let (ctx, mut server, _device) = server(peer);
        let mut moved = false;
        let mut keys = vec![];
        loop {
            server.handle_request(request(&ctx)).unwrap();
            while let Some(event) = server.next_request() {
                match event {
                    EisRequest::PointerMotionAbsolute(e) => {
                        moved = (e.dx_absolute, e.dy_absolute) == (110., 220.)
                    }
                    EisRequest::KeyboardKey(e) => keys.push(e.key),
                    EisRequest::DeviceStopEmulating(_) => {
                        assert!(moved);
                        assert_eq!(keys, [30, 30]);
                        done.send(()).unwrap();
                        return;
                    }
                    _ => (),
                }
            }
        }
    });
    let (mut backend, size) = Wayland::open(false, &stop).unwrap();
    assert_eq!(size, Screen { w: 800, h: 600 });
    let router = Arc::new(Mutex::new(Router::new(size)));
    for packet in [
        Packet::Focus(true),
        Packet::Move(100, 200),
        Packet::Key(65, true),
        Packet::Key(65, false),
        Packet::Focus(false),
    ] {
        backend.send(packet);
    }
    backend.pump(&router).unwrap();
    wait.recv_timeout(Duration::from_secs(6)).unwrap();
    worker.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    while backend.pump(&router).is_ok() {
        assert!(Instant::now() < deadline, "disconnect not detected");
        thread::sleep(Duration::from_millis(5));
    }
    drop(bus);
}

struct Host {
    socket: Mutex<Option<UnixStream>>,
    active: Arc<AtomicBool>,
}

#[zbus::interface(name = "org.freedesktop.portal.InputCapture")]
impl Host {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    fn create_session2(&self, _options: Response) -> Response {
        let path = zbus::zvariant::ObjectPath::try_from(SESSION).unwrap();
        Response::from([("session_handle".into(), path.into())])
    }

    async fn start(
        &self,
        _path: OwnedObjectPath,
        _parent: &str,
        options: Response,
        #[zbus(connection)] bus: &Bus,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert_eq!(u32::try_from(&options["capabilities"]).unwrap(), 3);
        respond(
            bus,
            header,
            options,
            0,
            Response::from([("capabilities".into(), 3_u32.into())]),
        )
        .await
    }

    #[zbus(name = "ConnectToEIS")]
    fn connect(&self, _path: OwnedObjectPath, _options: Response) -> OwnedFd {
        std::os::fd::OwnedFd::from(self.socket.lock().unwrap().take().unwrap()).into()
    }

    async fn get_zones(
        &self,
        _path: OwnedObjectPath,
        options: Response,
        #[zbus(connection)] bus: &Bus,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        let zones = Value::from(vec![(800u32, 600u32, 0i32, 0i32)]);
        respond(
            bus,
            header,
            options,
            0,
            Response::from([
                ("zones".into(), zones.try_into().unwrap()),
                ("zone_set".into(), 1_u32.into()),
            ]),
        )
        .await
    }

    async fn set_pointer_barriers(
        &self,
        _path: OwnedObjectPath,
        options: Response,
        items: Vec<Response>,
        set: u32,
        #[zbus(connection)] bus: &Bus,
        #[zbus(header)] header: Header<'_>,
    ) -> OwnedObjectPath {
        assert_eq!(set, 1);
        assert_eq!(items.len(), 1);
        assert_eq!(u32::try_from(&items[0]["barrier_id"]).unwrap(), 1);
        let empty = Value::from(Vec::<u32>::new());
        respond(
            bus,
            header,
            options,
            0,
            Response::from([("failed_barriers".into(), empty.try_into().unwrap())]),
        )
        .await
    }

    async fn enable(
        &self,
        path: OwnedObjectPath,
        _options: Response,
        #[zbus(connection)] bus: &Bus,
    ) {
        let props = Response::from([
            ("activation_id".into(), 42u32.into()),
            ("barrier_id".into(), 1u32.into()),
            (
                "cursor_position".into(),
                Value::from((802., 201.)).try_into().unwrap(),
            ),
        ]);
        bus.emit_signal(
            None::<&str>,
            PATH,
            "org.freedesktop.portal.InputCapture",
            "Activated",
            &(path, props),
        )
        .await
        .unwrap();
        self.active.store(true, Ordering::Release);
    }

    fn release(&self, _path: OwnedObjectPath, options: Response) {
        assert_eq!(u32::try_from(&options["activation_id"]).unwrap(), 42);
        self.active.store(false, Ordering::Release);
    }
}

#[test]
#[ignore = "requires dbus-run-session"]
fn private_bus_host() {
    use crate::wire::Link;
    assert!(std::env::var_os("MOUSEANYWHERE_PRIVATE_TEST_BUS").is_some());
    let (socket, peer) = UnixStream::pair().unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let bus = block_on(
        zbus::connection::Builder::session()
            .unwrap()
            .name(NAME)
            .unwrap()
            .serve_at(
                PATH,
                Host {
                    socket: Mutex::new(Some(socket)),
                    active: active.clone(),
                },
            )
            .unwrap()
            .build(),
    )
    .unwrap();
    let (command, wait) = crossbeam_channel::bounded(1);
    let worker = thread::spawn(move || {
        let (ctx, _server, device) = server(peer);
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        device.start_emulating(42);
        device
            .interface::<eis::Pointer>()
            .unwrap()
            .motion_relative(13., 4.);
        device.frame(1);
        let keyboard = device.interface::<eis::Keyboard>().unwrap();
        keyboard.key(68, eis::keyboard::KeyState::Press);
        device.frame(2);
        ctx.flush().unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    let (mut backend, size) = Wayland::open(true, &AtomicBool::new(false)).unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let router = Arc::new(Mutex::new(Router::new(size)));
    backend.pump(&router).unwrap();
    assert!(!active.load(Ordering::Acquire));
    router.lock().unwrap().add(
        1,
        "peer".into(),
        size,
        Link {
            fast: tx.clone(),
            normal: tx,
            platform: None,
            layout_sync: true,
            closed: Arc::default(),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut until = |remote: bool| {
        while router.lock().unwrap().remote() != remote {
            assert!(Instant::now() < deadline);
            backend.pump(&router).unwrap();
            thread::sleep(Duration::from_millis(4));
        }
    };
    until(true);
    assert_eq!(rx.try_recv(), Ok(Packet::Focus(true)));
    assert_eq!(rx.try_recv(), Ok(Packet::Move(4, 201)));
    command.send(()).unwrap();
    until(false);
    assert_eq!(rx.try_recv(), Ok(Packet::Move(17, 205)));
    assert_eq!(rx.try_recv(), Ok(Packet::Focus(false)));
    assert!(!active.load(Ordering::Acquire));
    command.send(()).unwrap();
    worker.join().unwrap();
    drop(bus);
}
