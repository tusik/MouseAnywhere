//! New connections start with UKEY2. Only an approved pair receives a random
//! per-device PSK. Both new and returning peers then use the normal Noise link.
use super::Cipher;
use super::{handshake_with_first, read_frame, write_frame, DeviceId, Key, Result};
use crypto_provider_rustcrypto::RustCrypto;
use rand::random;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::{IpAddr, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};
use ukey2_connections::{
    D2DConnectionContextV1, D2DHandshakeContext, HandshakeImplementation,
    InitiatorD2DHandshakeContext, NextProtocol, ServerD2DHandshakeContext,
};

const PAIR: &[u8] = b"MA2:pair";
const RESUME: &[u8] = b"MA2:resume:";
const TIMEOUT: Duration = Duration::from_secs(60);
const CONTEXT: &[u8] = b"MouseAnywhere/pair/2";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    #[default]
    Manual,
    Pair(Option<DeviceId>),
    Resume(DeviceId),
}

// Only this public metadata goes into settings.json. The ticket selects a key,
// never authenticates a peer. Authentication is completed by Noise.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    pub ticket: DeviceId,
    pub device: DeviceId,
    pub name: String,
    pub ip: IpAddr,
    pub local_host: bool,
}

impl Record {
    #[cfg(not(test))]
    fn entry(&self) -> keyring::Result<keyring::Entry> {
        let account = format!(
            "pair-{}-{}",
            hex::encode(self.device),
            hex::encode(self.ticket)
        );
        keyring::Entry::new("local.mouseanywhere.desktop", &account)
    }

    #[cfg(test)]
    fn entry(&self) -> keyring::Result<Arc<keyring::Entry>> {
        use std::sync::LazyLock;
        type Store = HashMap<(DeviceId, DeviceId), Arc<keyring::Entry>>;
        static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Mutex::default);
        let mut store = STORE.lock().unwrap();
        Ok(store
            .entry((self.device, self.ticket))
            .or_insert_with(|| {
                Arc::new(keyring::Entry::new_with_credential(Box::<
                    keyring::mock::MockCredential,
                >::default(
                )))
            })
            .clone())
    }
}

struct Trusted {
    record: Record,
    key: Option<Key>,
    connection: Weak<AtomicBool>,
}

#[derive(Clone)]
pub struct Prompt {
    pub name: String,
    pub ip: IpAddr,
    pub code: u32,
    pub deadline: Instant,
    pub accepted: bool,
    id: u64,
}

#[derive(Default)]
struct State {
    enabled: bool,
    last: Option<Instant>,
    prompt: Option<Prompt>,
    peers: HashMap<DeviceId, Trusted>,
    dirty: bool,
    storage_error: bool,
}

#[derive(Clone, Default)]
pub struct Hub(Arc<Mutex<State>>);

impl Hub {
    pub fn load(records: &[Record], enabled: bool) -> Self {
        let mut state = State {
            enabled,
            ..State::default()
        };
        for record in records {
            let key = record
                .entry()
                .and_then(|e| e.get_password())
                .ok()
                .and_then(|s| crate::settings::parse_key(&s));
            state.storage_error |= key.is_none();
            state.peers.insert(
                record.ticket,
                Trusted {
                    record: record.clone(),
                    key,
                    connection: Weak::new(),
                },
            );
        }
        Self(Arc::new(Mutex::new(state)))
    }

    pub fn sync(&self, records: &mut Vec<Record>) -> bool {
        let mut state = self.0.lock().unwrap();
        if std::mem::take(&mut state.dirty) {
            *records = state.peers.values().map(|p| p.record.clone()).collect();
            records.sort_by(|a, b| a.name.cmp(&b.name).then(a.ticket.cmp(&b.ticket)));
        }
        state.storage_error
    }

    pub fn enable(&self, enabled: bool) {
        let mut state = self.0.lock().unwrap();
        state.enabled = enabled;
    }

