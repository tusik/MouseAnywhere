use crate::i18n::Message;
use crate::wire::pairing::{Auth, Hub, Method};
use crate::{
    clipboard::{Change, Clipboard, FileSync},
    desktop::Desktop,
    discovery::Discovery,
    platform::{self, Injector},
    router::{Axis, Cell, Direction, EdgeRange, EdgeRules, Router, Shared, LOCAL},
    settings::SharedPositions,
    transfer::{Progress, Transfer},
    wire::{self, DeviceId, Event, Id, Key, Link, Packet, ScreenLayout, MAX_TEXT},
};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use std::{
    collections::HashMap,
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

pub const PORT: u16 = 42761;
pub struct Config {
    pub edges: EdgeRules,
    pub device: DeviceId,
    pub positions: SharedPositions,
    pub name: String,
    pub key: Key,
    pub method: Method,
    pub startup: bool,
    pub hub: Hub,
    pub host: Option<SocketAddr>, // None starts a controller.
    pub options: Options,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    pub edge: bool,
    pub default_side: Direction,
    pub edge_range: EdgeRange,
    pub hotkeys: bool,
    pub adapt_shortcuts: bool,
    pub clipboard: bool,
    pub file_clipboard: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            edge: true,
            default_side: Direction::Right,
            edge_range: EdgeRange::FULL,
            hotkeys: true,
            adapt_shortcuts: true,
            clipboard: false,
            file_clipboard: false,
        }
    }
}

pub enum Command {
    Update(Options),
    Edges(EdgeRules),
    Place(Id, Id, Direction),
    ResetLayout,
    Send(Id, PathBuf),
    Answer(Id, Option<PathBuf>),
    Home,
}

#[derive(Clone)]
pub struct DeviceView {
    pub id: Id,
    pub identity: String,
    pub name: String,
    pub progress: Progress,
    pub cell: Cell,
}

#[derive(Default, Clone)]
pub struct View {
    // Only direct connections are selectable for file transfers and edits.
    pub peers: Vec<DeviceView>,
    pub layout: ScreenLayout,
    pub local_screen: Id,
    pub unreachable: Option<String>,
    pub status: Message,
    pub clipboard_error: bool,
    pub file_status: Message,
}

