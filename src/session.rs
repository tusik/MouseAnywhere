use crate::{
    clipboard::{Change, Clipboard, FileSync},
    platform::{self, Injector},
    router::{Router, Shared, LOCAL},
    transfer::{Progress, Transfer},
    wire::{self, Event, Id, Key, Link, Packet, Screen, MAX_TEXT},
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
    pub name: String,
    pub key: Key,
    pub host: Option<SocketAddr>, // None starts a controller.
    pub options: Options,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub edge: bool,
    pub hotkeys: bool,
    pub adapt_shortcuts: bool,
    pub clipboard: bool,
    pub file_clipboard: bool,
}

pub enum Command {
    Update(Options),
    Reorder(Id, i32),
    Send(Id, PathBuf),
    Answer(Id, Option<PathBuf>),
    Home,
}

#[derive(Default, Clone)]
pub struct View {
    pub peers: Vec<(Id, String, Progress)>,
    pub active: Id,
    pub status: String,
    pub clipboard_error: bool,
    pub file_status: String,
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
            status: "正在启动…".into(),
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
    link: Link,
    clipboard: bool,
    file_sync: bool,
    transfer: Transfer,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.link.close();
    }
}

fn dial(addr: SocketAddr, key: Key, name: String, size: Screen, tx: Sender<Event>) {
    thread::spawn(move || {
        let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_secs(4)) else {
            let _ = tx.send(Event::Failed("连接失败，请检查地址、局域网及防火墙".into()));
            return;
        };
        if wire::connect(s, false, key, name, size, tx.clone()).is_err() {
            let _ = tx.send(Event::Failed("配对失败，请确认密钥和软件版本".into()));
        }
    });
}

