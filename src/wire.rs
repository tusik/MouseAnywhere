pub mod pairing;
use crate::desktop::{Desktop, Monitor};
use crate::i18n::Message;
use crate::router::{Cell, Direction, EdgeRange, LOCAL};
use crossbeam_channel::{bounded, Receiver, Sender};
use pairing::Auth;
use serde::{Deserialize, Serialize};
use snow::{Builder, TransportState};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

pub const CHUNK: usize = 32 * 1024;
pub const MAX_TEXT: usize = 48 * 1024;
pub type Id = u64;
pub type DeviceId = [u8; 16];
pub type Key = [u8; 32];
pub const MAX_RECEIVERS: usize = 8;
const LAYOUT_SYNC: u8 = 1;
const MONITORS: u8 = 2;
const MAX_MONITORS: usize = 64;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Screen {
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Mac,
}

// v0.2.x peers use this field solely for Ctrl/Command mapping. Linux uses
// Windows-style modifiers. A new enum variant would break older decoders.
pub const LOCAL_PLATFORM: Platform = if cfg!(target_os = "macos") {
    Platform::Mac
} else {
    Platform::Windows
};

// Display IDs are scoped to the host's current session. Do not send saved
// device identities, pairing records or offline screen positions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenLayout {
    pub screens: Vec<(Id, String, Cell)>,
    pub routes: Vec<(Id, Direction, Id, Direction)>,
    pub active: Id,
    pub edge_range: Option<EdgeRange>,
}