pub struct Session {
    state: Arc<Mutex<View>>,
    commands: Sender<Command>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Session {
    pub fn launch(config: Config) -> Self {
        let state = Arc::new(Mutex::new(View {
            status: Message::Starting,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, rx) = unbounded();
        let view = state.clone();
        let flag = stop.clone();
        let thread = thread::spawn(move || {
            let result = run(config, rx, &view, &flag);
            flag.store(true, Ordering::Release);
            if let Err(msg) = result {
                *view.lock().unwrap() = View {
                    status: msg,
                    ..Default::default()
                };
            }
        });
        Self {
            state,
            commands,
            stop,
            thread: Some(thread),
        }
    }
    pub fn view(&self) -> View {
        self.state.lock().unwrap().clone()
    }
    pub fn running(&self) -> bool {
        !self.thread.as_ref().unwrap().is_finished()
    }
    pub fn command(&self, c: Command) {
        let _ = self.commands.send(c);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Peer {
    name: String,
    identity: String,
    link: Link,
    clipboard: bool,
    file_sync: bool,
    transfer: Transfer,
    // Last layout sent or received on this connection, in the host's ID space.
    layout: Option<(Id, ScreenLayout)>,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.link.close();
    }
}

// Retry only the initial TCP connection while the network and host come up.
// Permission prompts, authentication failures and disconnects never restart a session.
fn connect_host(
    addr: SocketAddr,
    auth: &Auth,
    device: DeviceId,
    retry_for: Duration,
) -> Option<TcpStream> {
    let start = Instant::now();
    let mut discovery = None;
    let mut target = addr;
    loop {
        if auth.stop.load(Ordering::Acquire) {
            return None;
        }
        let mut timeout = Duration::from_secs(4);
        if !retry_for.is_zero() {
            timeout = timeout.min(retry_for.checked_sub(start.elapsed())?);
        }
        if let Ok(socket) = TcpStream::connect_timeout(&target, timeout) {
            return Some(socket);
        }
        let pause = Duration::from_secs(3);
        if retry_for.saturating_sub(start.elapsed()) <= pause || auth.stop.load(Ordering::Acquire) {
            return None;
        }
        if matches!(auth.method, Method::Resume(_)) && discovery.is_none() {
            discovery = Discovery::new(None).ok();
        }
        thread::sleep(pause);
        if let Method::Resume(ticket) = auth.method {
            let (expected, _) = auth.hub.resume_target(ticket)?;
            if let Some(browser) = &mut discovery {
                browser.refresh(device);
                target = browser
                    .hosts()
                    .find(|host| host.device == expected)
                    .map_or(addr, |host| SocketAddr::new(host.ip.into(), addr.port()));
            }
        }
    }
}

fn dial(addr: SocketAddr, config: &Config, desktop: Desktop, tx: Sender<Event>, auth: Auth) {
    let (name, device) = (config.name.clone(), config.device);
    let retry_for = if config.startup {
        Duration::from_secs(120)
    } else {
        Duration::ZERO
    };
    let error = match auth.method {
        Method::Manual => Message::PairFailed,
        Method::Resume(_) => Message::ResumeFailed,
        Method::Pair(_) => Message::PairCancelled,
    };
    thread::spawn(move || {
        let Some(s) = connect_host(addr, &auth, device, retry_for) else {
            let _ = tx.send(Event::Failed(Message::ConnectFailed));
            return;
        };
        if !auth.stop.load(Ordering::Acquire)
            && wire::connect(s, auth, name, desktop, device, tx.clone()).is_err()
        {
            let _ = tx.send(Event::Failed(error));
        }
    });
}

fn accept(
    listener: &TcpListener,
    config: &Config,
    size: wire::Screen,
    tx: &Sender<Event>,
    count: &Arc<AtomicUsize>,
    auth: &Auth,
) {
    if count.load(Ordering::Acquire) >= wire::MAX_RECEIVERS {
        return;
    }
    if let Ok((s, _)) = listener.accept() {
        let tx = tx.clone();
        let auth = auth.clone();
        let device = config.device;
        let name = config.name.clone();
        let count = count.clone();
        count.fetch_add(1, Ordering::AcqRel);
        thread::spawn(move || {
            if s.set_nonblocking(false).is_ok() {
                let _ = wire::connect(s, auth, name, size, device, tx);
            }
            count.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

struct Runtime {
    default_side: Direction,
    peers: HashMap<Id, Peer>,
    positions: SharedPositions,
    router: Shared,
    injector: Injector,
    desktop: Desktop,
    host: bool,
    clip: Option<Clipboard>,
    text_enabled: bool,
    files_enabled: bool,
    files: FileSync,
    clip_error: bool,
    focused: bool,
}

impl Runtime {
    fn join_layout(&self, id: Id, desktop: Desktop) {
        let peer = &self.peers[&id];
        let mut saved = self.positions.lock().unwrap();
        if !saved.contains_key(&peer.identity) {
            let mut next = self.default_side.adjacent((0, 0));
            while saved.values().any(|&cell| cell == next) {
                next = self.default_side.adjacent(next);
            }
            saved.insert(peer.identity.clone(), next);
        }
        let online: Vec<_> = self
            .peers
            .iter()
            .map(|(&id, p)| (id, saved[&p.identity]))
            .collect();
        drop(saved);
        let mut router = self.router.lock().unwrap();
        router.add(id, peer.identity.clone(), desktop, peer.link.clone());
        router.restore(&online);
    }

    // Only explicit edits replace remembered positions. A disconnect can
    // temporarily compact the live grid, but must not overwrite offline slots.
    fn edit_layout(&self, edit: impl FnOnce(&mut Router)) {
        let mut router = self.router.lock().unwrap();
        edit(&mut router);
        let layout = router.layout();
        drop(router);
        let (x, y) = layout[0].1;
        let mut saved = self.positions.lock().unwrap();
        let cols = Axis::new(self.peers.values().map(|p| saved[&p.identity].0));
        let rows = Axis::new(self.peers.values().map(|p| saved[&p.identity].1));
        for (id, (col, row)) in layout.into_iter().skip(1) {
            let cell = (cols.saved(col - x), rows.saved(row - y));
            saved.retain(|_, old| *old != cell);
            saved.insert(self.peers[&id].identity.clone(), cell);
        }
    }

    // File copies have exactly one destination. Never fan out files like text.
    fn file_peer(&self) -> Option<Id> {
        if !self.files_enabled || self.peers.len() != 1 {
            return None;
        }
        let (&id, p) = self.peers.iter().next()?;
        (p.file_sync && p.link.platform.is_some() && !p.link.dead()).then_some(id)
    }

    fn announce_files(&mut self) {
        let available = self.files_enabled && self.peers.len() == 1;
        if !available {
            self.files = FileSync::default();
        }
        for peer in self.peers.values() {
            if peer.link.platform.is_some() {
                peer.link.send(Packet::FileSync(available));
            }
        }
    }

    fn file_status(&self) -> Message {
        if !self.files_enabled || self.peers.is_empty() {
            return Message::Empty;
        }
        if self.peers.len() != 1 {
            return Message::MultiPeer;
        }
        if self.file_peer().is_none() {
            return Message::EnableFiles;
        }
        let status = self.files.status();
        if status.is_empty() {
            Message::FilesReady
        } else {
            status
        }
    }

    fn poll_clipboard(&mut self, key: &Key) {
        let target = self.file_peer();
        let Some(change) = self
            .clip
            .as_mut()
            .and_then(|clip| clip.poll(key, self.text_enabled, target.is_some()))
        else {
            return;
        };
        if let Some(id) = target {
            let link = &self.peers[&id].link;
            if let Change::Files(paths) = change {
                self.files.start(paths, link);
                return;
            }
            self.files.cancel(link);
        }
        if let Change::Text(text) = change {
            self.broadcast(LOCAL, &text);
        }
    }

    fn update(&mut self, o: Options) {
        self.default_side = o.default_side;
        let previous = self.text_enabled;
        let previous_files = self.files_enabled;
        if !o.clipboard && !o.file_clipboard {
            self.clip = None;
        } else if self.clip.is_none() {
            self.clip = Clipboard::open();
        }
        self.clip_error = (o.clipboard || o.file_clipboard) && self.clip.is_none();
        self.text_enabled = o.clipboard && self.clip.is_some();
        self.files_enabled = o.file_clipboard && self.clip.is_some();
        if previous_files != self.files_enabled {
            self.announce_files();
        }
        if previous != self.text_enabled {
            for p in self.peers.values() {
                p.link.send(Packet::ClipboardEnabled(self.text_enabled));
            }
        }
        let mut r = self.router.lock().unwrap();
        r.edge = o.edge;
        r.edge_range = o.edge_range;
        r.hotkeys = o.hotkeys;
        r.adapt_shortcuts = o.adapt_shortcuts;
    }
    fn command(&mut self, c: Command) {
        match c {
            Command::Update(o) => self.update(o),
            Command::Edges(edges) => self.router.lock().unwrap().set_edges(edges),
            Command::Place(id, anchor, dir)
                if self.peers.contains_key(&id)
                    && (anchor == LOCAL || self.peers.contains_key(&anchor)) =>
            {
                self.edit_layout(|r| r.place(id, anchor, dir))
            }
            Command::Place(..) => (),
            Command::ResetLayout => self.edit_layout(Router::reset_layout),
            Command::Home => self.router.lock().unwrap().home(),
            Command::Send(id, path) => {
                if let Some(p) = self.peers.get_mut(&id) {
                    p.transfer.offer(&path, &p.link)
                }
            }
            Command::Answer(id, path) => {
                if let Some(p) = self.peers.get_mut(&id) {
                    p.transfer.answer(path, &p.link)
                }
            }
        }
    }
    fn broadcast(&self, source: Id, text: &str) {
        for (&id, p) in &self.peers {
            if id != source && p.clipboard {
                p.link.send(Packet::Text(text.into()));
            }
        }
    }
    fn event(&mut self, event: Event) -> Result<(), Message> {
        match event {
            Event::Failed(msg) => return Err(msg),
            Event::Joined(id, name, desktop, link, device) => {
                if self.peers.contains_key(&id) || (!self.host && !self.peers.is_empty()) {
                    link.close();
                    return Ok(());
                }
                let base = device.map_or_else(
                    || format!("name:{name}"),
                    |d| format!("id:{}", hex::encode(d)),
                );
                let mut identity = base.clone();
                let mut suffix = 1;
                while self.peers.values().any(|p| p.identity == identity) {
                    suffix += 1;
                    identity = format!("{base}#{suffix}");
                }
                link.send(Packet::ClipboardEnabled(self.text_enabled));
                self.peers.insert(
                    id,
                    Peer {
                        name,
                        identity,
                        link,
                        clipboard: false,
                        file_sync: false,
                        transfer: Transfer::default(),
                        layout: None,
                    },
                );
                if self.host {
                    self.join_layout(id, desktop);
                }
                self.announce_files();
            }
            Event::Left(id) => {
                self.peers.remove(&id);
                self.files = FileSync::default();
                self.announce_files();
                if !self.host {
                    return Err(Message::Disconnected);
                }
                self.router.lock().unwrap().remove(id);
            }
            Event::Message(id, packet) => {
                let file_peer = self.file_peer();
                let Some(peer) = self.peers.get_mut(&id) else {
                    return Ok(());
                };
                if peer.link.dead() {
                    return Ok(());
                }
                match packet {
                    Packet::Layout(receiver, layout) => {
                        if !self.host && peer.link.layout_sync && layout.valid_for(receiver) {
                            peer.layout = Some((receiver, *layout));
                        }
                    }
                    Packet::ClipboardEnabled(enabled) => peer.clipboard = enabled,
                    Packet::FileSync(enabled) => {
                        peer.file_sync = enabled;
                        if !enabled {
                            self.files = FileSync::default();
                        }
                    }
                    Packet::ClipStart(..)
                    | Packet::ClipData(_)
                    | Packet::ClipFinish(_)
                    | Packet::ClipResult(..) => {
                        if file_peer == Some(id) {
                            if let Some(clip) = &mut self.clip {
                                self.files.receive(packet, &peer.link, clip);
                            }
                        }
                    }
                    Packet::Text(text)
                        if peer.clipboard && !text.is_empty() && text.len() <= MAX_TEXT =>
                    {
                        if self.text_enabled {
                            if let Some(clip) = &mut self.clip {
                                self.clip_error = !clip.put(text.clone());
                                if self.host {
                                    self.broadcast(id, &text);
                                }
                            }
                        }
                    }
                    Packet::Focus(_)
                    | Packet::Key(..)
                    | Packet::Button(..)
                    | Packet::Move(..)
                    | Packet::Wheel(..)
                        if !self.host =>
                    {
                        if let Packet::Focus(f) = packet {
                            self.focused = f;
                        }
                        // Never paste the *previous* clipboard while the new files are in flight.
                        if self.files.receiving() && self.injector.is_paste(&packet) {
                            return Ok(());
                        }
                        self.injector.apply(packet, &self.desktop);
                    }
                    p => peer.transfer.receive(p, &peer.link),
                }
            }
        }
        Ok(())
    }
    fn sync_layout(&mut self, layout: &ScreenLayout) {
        if !self.host {
            return;
        }
        for (&id, peer) in &mut self.peers {
            if !peer.link.layout_sync
                || peer.layout.as_ref().is_some_and(|(_, last)| last == layout)
            {
                continue;
            }
            // Retry the newest snapshot on the next UI tick if a transfer filled the queue.
            if peer
                .link
                .normal
                .try_send(Packet::Layout(id, Box::new(layout.clone())))
                .is_ok()
            {
                peer.layout = Some((id, layout.clone()));
            }
        }
    }

    fn view(&self, local: &str) -> View {
        let r = self.router.lock().unwrap();
        let mut layout = r.layout();
        let routes = r.routes();
        let edge_range = (self.host && r.edge).then_some(r.edge_range);
        let reachable = r.reachable();
        let mut active = r.active;
        drop(r);
        let mut synced = None;
        if !self.host {
            if let Some((&host, peer)) = self.peers.iter().next() {
                if let Some((receiver, snapshot)) = &peer.layout {
                    synced = Some((*receiver, snapshot));
                    // Map only our own screen and the host into the direct peer list.
                    let cell = |id| snapshot.screens.iter().find(|s| s.0 == id).unwrap().2;
                    layout = vec![(LOCAL, cell(*receiver)), (host, cell(LOCAL))];
                } else {
                    // Older hosts only supply a connection preview.
                    layout.push((host, (-1, 0)));
                    if !self.focused {
                        active = host;
                    }
                }
            }
        }
        let peers: Vec<_> = layout
            .into_iter()
            .filter_map(|(id, cell)| {
                let (name, progress, identity) = if id == LOCAL {
                    (local.to_owned(), Progress::default(), String::new())
                } else {
                    let p = self.peers.get(&id)?;
                    (p.name.clone(), p.transfer.progress(), p.identity.clone())
                };
                Some(DeviceView {
                    id,
                    identity,
                    name,
                    progress,
                    cell,
                })
            })
            .collect();
        let status = match (self.host, self.peers.is_empty(), self.focused) {
            (true, true, _) => Message::Waiting,
            (true, false, _) => Message::Connected(self.peers.len()),
            (false, true, _) => Message::Connecting,
            (false, false, true) => Message::ReceivingInput,
            (false, false, false) => Message::ConnectedToHost,
        };
        let unreachable = peers
            .iter()
            .find(|p| self.host && !reachable.contains(&p.id))
            .map(|p| p.name.clone());
        let (local_screen, layout) = if let Some((receiver, snapshot)) = synced {
            (receiver, snapshot.clone())
        } else {
            let (x, y) = peers[0].cell;
            let screens = peers
                .iter()
                .map(|p| (p.id, p.name.clone(), (p.cell.0 - x, p.cell.1 - y)))
                .collect();
            (
                LOCAL,
                ScreenLayout {
                    screens,
                    routes,
                    active,
                    edge_range,
                },
            )
        };
        View {
            peers,
            layout,
            local_screen,
            unreachable,
            status,
            clipboard_error: self.clip_error,
            file_status: self.file_status(),
        }
    }
}

fn run(
    config: Config,
    commands: Receiver<Command>,
    view: &Mutex<View>,
    stop: &Arc<AtomicBool>,
) -> Result<(), Message> {
    let host = config.host.is_none();
    #[cfg(target_os = "linux")]
    let (injector, desktop): (_, Desktop) = if platform::is_wayland() {
        view.lock().unwrap().status = Message::WaylandPrompt;
        let (backend, size) = platform::Wayland::open(host, stop)?;
        let mut injector = Injector::default();
        injector.wayland = Some(Box::new(backend));
        (injector, size.into())
    } else {
        (Injector::default(), platform::session_screen(host)?.into())
    };
    #[cfg(not(target_os = "linux"))]
    let (injector, desktop) = (Injector::default(), platform::session_desktop(host)?);
    let router = Arc::new(Mutex::new(Router::new(desktop.clone())));
    router.lock().unwrap().set_edges(config.edges.clone());
    let (tx, rx) = bounded(1024);
    let mut runtime = Runtime {
        default_side: config.options.default_side,
        peers: HashMap::new(),
        positions: config.positions.clone(),
        router: router.clone(),
        injector,
        desktop,
        host,
        clip: None,
        text_enabled: false,
        files_enabled: false,
        files: FileSync::default(),
        clip_error: false,
        focused: false,
    };
    runtime.update(config.options);
    let auth = Auth {
        host,
        manual: config.key,
        hub: config.hub.clone(),
        method: config.method,
        stop: stop.clone(),
    };
    let listener = if let Some(addr) = config.host {
        dial(
            addr,
            &config,
            runtime.desktop.clone(),
            tx.clone(),
            auth.clone(),
        );
        None
    } else {
        let socket = TcpListener::bind(("0.0.0.0", PORT))
            .map_err(|e| Message::ListenFailed(PORT, e.to_string()))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| Message::ListenFailed(PORT, e.to_string()))?;
        #[cfg(target_os = "linux")]
        let use_capture_thread = runtime.injector.wayland.is_none();
        #[cfg(not(target_os = "linux"))]
        let use_capture_thread = true;
        if use_capture_thread {
            let stop = stop.clone();
            let errors = tx.clone();
            thread::spawn(move || {
                if let Err(msg) = platform::capture(router, stop) {
                    let _ = errors.send(Event::Failed(msg));
                }
            });
        }
        Some(socket)
    };
    let sessions = Arc::new(AtomicUsize::new(0));
    let mut last_clip = Instant::now();
    let mut last_view = Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) {
        #[cfg(target_os = "linux")]
        if let Some(w) = &mut runtime.injector.wayland {
            w.pump(&runtime.router)?;
        }
        if let Some(socket) = &listener {
            accept(socket, &config, runtime.desktop.size, &tx, &sessions, &auth);
        }
        for cmd in commands.try_iter() {
            runtime.command(cmd);
        }
        if let Ok(event) = rx.recv_timeout(Duration::from_millis(4)) {
            runtime.event(event)?;
            for e in rx.try_iter().take(127) {
                runtime.event(e)?;
            }
        }
        if last_clip.elapsed() >= Duration::from_millis(50) {
            runtime.poll_clipboard(&config.key);
            last_clip = Instant::now();
        }
        if let Some(id) = runtime.file_peer() {
            runtime.files.pump(&runtime.peers[&id].link);
        }
        for p in runtime.peers.values_mut() {
            p.transfer.pump(&p.link);
        }
        if last_view.elapsed() >= Duration::from_millis(80) {
            let next = runtime.view(&config.name);
            runtime.sync_layout(&next.layout);
            *view.lock().unwrap() = next;
            last_view = Instant::now();
        }
    }
    for command in commands.try_iter() {
        if matches!(command, Command::Place(..) | Command::ResetLayout) {
            runtime.command(command);
        }
    }
    runtime.router.lock().unwrap().home();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_can_wait_for_a_late_host_but_never_dials_after_stop() {
        let auth = Auth {
            host: false,
            manual: [1; 32],
            method: Method::Manual,
            hub: Hub::default(),
            stop: Default::default(),
        };
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        drop(socket);
        assert!(connect_host(addr, &auth, [2; 16], Duration::ZERO).is_none());
        let server = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            TcpListener::bind(addr).unwrap()
        });
        let connection = connect_host(addr, &auth, [2; 16], Duration::from_secs(10));
        let _listener = server.join().unwrap();
        assert!(connection.is_some());
        auth.stop.store(true, Ordering::Release);
        assert!(connect_host(addr, &auth, [2; 16], Duration::from_secs(10)).is_none());
    }

    fn controller() -> Runtime {
        let size = wire::Screen { w: 800, h: 600 };
        Runtime {
            default_side: Direction::Right,
            peers: HashMap::new(),
            positions: Default::default(),
            router: Arc::new(Mutex::new(Router::new(size))),
            injector: Injector::default(),
            desktop: size.into(),
            host: true,
            clip: None,
            text_enabled: false,
            files_enabled: false,
            files: FileSync::default(),
            clip_error: false,
            focused: false,
        }
    }

    fn join(app: &mut Runtime, id: Id, name: &str, device: Option<DeviceId>) -> Receiver<Packet> {
        let (tx, rx) = unbounded();
        let link = Link {
            layout_sync: false,
            platform: None,
            fast: tx.clone(),
            normal: tx,
            closed: Arc::new(AtomicBool::new(false)),
        };
        app.event(Event::Joined(
            id,
            name.into(),
            app.desktop.clone(),
            link,
            device,
        ))
        .unwrap();
        rx
    }

    fn join_with_layout(app: &mut Runtime, id: Id, name: &str) -> Receiver<Packet> {
        let rx = join(app, id, name, None);
        app.peers.get_mut(&id).unwrap().link.layout_sync = true;
        assert_eq!(rx.try_recv().unwrap(), Packet::ClipboardEnabled(false));
        rx
    }

    #[test]
    fn receiver_mirrors_live_layout_but_only_connects_to_host() {
        use crate::router::{Direction::*, ScreenEdge};
        let mut host = controller();
        let mut client = controller();
        client.host = false;
        let _client_tx = join_with_layout(&mut client, 99, "host");
        let a = join_with_layout(&mut host, 11, "A");
        let b = join_with_layout(&mut host, 22, "B");
        let mirror = |host: &mut Runtime, client: &mut Runtime| {
            let layout = host.view("host").layout;
            host.sync_layout(&layout);
            let packet = a.try_recv().unwrap();
            let bytes = postcard::to_allocvec(&packet).unwrap();
            client
                .event(Event::Message(99, postcard::from_bytes(&bytes).unwrap()))
                .unwrap();
            let view = client.view("A");
            assert_eq!(view.layout, layout);
            assert_eq!(view.local_screen, 11);
            assert_eq!(view.peers.len(), 2);
            assert_eq!(view.peers[1].id, 99);
            assert_eq!(view.peers[1].name, "host");
            assert!(client.positions.lock().unwrap().is_empty());
            host.sync_layout(&layout);
            assert!(a.is_empty());
            view
        };
        let view = mirror(&mut host, &mut client);
        assert_eq!(view.layout.screens.len(), 3);
        assert!(matches!(b.try_recv(), Ok(Packet::Layout(22, _))));
        host.command(Command::Place(11, LOCAL, Up));
        host.command(Command::Place(22, 11, Left));
        let view = mirror(&mut host, &mut client);
        assert_eq!(view.peers[0].cell, (0, -1));
        assert_eq!(view.layout.screens[2].2, (-1, -1));
        host.router.lock().unwrap().active = 22;
        assert_eq!(mirror(&mut host, &mut client).layout.active, 22);
        host.router.lock().unwrap().active = LOCAL;
        let mut rules = EdgeRules::default();
        rules.disable(ScreenEdge {
            device: String::new(),
            side: Up,
        });
        host.command(Command::Edges(rules));
        host.command(Command::Update(Options {
            edge_range: EdgeRange { start: 25, end: 75 },
            ..Options::default()
        }));
        let view = mirror(&mut host, &mut client);
        assert!(!view.layout.routes.contains(&(LOCAL, Up, 11, Down)));
        assert_eq!(view.layout.edge_range.unwrap().start, 25);
        host.event(Event::Left(22)).unwrap();
        assert_eq!(mirror(&mut host, &mut client).layout.screens.len(), 2);
        let _b = join_with_layout(&mut host, 33, "B");
        assert_eq!(mirror(&mut host, &mut client).layout.screens[2].0, 33);
        host.command(Command::ResetLayout);
        assert_eq!(mirror(&mut host, &mut client).peers[0].cell, (1, 0));
    }

    #[test]
    fn layout_sync_skips_legacy_peers_and_ignores_invalid_or_reversed_updates() {
        let mut host = controller();
        let old = join(&mut host, 1, "old", None);
        let new = join_with_layout(&mut host, 2, "new");
        let layout = host.view("host").layout;
        host.sync_layout(&layout);
        assert_eq!(
            old.try_iter().collect::<Vec<_>>(),
            [Packet::ClipboardEnabled(false)]
        );
        let packet = new.try_recv().unwrap();
        host.event(Event::Message(2, packet)).unwrap();
        assert_eq!(host.view("host").local_screen, LOCAL);

        let mut client = controller();
        client.host = false;
        let _rx = join_with_layout(&mut client, 3, "host");
        client
            .event(Event::Message(
                3,
                Packet::Layout(2, Box::new(layout.clone())),
            ))
            .unwrap();
        let mut invalid = layout.clone();
        invalid.screens[0].2 = (i32::MAX, i32::MIN);
        client
            .event(Event::Message(3, Packet::Layout(2, Box::new(invalid))))
            .unwrap();
        assert_eq!(client.view("new").layout, layout);
    }

    #[test]
    fn custom_edges_reserve_offline_target_and_follow_it_on_reconnect() {
        use crate::router::{Direction::*, ScreenEdge};
        let mut app = controller();
        let _a = join(&mut app, 1, "A", Some([1; 16]));
        let _b = join(&mut app, 2, "B", Some([2; 16]));
        let mut rules = EdgeRules::default();
        rules.pair(
            ScreenEdge {
                device: String::new(),
                side: Right,
            },
            ScreenEdge {
                device: app.peers[&2].identity.clone(),
                side: Down,
            },
        );
        app.command(Command::Edges(rules));
        assert!(app
            .view("host")
            .layout
            .routes
            .contains(&(LOCAL, Right, 2, Down)));
        app.event(Event::Left(2)).unwrap();
        assert!(!app.router.lock().unwrap().motion(799, 300, 1, 0));
        let _b = join(&mut app, 42, "B2", Some([2; 16]));
        let mut router = app.router.lock().unwrap();
        assert!(router.motion(799, 300, 1, 0));
        assert_eq!(router.active, 42);
        assert!(router.routes().contains(&(42, Down, LOCAL, Right)));
    }

    #[test]
    fn default_edge_only_applies_to_new_devices() {
        let mut app = controller();
        app.command(Command::Update(Options {
            default_side: Direction::Up,
            ..Default::default()
        }));
        let _a = join(&mut app, 1, "A", None);
        app.event(Event::Left(1)).unwrap();
        app.command(Command::Update(Options::default()));
        let _b = join(&mut app, 2, "B", None);
        let _a = join(&mut app, 3, "A", None);
        assert_eq!(
            app.router.lock().unwrap().layout(),
            vec![(LOCAL, (0, 0)), (2, (1, 0)), (3, (0, -1))]
        );
    }

    #[test]
    fn reconnect_restores_layout_after_restart_rename_and_reversed_join_order() {
        use crate::settings::Preferences;
        let mut app = controller();
        let _one = join(&mut app, 1, "Mac", Some([1; 16]));
        let _two = join(&mut app, 2, "Mac", Some([2; 16]));
        app.command(Command::Place(1, LOCAL, Direction::Up));
        app.command(Command::Place(2, 1, Direction::Left));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let prefs = Preferences {
            positions: app.positions.lock().unwrap().clone(),
            ..Default::default()
        };
        prefs.save(&path).unwrap();
        drop(app);

        let mut app = controller();
        *app.positions.lock().unwrap() = Preferences::load(&path).unwrap().positions;
        let _two = join(&mut app, 22, "已改名", Some([2; 16]));
        let _one = join(&mut app, 11, "Mac", Some([1; 16]));
        let mut router = app.router.lock().unwrap();
        assert_eq!(
            router.layout(),
            vec![(LOCAL, (0, 0)), (22, (-1, -1)), (11, (0, -1))]
        );
        assert!(router.motion(250, 0, 0, -2));
        assert_eq!(router.active, 11);
    }

    #[test]
    fn editing_another_device_does_not_overwrite_an_offline_slot() {
        let mut app = controller();
        let _a = join(&mut app, 1, "A", None);
        let _b = join(&mut app, 2, "B", None);
        let _c = join(&mut app, 3, "C", None);
        app.event(Event::Left(1)).unwrap();
        app.command(Command::Place(3, LOCAL, Direction::Up));
        let _a = join(&mut app, 4, "A", None);
        assert_eq!(
            app.router.lock().unwrap().layout(),
            vec![(LOCAL, (0, 0)), (2, (2, 0)), (3, (0, -1)), (4, (1, 0))]
        );
    }

    #[test]
    fn temporary_gaps_and_layout_reset_survive_reconnect_for_legacy_peers() {
        let mut app = controller();
        let _a = join(&mut app, 1, "A", None);
        let _b = join(&mut app, 2, "B", None);
        app.event(Event::Left(1)).unwrap();
        assert_eq!(app.router.lock().unwrap().layout()[1].1, (1, 0));
        let _a = join(&mut app, 3, "A", None);
        assert_eq!(
            app.router.lock().unwrap().layout(),
            vec![(LOCAL, (0, 0)), (2, (2, 0)), (3, (1, 0))]
        );
        app.command(Command::ResetLayout);
        app.event(Event::Left(2)).unwrap();
        let _b = join(&mut app, 4, "B", None);
        assert_eq!(
            app.router.lock().unwrap().layout(),
            vec![(LOCAL, (0, 0)), (3, (2, 0)), (4, (1, 0))]
        );
    }

    #[test]
    fn file_clipboard_requires_both_peers_and_pauses_when_another_joins() {
        let mut app = controller();
        let peer = || {
            let (tx, rx) = unbounded();
            (
                Link {
                    layout_sync: false,
                    platform: Some(wire::Platform::Mac),
                    fast: tx.clone(),
                    normal: tx,
                    closed: Arc::new(AtomicBool::new(false)),
                },
                rx,
            )
        };
        let (link, rx) = peer();
        app.event(Event::Joined(
            1,
            "Mac".into(),
            app.desktop.clone(),
            link,
            None,
        ))
        .unwrap();
        assert_eq!(rx.try_recv().unwrap(), Packet::ClipboardEnabled(false));
        assert_eq!(rx.try_recv().unwrap(), Packet::FileSync(false));
        app.event(Event::Message(1, Packet::FileSync(true)))
            .unwrap();
        assert_eq!(app.file_peer(), None);
        app.files_enabled = true;
        app.announce_files();
        assert_eq!(rx.try_recv().unwrap(), Packet::FileSync(true));
        assert_eq!(app.file_peer(), Some(1));
        let (other, _rx) = peer();
        app.event(Event::Joined(
            2,
            "other".into(),
            app.desktop.clone(),
            other,
            None,
        ))
        .unwrap();
        assert_eq!(app.file_peer(), None);
        assert_eq!(rx.try_recv().unwrap(), Packet::FileSync(false));
        app.event(Event::Left(2)).unwrap();
        assert_eq!(rx.try_recv().unwrap(), Packet::FileSync(true));
        assert_eq!(app.file_peer(), Some(1));
        app.event(Event::Message(1, Packet::FileSync(false)))
            .unwrap();
        assert_eq!(app.file_peer(), None);
    }

    #[test]
    fn clipboard_negotiation_excludes_disabled_peers_and_origin() {
        let mut app = controller();
        let mut receivers = vec![];
        for id in 1..=3 {
            let rx = join(&mut app, id, &id.to_string(), None);
            assert_eq!(rx.try_recv().unwrap(), Packet::ClipboardEnabled(false));
            receivers.push(rx);
        }
        for id in [1, 3] {
            app.event(Event::Message(id, Packet::ClipboardEnabled(true)))
                .unwrap();
        }
        app.broadcast(1, "共享文本");
        assert!(receivers[0].is_empty());
        assert!(receivers[1].is_empty());
        assert_eq!(
            receivers[2].try_recv().unwrap(),
            Packet::Text("共享文本".into())
        );
        app.event(Event::Message(3, Packet::ClipboardEnabled(false)))
            .unwrap();
        app.broadcast(1, "进一步测试");
        assert!(receivers[2].is_empty());
    }
}