fn accept(
    listener: &TcpListener,
    config: &Config,
    size: Screen,
    tx: &Sender<Event>,
    count: &Arc<AtomicUsize>,
) {
    if count.load(Ordering::Acquire) >= 8 {
        return;
    }
    if let Ok((s, _)) = listener.accept() {
        let tx = tx.clone();
        let key = config.key;
        let name = config.name.clone();
        let count = count.clone();
        count.fetch_add(1, Ordering::AcqRel);
        thread::spawn(move || {
            if s.set_nonblocking(false).is_ok() {
                let _ = wire::connect(s, true, key, name, size, tx);
            }
            count.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

struct Runtime {
    peers: HashMap<Id, Peer>,
    router: Shared,
    injector: Injector,
    size: Screen,
    host: bool,
    clip: Option<Clipboard>,
    text_enabled: bool,
    files_enabled: bool,
    files: FileSync,
    clip_error: bool,
    focused: bool,
}

impl Runtime {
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

    fn file_status(&self) -> String {
        if !self.files_enabled || self.peers.is_empty() {
            return String::new();
        }
        if self.peers.len() != 1 {
            return "多台接收机在线，文件剪贴板已暂停".into();
        }
        if self.file_peer().is_none() {
            return "请在对端更新程序并开启文件剪贴板".into();
        }
        let status = self.files.status();
        if status.is_empty() {
            "已连接，可复制普通文件".into()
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
        r.hotkeys = o.hotkeys;
        r.adapt_shortcuts = o.adapt_shortcuts;
    }
    fn command(&mut self, c: Command) {
        match c {
            Command::Update(o) => self.update(o),
            Command::Reorder(id, d) => self.router.lock().unwrap().reorder(id, d),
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
    fn event(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::Failed(msg) => return Err(msg),
            Event::Joined(id, name, size, link) => {
                if self.peers.contains_key(&id) || (!self.host && !self.peers.is_empty()) {
                    link.close();
                    return Ok(());
                }
                if self.host {
                    self.router.lock().unwrap().add(id, size, link.clone());
                }
                link.send(Packet::ClipboardEnabled(self.text_enabled));
                self.peers.insert(
                    id,
                    Peer {
                        name,
                        link,
                        clipboard: false,
                        file_sync: false,
                        transfer: Transfer::default(),
                    },
                );
                self.announce_files();
            }
            Event::Left(id, msg) => {
                self.peers.remove(&id);
                self.files = FileSync::default();
                self.announce_files();
                if !self.host {
                    return Err(msg);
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
                        self.injector.apply(packet, self.size);
                    }
                    p => peer.transfer.receive(p, &peer.link),
                }
            }
        }
        Ok(())
    }
    fn view(&self, local: &str) -> View {
        let r = self.router.lock().unwrap();
        let mut order = r.order();
        let mut active = r.active;
        if !self.host {
            order.extend(self.peers.keys());
            if !self.focused {
                active = self.peers.keys().next().copied().unwrap_or(LOCAL);
            }
        }
        drop(r);
        let peers = order
            .into_iter()
            .filter_map(|id| {
                if id == LOCAL {
                    Some((id, local.to_owned(), Progress::default()))
                } else {
                    self.peers
                        .get(&id)
                        .map(|p| (id, p.name.clone(), p.transfer.progress()))
                }
            })
            .collect();
        let status = match (self.host, self.peers.is_empty(), self.focused) {
            (true, true, _) => "等待其他电脑加入".into(),
            (true, false, _) => format!("已连接 {} 台电脑", self.peers.len()),
            (false, true, _) => "正在连接主控机…".into(),
            (false, false, true) => "正在接收键鼠输入".into(),
            (false, false, false) => "已连接主控机".into(),
        };
        View {
            peers,
            active,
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
) -> Result<(), String> {
    // Only the receiver posts events. The controller tests its actual event tap in capture().
    if config.host.is_some() {
        platform::check_receiver_access()?;
    }
    let size = platform::screen();
    let router = Arc::new(Mutex::new(Router::new(size)));
    let host = config.host.is_none();
    let (tx, rx) = bounded(1024);
    let mut runtime = Runtime {
        peers: HashMap::new(),
        router: router.clone(),
        injector: Injector::default(),
        size,
        host,
        clip: None,
        text_enabled: false,
        files_enabled: false,
        files: FileSync::default(),
        clip_error: false,
        focused: false,
    };
    runtime.update(config.options);
    let listener = if let Some(addr) = config.host {
        dial(addr, config.key, config.name.clone(), size, tx.clone());
        None
    } else {
        let socket = TcpListener::bind(("0.0.0.0", PORT))
            .map_err(|e| format!("无法监听端口 {PORT}，{e}"))?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = stop.clone();
        let errors = tx.clone();
        thread::spawn(move || {
            if let Err(msg) = platform::capture(router, stop) {
                let _ = errors.send(Event::Failed(msg));
            }
        });
        Some(socket)
    };
    let sessions = Arc::new(AtomicUsize::new(0));
    let mut last_clip = Instant::now();
    let mut last_view = Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) {
        if let Some(socket) = &listener {
            accept(socket, &config, size, &tx, &sessions);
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
            *view.lock().unwrap() = runtime.view(&config.name);
            last_view = Instant::now();
        }
    }
    runtime.router.lock().unwrap().home();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn controller() -> Runtime {
        let size = Screen { w: 800, h: 600 };
        Runtime {
            peers: HashMap::new(),
            router: Arc::new(Mutex::new(Router::new(size))),
            injector: Injector::default(),
            size,
            host: true,
            clip: None,
            text_enabled: false,
            files_enabled: false,
            files: FileSync::default(),
            clip_error: false,
            focused: false,
        }
    }

    #[test]
    fn file_clipboard_requires_both_peers_and_pauses_when_another_joins() {
        let mut app = controller();
        let peer = || {
            let (tx, rx) = unbounded();
            (
                Link {
                    platform: Some(wire::Platform::Mac),
                    fast: tx.clone(),
                    normal: tx,
                    closed: Arc::new(AtomicBool::new(false)),
                },
                rx,
            )
        };
        let (link, rx) = peer();
        app.event(Event::Joined(1, "Mac".into(), app.size, link))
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
        app.event(Event::Joined(2, "other".into(), app.size, other))
            .unwrap();
        assert_eq!(app.file_peer(), None);
        assert_eq!(rx.try_recv().unwrap(), Packet::FileSync(false));
        app.event(Event::Left(2, "".into())).unwrap();
        assert_eq!(rx.try_recv().unwrap(), Packet::FileSync(true));
        assert_eq!(app.file_peer(), Some(1));
        app.event(Event::Message(1, Packet::FileSync(false)))
            .unwrap();
        assert_eq!(app.file_peer(), None);
    }

    #[test]
    fn clipboard_negotiation_excludes_disabled_peers_and_origin() {
        let mut app = controller();
        let size = app.size;
        let mut receivers = vec![];
        for id in 1..=3 {
            let (tx, rx) = unbounded();
            app.event(Event::Joined(
                id,
                id.to_string(),
                size,
                Link {
                    platform: None,
                    fast: tx.clone(),
                    normal: tx,
                    closed: Arc::new(AtomicBool::new(false)),
                },
            ))
            .unwrap();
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