impl ScreenLayout {
    pub fn valid_for(&self, receiver: Id) -> bool {
        let contains = |id| self.screens.iter().any(|s| s.0 == id);
        (2..=MAX_RECEIVERS + 1).contains(&self.screens.len())
            && receiver != LOCAL
            && contains(LOCAL)
            && contains(receiver)
            && contains(self.active)
            && self
                .screens
                .iter()
                .enumerate()
                .all(|(i, (id, name, cell))| {
                    valid_name(name)
                        && cell.0.unsigned_abs() <= MAX_RECEIVERS as u32
                        && cell.1.unsigned_abs() <= MAX_RECEIVERS as u32
                        && !self.screens[..i].iter().any(|s| s.0 == *id || s.2 == *cell)
                })
            && self.routes.len() <= self.screens.len() * Direction::ALL.len()
            && self
                .routes
                .iter()
                .all(|&(a, _, b, _)| a != b && contains(a) && contains(b))
            && self
                .edge_range
                .is_none_or(|r| r.start < r.end && r.end <= 100)
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub enum Packet {
    Hello(String, Screen),
    Ping,
    Focus(bool),
    Move(i32, i32),
    Key(u16, bool),
    Button(u8, bool),
    Wheel(i32, i32),
    ClipboardEnabled(bool),
    Text(String),
    Offer(String, u64),
    Accept(bool),
    Data(Vec<u8>),
    End,
    Receipt(bool),
    FileSync(bool),
    ClipStart(Id, Vec<(String, u64)>),
    ClipData(Vec<u8>),
    ClipFinish(bool),
    ClipResult(Id, bool),
    Layout(Id, Box<ScreenLayout>),
}

#[derive(Clone)]
pub struct Link {
    pub platform: Option<Platform>,
    pub layout_sync: bool,
    pub fast: Sender<Packet>,
    pub normal: Sender<Packet>,
    pub closed: Arc<AtomicBool>,
}
impl Link {
    pub fn send(&self, p: Packet) -> bool {
        if self.normal.try_send(p).is_err() {
            self.close();
            return false;
        }
        true
    }
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
    pub fn dead(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

pub enum Event {
    Joined(Id, String, Desktop, Link, Option<DeviceId>),
    Message(Id, Packet),
    Left(Id),
    Failed(Message),
}

fn read_frame(stream: &mut TcpStream, buf: &mut [u8]) -> io::Result<usize> {
    let mut size = [0; 2];
    stream.read_exact(&mut size)?;
    let n = u16::from_be_bytes(size) as usize;
    if n == 0 || n > buf.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.read_exact(&mut buf[..n])?;
    Ok(n)
}

fn write_frame(stream: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    let n = u16::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut frame = Vec::with_capacity(data.len() + 2);
    frame.extend_from_slice(&n.to_be_bytes());
    frame.extend_from_slice(data);
    stream.write_all(&frame)
}

#[cfg(test)]
fn handshake(stream: &mut TcpStream, host: bool, key: &Key) -> Result<TransportState> {
    handshake_with_first(stream, host, key, None)
}

fn handshake_with_first(
    stream: &mut TcpStream,
    host: bool,
    key: &Key,
    first: Option<&[u8]>,
) -> Result<TransportState> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let builder = Builder::new("Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s".parse()?)
        .prologue(b"MouseAnywhere/1")
        .psk(0, key);
    Ok(exchange_nn(stream, host, builder, first)?.into_transport_mode()?)
}

// Both uses of NN exchange exactly two empty handshake messages. Only the
// established link has a PSK. Pairing authenticates its own transcript in the UI.
fn exchange_nn(
    stream: &mut TcpStream,
    host: bool,
    builder: Builder<'_>,
    mut first: Option<&[u8]>,
) -> Result<snow::HandshakeState> {
    let mut state = if host {
        builder.build_responder()?
    } else {
        builder.build_initiator()?
    };
    let mut buf = [0u8; 128];
    for _ in 0..2 {
        if state.is_my_turn() {
            let n = state.write_message(&[], &mut buf)?;
            write_frame(stream, &buf[..n])?;
        } else if let Some(hello) = first.take() {
            state.read_message(hello, &mut [])?;
        } else {
            let n = read_frame(stream, &mut buf)?;
            state.read_message(&buf[..n], &mut [])?;
        }
    }
    Ok(state)
}

type Cipher = Arc<Mutex<TransportState>>;
fn read_payload<'a>(
    stream: &mut TcpStream,
    cipher: &Cipher,
    encrypted: &mut [u8],
    plain: &'a mut [u8],
) -> Result<&'a [u8]> {
    let n = read_frame(stream, encrypted)?;
    let len = cipher
        .lock()
        .unwrap()
        .read_message(&encrypted[..n], plain)?;
    Ok(&plain[..len])
}

fn receive(
    stream: &mut TcpStream,
    cipher: &Cipher,
    encrypted: &mut [u8],
    plain: &mut [u8],
) -> Result<Packet> {
    Ok(postcard::from_bytes(read_payload(
        stream, cipher, encrypted, plain,
    )?)?)
}

struct Hello {
    name: String,
    desktop: Desktop,
    platform: Option<Platform>,
    device: Option<DeviceId>,
    layout_sync: bool,
}

// Original clients decode only the Hello prefix with postcard::from_bytes.
// Keep that prefix intact so mixed-version pairs can still use basic features.
fn decode_hello(bytes: &[u8]) -> Result<Hello> {
    let (Packet::Hello(name, size), extra) = postcard::take_from_bytes(bytes)? else {
        return Err("invalid handshake".into());
    };
    if !valid_name(&name) || !(32..=65536).contains(&size.w) || !(32..=65536).contains(&size.h) {
        return Err("invalid device".into());
    }
    let mut hello = Hello {
        name,
        desktop: size.into(),
        platform: None,
        device: None,
        layout_sync: false,
    };
    if !extra.is_empty() {
        let (platform, extra) = postcard::take_from_bytes(extra)?;
        hello.platform = Some(platform);
        if !extra.is_empty() {
            let (device, features) = postcard::take_from_bytes(extra)?;
            hello.device = Some(device);
            if let Some((&flags, data)) = features.split_first() {
                hello.layout_sync = flags & LAYOUT_SYNC != 0;
                if flags & MONITORS != 0 {
                    let (count, mut rest) = postcard::take_from_bytes::<usize>(data)?;
                    if !(1..=MAX_MONITORS).contains(&count) {
                        return Err("invalid monitor count".into());
                    }
                    let mut monitors = Vec::with_capacity(count);
                    for _ in 0..count {
                        let (monitor, tail) = postcard::take_from_bytes::<Monitor>(rest)?;
                        monitors.push(monitor);
                        rest = tail;
                    }
                    hello.desktop = Desktop::from_monitors(monitors)
                        .filter(|d| d.size == size && d.native((0, 0)) == (0, 0))
                        .ok_or("invalid monitor layout")?;
                }
            }
        }
    }
    Ok(hello)
}

fn send(stream: &mut TcpStream, cipher: &Cipher, p: &impl Serialize, buf: &mut [u8]) -> Result<()> {
    let bytes = postcard::to_allocvec(p)?;
    let len = cipher.lock().unwrap().write_message(&bytes, buf)?;
    write_frame(stream, &buf[..len])?;
    Ok(())
}

fn writer(
    mut stream: TcpStream,
    cipher: Cipher,
    fast: Receiver<Packet>,
    normal: Receiver<Packet>,
    closed: Arc<AtomicBool>,
) {
    let mut buf = vec![0; 65535];
    while !closed.load(Ordering::Acquire) {
        let msg = crossbeam_channel::select_biased! {
            recv(fast) -> p => p,
            recv(normal) -> p => p,
            default(Duration::from_millis(500)) => Ok(Packet::Ping)
        };
        let Ok(p) = msg else { break };
        if send(&mut stream, &cipher, &p, &mut buf).is_err() {
            break;
        }
    }
    closed.store(true, Ordering::Release);
    let _ = stream.shutdown(Shutdown::Both);
}

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 128
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub fn connect(
    mut stream: TcpStream,
    auth: Auth,
    name: String,
    desktop: impl Into<Desktop>,
    device: DeviceId,
    events: Sender<Event>,
) -> Result<()> {
    let verified = auth.negotiate(&mut stream, &name, device)?;
    let cipher = verified.cipher.clone();
    let mut encrypted = vec![0; 65535];
    let mut plain = vec![0; 65535];
    let desktop = desktop.into();
    let hello = Packet::Hello(name, desktop.size);
    let prefix = (hello, LOCAL_PLATFORM, device);
    // Only the controller routes remote deltas. Legacy peers ignore the suffix.
    if !auth.host && (2..=MAX_MONITORS).contains(&desktop.monitors.len()) {
        send(
            &mut stream,
            &cipher,
            &(prefix, LAYOUT_SYNC | MONITORS, &desktop.monitors),
            &mut encrypted,
        )?;
    } else {
        send(&mut stream, &cipher, &(prefix, LAYOUT_SYNC), &mut encrypted)?;
    }
    let Hello {
        name,
        desktop,
        platform,
        device,
        layout_sync,
    } = decode_hello(read_payload(
        &mut stream,
        &cipher,
        &mut encrypted,
        &mut plain,
    )?)?;
    let id = rand::random::<Id>().max(1);
    let (fast, input) = bounded(512);
    let (normal, data) = bounded(16);
    let closed = Arc::new(AtomicBool::new(false));
    verified.activate(&auth, device, &name, &closed, stream.peer_addr()?.ip())?;
    let link = Link {
        platform,
        layout_sync,
        fast,
        normal,
        closed: closed.clone(),
    };
    let output = stream.try_clone()?;
    let tx_cipher = cipher.clone();
    thread::spawn(move || writer(output, tx_cipher, input, data, closed));
    events
        .send(Event::Joined(id, name, desktop, link.clone(), device))
        .map_err(|_| "stopped")?;
    while !link.dead() {
        match receive(&mut stream, &cipher, &mut encrypted, &mut plain) {
            Ok(Packet::Ping) => (),
            Ok(packet) => {
                if events
                    .send_timeout(Event::Message(id, packet), Duration::from_secs(1))
                    .is_err()
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    link.close();
    let _ = events.send(Event::Left(id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn hello_is_compatible_with_original_clients() {
        let hello = Packet::Hello("Mac".into(), Screen { w: 800, h: 600 });
        let old = postcard::to_allocvec(&hello).unwrap();
        let new = postcard::to_allocvec(&(&hello, Platform::Mac)).unwrap();
        assert_eq!(decode_hello(&old).unwrap().platform, None);
        assert_eq!(decode_hello(&new).unwrap().platform, Some(Platform::Mac));
        assert_eq!(postcard::from_bytes::<Packet>(&new).unwrap(), hello);
        let identified = postcard::to_allocvec(&(&hello, Platform::Mac, [7u8; 16])).unwrap();
        assert_eq!(decode_hello(&identified).unwrap().device, Some([7; 16]));
        assert!(!decode_hello(&identified).unwrap().layout_sync);
        let extended =
            postcard::to_allocvec(&(&hello, Platform::Mac, [7u8; 16], LAYOUT_SYNC)).unwrap();
        assert!(decode_hello(&extended).unwrap().layout_sync);
        assert_eq!(
            postcard::from_bytes::<(Packet, Platform, DeviceId)>(&extended).unwrap(),
            (hello, Platform::Mac, [7; 16])
        );
    }

    #[test]
    fn monitor_suffix_is_backward_compatible_and_checked_against_desktop_size() {
        let size = Screen { w: 300, h: 200 };
        let hello = Packet::Hello("PC".into(), size);
        let encode = |monitors: &[Monitor]| {
            postcard::to_allocvec(&(
                (&hello, Platform::Windows, [1u8; 16]),
                LAYOUT_SYNC | MONITORS,
                monitors,
            ))
            .unwrap()
        };
        let left = Monitor {
            left: 0,
            top: 0,
            right: 100,
            bottom: 200,
        };
        let right = Monitor {
            left: 100,
            top: 20,
            right: 300,
            bottom: 120,
        };
        let bytes = encode(&[left, right]);
        let decoded = decode_hello(&bytes).unwrap();
        assert!(decoded.layout_sync);
        assert_eq!(decoded.desktop.monitors, [left, right]);
        assert_eq!(postcard::from_bytes::<Packet>(&bytes).unwrap(), hello);
        assert!(decode_hello(&encode(&[left])).is_err());
        assert!(decode_hello(&encode(&[left, Monitor { top: 120, ..right }])).is_err());
        assert!(decode_hello(&encode(&[left; MAX_MONITORS + 1])).is_err());
        assert!(decode_hello(&bytes[..bytes.len() - 1]).is_err());
    }

    fn next(rx: &Receiver<Event>) -> Event {
        rx.recv_timeout(Duration::from_secs(5))
            .expect("timed out waiting for peer")
    }

    #[test]
    fn live_session_moves_input_and_file_then_closes() {
        use crate::{router::Router, transfer::Transfer};
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        let size = Screen { w: 1920, h: 1080 };
        let (a, host) = bounded(32);
        let (b, client) = bounded(32);
        let server = thread::spawn(move || {
            connect(
                socket.accept().unwrap().0,
                Auth {
                    host: true,
                    manual: [7; 32],
                    hub: Default::default(),
                    method: Default::default(),
                    stop: Default::default(),
                },
                "主机".into(),
                size,
                [1; 16],
                a,
            )
        });
        let hub = pairing::Hub::default();
        let receiver_hub = hub.clone();
        let receiver = thread::spawn(move || {
            connect(
                TcpStream::connect(addr).unwrap(),
                Auth {
                    host: false,
                    manual: [7; 32],
                    hub: receiver_hub,
                    method: Default::default(),
                    stop: Default::default(),
                },
                "客机".into(),
                Desktop::from_monitors(vec![
                    Monitor {
                        left: -640,
                        top: -100,
                        right: 0,
                        bottom: 980,
                    },
                    Monitor {
                        left: 0,
                        top: 0,
                        right: 1280,
                        bottom: 720,
                    },
                ])
                .unwrap(),
                [2; 16],
                b,
            )
        });
        let Event::Joined(id, name, remote, tx, device) = next(&host) else {
            panic!()
        };
        assert_eq!(device, Some([2; 16]));
        let Event::Joined(_, _, _, rx, _) = next(&client) else {
            panic!()
        };
        assert_eq!(
            hub.take_connected_host(),
            Some(pairing::LastHost::Manual(std::net::Ipv4Addr::LOCALHOST))
        );
        assert_eq!(name, "客机");
        assert_eq!(remote.size, size);
        assert_eq!(remote.monitors.len(), 2);
        assert_eq!(remote.entry(Direction::Down, 900), (900, 815));
        assert_eq!(tx.platform, Some(LOCAL_PLATFORM));
        assert!(tx.layout_sync && rx.layout_sync);
        let layout = ScreenLayout {
            screens: vec![(LOCAL, "主机".into(), (0, 0)), (id, name.clone(), (0, -1))],
            routes: vec![(LOCAL, Direction::Up, id, Direction::Down)],
            active: LOCAL,
            edge_range: Some(EdgeRange::FULL),
        };
        assert!(tx.send(Packet::Layout(id, Box::new(layout.clone()))));
        let Event::Message(_, Packet::Layout(receiver_id, received)) = next(&client) else {
            panic!("missing layout")
        };
        assert_eq!(receiver_id, id);
        assert_eq!(*received, layout);
        let mut router = Router::new(size);
        router.add(id, name, remote, tx.clone());
        router.motion(1919, 300, 5, 0);
        router.input(Packet::Key(65, true));
        router.home();
        for expected in [
            Packet::Focus(true),
            Packet::Move(4, 300),
            Packet::Key(65, true),
            Packet::Focus(false),
        ] {
            let Event::Message(_, msg) = next(&client) else {
                panic!()
            };
            assert_eq!(msg, expected);
        }
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("example.bin");
        let saved = temp.path().join("saved.bin");
        let bytes = vec![0xff; CHUNK * 2 + 1];
        std::fs::write(&original, &bytes).unwrap();
        let mut sender = Transfer::default();
        let mut target = Transfer::default();
        sender.offer(&original, &rx);
        let Event::Message(_, offer) = next(&host) else {
            panic!()
        };
        target.receive(offer, &tx);
        target.answer(Some(saved.clone()), &tx);
        let Event::Message(_, accept) = next(&client) else {
            panic!()
        };
        sender.receive(accept, &rx);
        sender.pump(&rx);
        for _ in 0..4 {
            let Event::Message(_, packet) = next(&host) else {
                panic!()
            };
            target.receive(packet, &tx);
        }
        let Event::Message(_, receipt) = next(&client) else {
            panic!()
        };
        assert_eq!(receipt, Packet::Receipt(true));
        assert_eq!(std::fs::read(saved).unwrap(), bytes);
        rx.close();
        assert!(matches!(next(&host), Event::Left(..)));
        server.join().unwrap().unwrap();
        receiver.join().unwrap().unwrap();
    }
    #[test]
    fn authenticated_roundtrip_and_wrong_key() {
        for valid in [true, false] {
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = socket.local_addr().unwrap();
            let server = thread::spawn(move || {
                let mut s = socket.accept().unwrap().0;
                let Ok(state) = handshake(&mut s, true, &[1; 32]) else {
                    return false;
                };
                let cipher = Arc::new(Mutex::new(state));
                let p = receive(&mut s, &cipher, &mut [0; 100], &mut [0; 100]).unwrap();
                send(&mut s, &cipher, &p, &mut [0; 100]).unwrap();
                true
            });
            let mut s = TcpStream::connect(addr).unwrap();
            let state = handshake(&mut s, false, &[if valid { 1 } else { 2 }; 32]);
            assert_eq!(state.is_ok(), valid);
            if let Ok(state) = state {
                let cipher = Arc::new(Mutex::new(state));
                let packet = Packet::Text("你好".into());
                send(&mut s, &cipher, &packet, &mut [0; 100]).unwrap();
                assert_eq!(
                    receive(&mut s, &cipher, &mut [0; 100], &mut [0; 100]).unwrap(),
                    packet
                );
            }
            assert_eq!(server.join().unwrap(), valid);
        }
    }
}