    pub fn online(&self, ticket: DeviceId) -> bool {
        self.0
            .lock()
            .unwrap()
            .peers
            .get(&ticket)
            .and_then(|p| p.connection.upgrade())
            .is_some_and(|c| !c.load(Ordering::Acquire))
    }

    pub fn disconnect(&self, ticket: DeviceId, forget: bool) {
        let mut state = self.0.lock().unwrap();
        if let Some(closed) = state
            .peers
            .get(&ticket)
            .and_then(|p| p.connection.upgrade())
        {
            closed.store(true, Ordering::Release);
        }
        if forget {
            if let Some(peer) = state.peers.remove(&ticket) {
                state.dirty = true;
                drop(state);
                let result = peer.record.entry().and_then(|e| e.delete_credential());
                if !matches!(result, Ok(()) | Err(keyring::Error::NoEntry)) {
                    self.0.lock().unwrap().storage_error = true;
                }
            }
        }
    }

    pub fn prompt(&self) -> Option<Prompt> {
        self.0.lock().unwrap().prompt.clone()
    }

    pub fn decide(&self, request: &Prompt, allow: bool) {
        let mut state = self.0.lock().unwrap();
        if let Some(p) = &mut state.prompt {
            if p.id == request.id {
                if allow && Instant::now() < p.deadline {
                    p.accepted = true;
                } else {
                    state.prompt = None;
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct Auth {
    pub host: bool,
    pub manual: Key,
    pub method: Method,
    pub hub: Hub,
    pub stop: Arc<AtomicBool>,
}

pub(super) struct Verified {
    pub cipher: Cipher,
    peer: Option<(Record, Key, bool)>,
}

impl Verified {
    // Do not register or deliver a Hello until the peer proves possession of
    // the PSK and its encrypted identity matches the one that was approved.
    pub fn activate(
        self,
        auth: &Auth,
        device: Option<DeviceId>,
        name: &str,
        closed: &Arc<AtomicBool>,
    ) -> Result<()> {
        if let Some((mut record, key, new)) = self.peer {
            if Some(record.device) != device || auth.stop.load(Ordering::Acquire) {
                return Err("different peer".into());
            }
            record.name = name.to_owned();
            let mut state = auth.hub.0.lock().unwrap();
            if new {
                if state.peers.contains_key(&record.ticket)
                    || state.peers.values().any(|p| {
                        p.record.device == record.device && p.record.local_host == auth.host
                    })
                {
                    return Err("already paired".into());
                }
                state.storage_error |= record
                    .entry()
                    .and_then(|entry| entry.set_password(&hex::encode(key)))
                    .is_err();
            } else {
                let peer = state.peers.get(&record.ticket).ok_or("revoked")?;
                if peer
                    .connection
                    .upgrade()
                    .is_some_and(|c| !c.load(Ordering::Acquire))
                {
                    return Err("already online".into());
                }
            }
            state.dirty = true;
            state.peers.insert(
                record.ticket,
                Trusted {
                    record,
                    key: Some(key),
                    connection: Arc::downgrade(closed),
                },
            );
        }
        Ok(())
    }
}

struct Request {
    hub: Hub,
    id: u64,
}
impl Drop for Request {
    fn drop(&mut self) {
        let mut state = self.hub.0.lock().unwrap();
        if state.prompt.as_ref().is_some_and(|p| p.id == self.id) {
            state.prompt = None;
        }
    }
}

fn ukey(stream: &mut TcpStream, host: bool) -> Result<(u32, D2DConnectionContextV1)> {
    let version = HandshakeImplementation::Spec;
    let protocol = NextProtocol::Aes256GcmSiv;
    let mut ctx: Box<dyn D2DHandshakeContext> = if host {
        Box::new(ServerD2DHandshakeContext::<RustCrypto>::new(
            version,
            &[protocol],
        ))
    } else {
        Box::new(InitiatorD2DHandshakeContext::<RustCrypto>::new(
            version,
            vec![protocol],
        ))
    };
    let mut buf = [0; 4096];
    for send in [!host, host, !host] {
        if send {
            write_frame(
                stream,
                &ctx.get_next_handshake_message()
                    .ok_or("missing handshake")?,
            )?;
        } else {
            let n = read_frame(stream, &mut buf)?;
            ctx.handle_handshake_message(&buf[..n])
                .map_err(|_| "invalid handshake")?;
        }
    }
    let bytes = ctx
        .completed_handshake()
        .map_err(|_| "incomplete handshake")?
        .auth_string::<RustCrypto>()
        .derive_array::<4>()
        .ok_or("no code")?;
    let channel = ctx
        .to_connection_context()
        .map_err(|_| "no pairing channel")?;
    Ok((u32::from_be_bytes(bytes) % 1_000_000, channel))
}

#[derive(Serialize, Deserialize)]
enum Control {
    Identity(DeviceId, String),
    Confirm(bool),
    Grant(DeviceId, Key),
}

fn put(s: &mut TcpStream, c: &mut D2DConnectionContextV1, msg: Control) -> Result<()> {
    let bytes =
        c.encode_message_to_peer::<RustCrypto>(&postcard::to_allocvec(&msg)?, Some(CONTEXT));
    Ok(write_frame(s, &bytes)?)
}
fn get(s: &mut TcpStream, c: &mut D2DConnectionContextV1) -> Result<Control> {
    let mut buf = [0; 2048];
    let n = read_frame(s, &mut buf)?;
    let bytes = c
        .decode_message_from_peer::<RustCrypto>(&buf[..n], Some(CONTEXT))
        .map_err(|_| "invalid pairing message")?;
    Ok(postcard::from_bytes(&bytes)?)
}

impl Auth {
    fn pair(
        &self,
        s: &mut TcpStream,
        name: &str,
        local: DeviceId,
        expected: Option<DeviceId>,
    ) -> Result<(Record, Key)> {
        if self.host {
            let mut state = self.hub.0.lock().unwrap();
            if !state.enabled
                || state.prompt.is_some()
                || state
                    .last
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            {
                return Err("pairing unavailable".into());
            }
            state.last = Some(Instant::now());
        }
        let (code, mut channel) = ukey(s, self.host)?;
        put(s, &mut channel, Control::Identity(local, name.into()))?;
        let Control::Identity(device, remote) = get(s, &mut channel)? else {
            return Err("missing identity".into());
        };
        if local == device || expected.is_some_and(|id| id != device) || !super::valid_name(&remote)
        {
            return Err("invalid identity".into());
        }
        let ip = s.peer_addr()?.ip();
        let deadline = Instant::now() + TIMEOUT;
        let id = random();
        {
            let mut state = self.hub.0.lock().unwrap();
            if state.prompt.is_some()
                || (self.host && !state.enabled)
                || self.stop.load(Ordering::Acquire)
                || state
                    .peers
                    .values()
                    .any(|p| p.record.local_host == self.host && p.record.device == device)
            {
                return Err("busy or already paired".into());
            }
            state.prompt = Some(Prompt {
                id,
                ip,
                name: remote.clone(),
                code,
                deadline,
                accepted: false,
            });
        }
        let _guard = Request {
            hub: self.hub.clone(),
            id,
        };
        let accepted = || -> Result<bool> {
            let state = self.hub.0.lock().unwrap();
            if (self.host && !state.enabled)
                || Instant::now() >= deadline
                || self.stop.load(Ordering::Acquire)
            {
                return Err("pairing expired".into());
            }
            Ok(state
                .prompt
                .as_ref()
                .filter(|p| p.id == id)
                .ok_or("cancelled")?
                .accepted)
        };
        // Lock-step heartbeats propagate cancellation without blocking the UI.
        // No keys, input or data are sent before both local decisions are positive.
        loop {
            let ours = accepted()?;
            put(s, &mut channel, Control::Confirm(ours))?;
            let Control::Confirm(theirs) = get(s, &mut channel)? else {
                return Err("expected confirmation".into());
            };
            if ours && theirs && accepted()? {
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
        let (ticket, key) = if self.host {
            let (ticket, key) = (random(), random());
            put(s, &mut channel, Control::Grant(ticket, key))?;
            (ticket, key)
        } else {
            let Control::Grant(ticket, key) = get(s, &mut channel)? else {
                return Err("missing grant".into());
            };
            (ticket, key)
        };
        accepted()?;
        Ok((
            Record {
                ticket,
                device,
                name: remote,
                ip,
                local_host: self.host,
            },
            key,
        ))
    }

    pub(super) fn negotiate(
        &self,
        s: &mut TcpStream,
        name: &str,
        local: DeviceId,
    ) -> Result<Verified> {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(4)))?;
        s.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut buf = [0; 128];
        let mut first = None;
        let method = if self.host {
            let n = read_frame(s, &mut buf)?;
            let hello = &buf[..n];
            if hello == PAIR {
                Method::Pair(None)
            } else if let Some(ticket) = hello.strip_prefix(RESUME) {
                Method::Resume(ticket.try_into()?)
            } else {
                first = Some(hello);
                Method::Manual
            }
        } else {
            match self.method {
                Method::Manual => (),
                Method::Pair(_) => write_frame(s, PAIR)?,
                Method::Resume(ticket) => write_frame(s, &[RESUME, &ticket].concat())?,
            }
            self.method
        };
        let peer = match method {
            Method::Manual => None,
            Method::Pair(expected) => {
                let (record, key) = self.pair(s, name, local, expected)?;
                Some((record, key, true))
            }
            Method::Resume(ticket) => {
                let state = self.hub.0.lock().unwrap();
                let known = state
                    .peers
                    .get(&ticket)
                    .filter(|p| p.record.local_host == self.host)
                    .ok_or("unknown device")?;
                let mut record = known.record.clone();
                record.ip = s.peer_addr()?.ip();
                Some((record, known.key.ok_or("missing key")?, false))
            }
        };
        let key = peer.as_ref().map_or(&self.manual, |(_, key, _)| key);
        let cipher = handshake_with_first(s, self.host, key, first)?;
        Ok(Verified {
            cipher: Arc::new(Mutex::new(cipher)),
            peer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{connect, Event, Screen};
    use crossbeam_channel::{bounded, Receiver};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    struct End {
        events: Receiver<Event>,
        task: JoinHandle<bool>,
    }

    fn session(server: &Hub, client: &Hub, method: Method, id: u8) -> (End, End) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let launch = |host: bool, hub: &Hub, socket: TcpStream| {
            let (tx, events) = bounded(16);
            let auth = Auth {
                host,
                manual: [0; 32],
                method,
                hub: hub.clone(),
                stop: Default::default(),
            };
            let device = if host { [1; 16] } else { [id; 16] };
            let task = thread::spawn(move || {
                connect(
                    socket,
                    auth,
                    if host { "主控机" } else { "Client" }.to_string(),
                    Screen { w: 1920, h: 1080 },
                    device,
                    tx,
                )
                .is_ok()
            });
            End { events, task }
        };
        let socket = TcpStream::connect(addr).unwrap();
        (
            launch(true, server, listener.accept().unwrap().0),
            launch(false, client, socket),
        )
    }

    fn wait_for_prompt(hub: &Hub) -> Prompt {
        let start = Instant::now();
        loop {
            if let Some(p) = hub.prompt() {
                return p;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "no pairing prompt"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn joined(end: &End) {
        assert!(matches!(
            end.events.recv_timeout(Duration::from_secs(5)),
            Ok(Event::Joined(..))
        ));
    }

    #[test]
    fn approvals_resume_and_revocation() {
        let a = Hub::load(&[], true);
        let b = Hub::default();
        let (host, client) = session(&a, &b, Method::Pair(Some([1; 16])), 2);
        let pa = wait_for_prompt(&a);
        let pb = wait_for_prompt(&b);
        assert_eq!(pa.code, pb.code);
        assert_eq!(pa.name, "Client");
        assert_eq!(pb.name, "主控机");
        a.decide(&pa, true);
        assert!(host
            .events
            .recv_timeout(Duration::from_millis(350))
            .is_err());
        assert!(client.events.is_empty());
        assert!(a.0.lock().unwrap().peers.is_empty());
        b.decide(&pb, true);
        joined(&host);
        joined(&client);
        let mut records = Vec::new();
        assert!(!a.sync(&mut records));
        let ticket = records[0].ticket;
        assert!(a.online(ticket) && b.online(ticket));
        let key = a.0.lock().unwrap().peers[&ticket].key.unwrap();
        assert!(!serde_json::to_string(&records)
            .unwrap()
            .contains(&hex::encode(key)));
        assert_eq!(Some(key), b.0.lock().unwrap().peers[&ticket].key);
        a.disconnect(ticket, false);
        assert!(host.task.join().unwrap() && client.task.join().unwrap());
        let mut client_records = Vec::new();
        assert!(!b.sync(&mut client_records));
        let a = Hub::load(&records, false);
        let b = Hub::load(&client_records, false);
        let (host, client) = session(&a, &b, Method::Resume(ticket), 2);
        joined(&host);
        joined(&client);
        assert!(a.prompt().is_none() && b.prompt().is_none());
        a.disconnect(ticket, true);
        assert!(host.task.join().unwrap() && client.task.join().unwrap());
        assert!(matches!(
            records[0].entry().unwrap().get_password(),
            Err(keyring::Error::NoEntry)
        ));
        a.sync(&mut records);
        assert!(records.is_empty());
        let (host, client) = session(&a, &b, Method::Resume(ticket), 2);
        assert!(!host.task.join().unwrap() && !client.task.join().unwrap());
    }

    #[test]
    fn expired_or_stale_decisions_do_not_approve_a_request() {
        let a = Hub::load(&[], true);
        let b = Hub::default();
        let (host, client) = session(&a, &b, Method::Pair(None), 2);
        let mut stale = wait_for_prompt(&a);
        stale.id = stale.id.wrapping_add(1);
        a.decide(&stale, true);
        assert!(!a.prompt().unwrap().accepted);
        let current = a.prompt().unwrap();
        a.0.lock().unwrap().prompt.as_mut().unwrap().deadline = Instant::now();
        a.decide(&current, true);
        assert!(a.prompt().is_none());
        assert!(!host.task.join().unwrap() && !client.task.join().unwrap());
        assert!(host.events.is_empty() && client.events.is_empty());
    }

    #[test]
    fn cancellation_and_discovery_off_never_grant_access() {
        for cancel_host in [true, false] {
            let a = Hub::load(&[], true);
            let b = Hub::default();
            let (host, client) = session(&a, &b, Method::Pair(None), 2);
            let pa = wait_for_prompt(&a);
            let pb = wait_for_prompt(&b);
            a.decide(&pa, !cancel_host);
            b.decide(&pb, cancel_host);
            assert!(!host.task.join().unwrap() && !client.task.join().unwrap());
            assert!(a.prompt().is_none() && b.prompt().is_none());
            assert!(a.0.lock().unwrap().peers.is_empty() && b.0.lock().unwrap().peers.is_empty());
            assert!(host.events.is_empty() && client.events.is_empty());
            a.enable(false);
            let (host, client) = session(&a, &b, Method::Pair(None), 2);
            assert!(!host.task.join().unwrap() && !client.task.join().unwrap());
        }
    }
}
