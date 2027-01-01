//! First contact uses Noise NN with a human-verified short code.
//! Only an approved pair receives a random per-device PSK. Both new and
//! returning peers then use the normal Noise link.
use super::Cipher;
use super::{handshake_with_first, read_frame, write_frame, DeviceId, Key, Result};
use crate::keystore::{KeyStore, Slot};
use rand::random;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};

const PAIR: &[u8] = b"MA3:pair";
const RESUME: &[u8] = b"MA2:resume:";
const TIMEOUT: Duration = Duration::from_secs(60);
const CONTEXT: &[u8] = b"MouseAnywhere/pair/3";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    #[default]
    Manual,
    Pair(Option<DeviceId>),
    Resume(DeviceId),
}

// A receiver only remembers a host after authentication. Never infer it
// from the editable address field or the order of the paired computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LastHost {
    Manual(Ipv4Addr),
    Paired(DeviceId), // ticket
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
    fn slot(&self) -> Slot {
        Slot::Pair(self.device, self.ticket)
    }
}

struct Trusted {
    record: Record,
    key: Option<Key>,
    pending_write: bool,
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
    last: Option<Instant>,
    prompt: Option<Prompt>,
    peers: HashMap<DeviceId, Trusted>,
    dirty: bool,
    connected_host: Option<LastHost>,
    store: KeyStore,
    pending_removals: Vec<Slot>,
}

#[derive(Clone, Default)]
pub struct Hub(Arc<Mutex<State>>);

impl Hub {
    pub fn load(store: &KeyStore, records: &[Record]) -> Self {
        let mut state = State {
            store: store.clone(),
            ..State::default()
        };
        for record in records {
            // Keep old metadata for device management, but never attempt to
            // reconnect without a local key. The user can pair again instead.
            let key = store.read(record.slot()).ok().flatten();
            state.peers.insert(
                record.ticket,
                Trusted {
                    record: record.clone(),
                    key,
                    pending_write: false,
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
        let State {
            store,
            peers,
            pending_removals,
            ..
        } = &mut *state;
        pending_removals.retain(|&slot| store.remove(slot).is_err());
        for peer in peers.values_mut().filter(|p| p.pending_write) {
            if let Some(key) = &peer.key {
                peer.pending_write = store.write(peer.record.slot(), key).is_err();
            }
        }
        !pending_removals.is_empty() || peers.values().any(|p| p.pending_write)
    }

    pub fn take_connected_host(&self) -> Option<LastHost> {
        self.0.lock().unwrap().connected_host.take()
    }

    pub fn resume_target(&self, ticket: DeviceId) -> Option<(DeviceId, Ipv4Addr)> {
        let state = self.0.lock().unwrap();
        let peer = state.peers.get(&ticket)?;
        let IpAddr::V4(ip) = peer.record.ip else {
            return None;
        };
        (peer.key.is_some() && !peer.record.local_host).then_some((peer.record.device, ip))
    }

    pub fn can_resume(&self, ticket: DeviceId) -> bool {
        self.0
            .lock()
            .unwrap()
            .peers
            .get(&ticket)
            .is_some_and(|p| p.key.is_some())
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
                let slot = peer.record.slot();
                if state.store.remove(slot).is_err() {
                    state.pending_removals.push(slot);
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
        ip: IpAddr,
    ) -> Result<()> {
        if auth.stop.load(Ordering::Acquire) {
            return Err("stopped".into());
        }
        if let Some((mut record, key, new)) = self.peer {
            if Some(record.device) != device {
                return Err("different peer".into());
            }
            record.name = name.to_owned();
            let mut state = auth.hub.0.lock().unwrap();
            let pending_write = if new {
                if state.peers.contains_key(&record.ticket)
                    || state.peers.values().any(|p| {
                        p.key.is_some()
                            && p.record.device == record.device
                            && p.record.local_host == auth.host
                    })
                {
                    return Err("already paired".into());
                }
                // Replace a missing legacy grant only after both sides
                // confirm a fresh code and authenticate this connection.
                state.peers.retain(|_, p| {
                    p.record.device != record.device || p.record.local_host != auth.host
                });
                state.store.write(record.slot(), &key).is_err()
            } else {
                let peer = state.peers.get(&record.ticket).ok_or("revoked")?;
                if peer
                    .connection
                    .upgrade()
                    .is_some_and(|c| !c.load(Ordering::Acquire))
                {
                    return Err("already online".into());
                }
                peer.pending_write
            };
            state.dirty = true;
            if !auth.host {
                state.connected_host = Some(LastHost::Paired(record.ticket));
            }
            state.peers.insert(
                record.ticket,
                Trusted {
                    record,
                    key: Some(key),
                    pending_write,
                    connection: Arc::downgrade(closed),
                },
            );
        } else if !auth.host {
            if let IpAddr::V4(ip) = ip {
                auth.hub.0.lock().unwrap().connected_host = Some(LastHost::Manual(ip));
            }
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

#[derive(Serialize, Deserialize)]
enum Control {
    Identity(DeviceId, String),
    Commit([u8; 32]),
    Challenge([u8; 32]),
    Reveal([u8; 32]),
    Confirm(bool),
    Grant(DeviceId, Key),
}

fn put(s: &mut TcpStream, channel: &Cipher, msg: Control) -> Result<()> {
    super::send(s, channel, &msg, &mut [0; 2048])
}

fn get(s: &mut TcpStream, channel: &Cipher) -> Result<Control> {
    let mut plain = [0; 2048];
    let bytes = super::read_payload(s, channel, &mut [0; 2048], &mut plain)?;
    let (msg, rest) = postcard::take_from_bytes(bytes)?;
    if !rest.is_empty() {
        return Err("trailing pairing data".into());
    }
    Ok(msg)
}

fn pairing_channel(s: &mut TcpStream, host: bool) -> Result<(Cipher, [u8; 32])> {
    let builder =
        snow::Builder::new("Noise_NN_25519_ChaChaPoly_BLAKE2s".parse()?).prologue(CONTEXT);
    let state = super::exchange_nn(s, host, builder, None)?;
    let binding = state.get_handshake_hash().try_into()?;
    Ok((Arc::new(Mutex::new(state.into_transport_mode()?)), binding))
}

fn commitment(binding: &[u8; 32], nonce: &[u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"MouseAnywhere/pair/3/commit")
        .chain_update(binding)
        .chain_update(nonce)
        .finalize()
        .into()
}

// The receiver commits before the host chooses its challenge. Neither party
// can choose its contribution after seeing the other's. Display a code only
// after checking the opening, and bind it to this channel and both identities.
fn compare_code(
    s: &mut TcpStream,
    channel: &Cipher,
    host: bool,
    binding: [u8; 32],
    local: (DeviceId, &str),
    peer: (DeviceId, &str),
) -> Result<u32> {
    let (receiver, server) = if host { (peer, local) } else { (local, peer) };
    let context: [u8; 32] = Sha256::new()
        .chain_update(binding)
        .chain_update(postcard::to_allocvec(&(receiver, server))?)
        .finalize()
        .into();
    let (nonce, challenge) = if host {
        let Control::Commit(expected) = get(s, channel)? else {
            return Err("expected commitment".into());
        };
        let challenge = random();
        put(s, channel, Control::Challenge(challenge))?;
        let Control::Reveal(nonce) = get(s, channel)? else {
            return Err("expected reveal".into());
        };
        if commitment(&context, &nonce) != expected {
            return Err("invalid pairing commitment".into());
        }
        (nonce, challenge)
    } else {
        let nonce = random();
        put(s, channel, Control::Commit(commitment(&context, &nonce)))?;
        let Control::Challenge(challenge) = get(s, channel)? else {
            return Err("expected challenge".into());
        };
        put(s, channel, Control::Reveal(nonce))?;
        (nonce, challenge)
    };
    let digest = Sha256::new()
        .chain_update(b"MouseAnywhere/pair/3/display")
        .chain_update(context)
        .chain_update(nonce)
        .chain_update(challenge)
        .finalize();
    Ok((u64::from_be_bytes(digest[..8].try_into()?) % 1_000_000) as u32)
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
            if state.prompt.is_some()
                || state
                    .last
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            {
                return Err("pairing unavailable".into());
            }
            state.last = Some(Instant::now());
        }
        let (channel, binding) = pairing_channel(s, self.host)?;
        put(s, &channel, Control::Identity(local, name.into()))?;
        let Control::Identity(device, remote) = get(s, &channel)? else {
            return Err("missing identity".into());
        };
        if local == device || expected.is_some_and(|id| id != device) || !super::valid_name(&remote)
        {
            return Err("invalid identity".into());
        }
        let code = compare_code(
            s,
            &channel,
            self.host,
            binding,
            (local, name),
            (device, &remote),
        )?;
        let ip = s.peer_addr()?.ip();
        let deadline = Instant::now() + TIMEOUT;
        let id = random();
        {
            let mut state = self.hub.0.lock().unwrap();
            if state.prompt.is_some()
                || self.stop.load(Ordering::Acquire)
                || state.peers.values().any(|p| {
                    p.key.is_some() && p.record.local_host == self.host && p.record.device == device
                })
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
            if Instant::now() >= deadline || self.stop.load(Ordering::Acquire) {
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
            put(s, &channel, Control::Confirm(ours))?;
            let Control::Confirm(theirs) = get(s, &channel)? else {
                return Err("expected confirmation".into());
            };
            if ours && theirs && accepted()? {
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
        let (ticket, key) = if self.host {
            let (ticket, key) = (random(), random());
            put(s, &channel, Control::Grant(ticket, key))?;
            (ticket, key)
        } else {
            let Control::Grant(ticket, key) = get(s, &channel)? else {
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
            } else if hello == b"MA2:pair" {
                return Err("incompatible pairing version".into());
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
                // A receiver requesting approval doesn't need the host's manual key.
                manual: if host { [1; 32] } else { [0; 32] },
                method: if host { Method::Manual } else { method },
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
    fn invalid_opening_never_prompts_or_registers_peer() {
        let hub = Hub::default();
        let auth = Auth {
            host: true,
            manual: [0; 32],
            method: Method::Manual,
            hub: hub.clone(),
            stop: Default::default(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let host = thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            auth.negotiate(&mut stream, "Host", [1; 16])
                .err()
                .unwrap()
                .to_string()
        });
        write_frame(&mut socket, PAIR).unwrap();
        let (channel, _) = pairing_channel(&mut socket, false).unwrap();
        put(
            &mut socket,
            &channel,
            Control::Identity([2; 16], "Client".into()),
        )
        .unwrap();
        assert!(matches!(
            get(&mut socket, &channel).unwrap(),
            Control::Identity(..)
        ));
        put(&mut socket, &channel, Control::Commit([0; 32])).unwrap();
        assert!(matches!(
            get(&mut socket, &channel).unwrap(),
            Control::Challenge(_)
        ));
        put(&mut socket, &channel, Control::Reveal([1; 32])).unwrap();
        assert_eq!(host.join().unwrap(), "invalid pairing commitment");
        assert!(hub.prompt().is_none());
        assert!(hub.0.lock().unwrap().peers.is_empty());
    }

    #[test]
    fn old_pairing_requests_are_rejected_without_manual_fallback() {
        let auth = Auth {
            host: true,
            manual: [0; 32],
            method: Method::Manual,
            hub: Hub::default(),
            stop: Default::default(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        write_frame(&mut socket, b"MA2:pair").unwrap();
        let mut stream = listener.accept().unwrap().0;
        let error = auth.negotiate(&mut stream, "Host", [1; 16]).err().unwrap();
        assert_eq!(error.to_string(), "incompatible pairing version");
        assert!(auth.hub.prompt().is_none());
    }

    #[test]
    fn direct_ip_request_without_discovery_or_shared_key_waits_for_host_approval() {
        let a = Hub::default();
        let b = Hub::default();
        let (host, client) = session(&a, &b, Method::Pair(None), 2);
        let request = wait_for_prompt(&a);
        let verification = wait_for_prompt(&b);
        assert_eq!(request.name, "Client");
        assert_eq!(request.ip, std::net::Ipv4Addr::LOCALHOST);
        assert_eq!(request.code, verification.code);
        b.decide(&verification, true);
        assert!(client
            .events
            .recv_timeout(Duration::from_millis(350))
            .is_err());
        assert!(host.events.is_empty());
        a.decide(&request, true);
        joined(&host);
        joined(&client);
        assert!(a.prompt().is_none() && b.prompt().is_none());
        let mut records = Vec::new();
        a.sync(&mut records);
        a.disconnect(records[0].ticket, false);
        assert!(host.task.join().unwrap() && client.task.join().unwrap());
    }

    #[test]
    fn approvals_resume_and_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let server = KeyStore::new(Some(&dir.path().join("server/settings.json")));
        let client_store = KeyStore::new(Some(&dir.path().join("client/settings.json")));
        let a = Hub::load(&server, &[]);
        let b = Hub::load(&client_store, &[]);
        let (host, client) = session(&a, &b, Method::Pair(Some([1; 16])), 2);
        let pa = wait_for_prompt(&a);
        let pb = wait_for_prompt(&b);
        assert!(pa.code < 1_000_000);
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
        assert_eq!(a.take_connected_host(), None);
        assert_eq!(b.take_connected_host(), Some(LastHost::Paired(ticket)));
        let key = a.0.lock().unwrap().peers[&ticket].key.unwrap();
        assert!(!serde_json::to_string(&records)
            .unwrap()
            .contains(&hex::encode(key)));
        assert_eq!(Some(key), b.0.lock().unwrap().peers[&ticket].key);
        a.disconnect(ticket, false);
        assert!(host.task.join().unwrap() && client.task.join().unwrap());
        let mut client_records = Vec::new();
        assert!(!b.sync(&mut client_records));
        let a = Hub::load(&server, &records);
        let b = Hub::load(&client_store, &client_records);
        let (host, client) = session(&a, &b, Method::Resume(ticket), 2);
        joined(&host);
        joined(&client);
        assert!(a.prompt().is_none() && b.prompt().is_none());
        assert_eq!(b.take_connected_host(), Some(LastHost::Paired(ticket)));
        a.disconnect(ticket, true);
        assert!(host.task.join().unwrap() && client.task.join().unwrap());
        assert_eq!(server.read(records[0].slot()).unwrap(), None);
        assert_eq!(
            client_store.read(client_records[0].slot()).unwrap(),
            Some(key)
        );
        a.sync(&mut records);
        assert!(records.is_empty());
        let (host, client) = session(&a, &b, Method::Resume(ticket), 2);
        assert!(!host.task.join().unwrap() && !client.task.join().unwrap());
        assert_eq!(b.take_connected_host(), None);
    }

    #[test]
    fn missing_legacy_keys_require_confirmation_and_can_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(Some(&dir.path().join("settings.json")));
        let client_store = KeyStore::new(Some(&dir.path().join("client/settings.json")));
        let old = Record {
            ticket: [9; 16],
            device: [2; 16],
            name: "Client".into(),
            ip: "127.0.0.1".parse().unwrap(),
            local_host: true,
        };
        let a = Hub::load(&store, std::slice::from_ref(&old));
        let b = Hub::load(
            &client_store,
            &[Record {
                local_host: false,
                device: [1; 16],
                ..old.clone()
            }],
        );
        assert!(!a.can_resume(old.ticket) && !b.can_resume(old.ticket));
        let (host, client) = session(&a, &b, Method::Pair(Some([1; 16])), 2);
        let pa = wait_for_prompt(&a);
        let pb = wait_for_prompt(&b);
        assert_eq!(pa.code, pb.code);
        // Simulate a temporarily unwritable directory. This session should
        // still work, then persist the new key once storage recovers.
        let blocked = dir.path().join("keys");
        std::fs::write(&blocked, b"blocked").unwrap();
        a.decide(&pa, true);
        b.decide(&pb, true);
        joined(&host);
        joined(&client);
        let mut records = vec![old.clone()];
        assert!(a.sync(&mut records));
        assert_eq!(records.len(), 1);
        let ticket = records[0].ticket;
        assert_ne!(ticket, old.ticket);
        std::fs::remove_file(&blocked).unwrap();
        assert!(!a.sync(&mut records));
        store.write(Slot::Host, &[3; 32]).unwrap();
        assert!(Hub::load(&store, &records).can_resume(ticket));
        a.disconnect(ticket, true);
        assert!(host.task.join().unwrap() && client.task.join().unwrap());
        assert_eq!(store.read(Slot::Host).unwrap(), Some([3; 32]));
    }

    #[test]
    fn expired_or_stale_decisions_do_not_approve_a_request() {
        let a = Hub::default();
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
    fn either_side_can_cancel_a_direct_ip_request() {
        for cancel_host in [true, false] {
            let a = Hub::default();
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
        }
    }
}
