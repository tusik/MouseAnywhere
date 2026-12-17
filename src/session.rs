use crate::{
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
    pub clipboard: bool,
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
    transfer: Transfer,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.link.close();
    }
}

struct Clipboard {
    system: arboard::Clipboard,
    previous: Option<String>,
}
impl Clipboard {
    fn open() -> Option<Self> {
        let mut system = arboard::Clipboard::new().ok()?;
        let previous = system.get_text().ok();
        Some(Self { system, previous })
    }
    fn poll(&mut self, key: &Key) -> Option<String> {
        let text = self.system.get_text().ok()?;
        if Some(&text) == self.previous.as_ref() {
            return None;
        }
        self.previous = Some(text.clone());
        if text.is_empty() || text.len() > MAX_TEXT || text.contains(&hex::encode(key)) {
            return None;
        }
        Some(text)
    }
    fn put(&mut self, text: String) -> bool {
        if self.system.set_text(text.clone()).is_err() {
            return false;
        }
        self.previous = Some(text);
        true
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
    clip_error: bool,
    focused: bool,
}

impl Runtime {
    fn update(&mut self, o: Options) {
        let previous = self.clip.is_some();
        if !o.clipboard {
            self.clip = None;
        } else if self.clip.is_none() {
            self.clip = Clipboard::open();
        }
        self.clip_error = o.clipboard && self.clip.is_none();
        if previous != self.clip.is_some() {
            for p in self.peers.values() {
                p.link.send(Packet::ClipboardEnabled(self.clip.is_some()));
            }
        }
        let mut r = self.router.lock().unwrap();
        r.edge = o.edge;
        r.hotkeys = o.hotkeys;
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
                link.send(Packet::ClipboardEnabled(self.clip.is_some()));
                self.peers.insert(
                    id,
                    Peer {
                        name,
                        link,
                        clipboard: false,
                        transfer: Transfer::default(),
                    },
                );
            }
            Event::Left(id, msg) => {
                self.peers.remove(&id);
                if !self.host {
                    return Err(msg);
                }
                self.router.lock().unwrap().remove(id);
            }
            Event::Message(id, packet) => {
                let Some(peer) = self.peers.get_mut(&id) else {
                    return Ok(());
                };
                if peer.link.dead() {
                    return Ok(());
                }
                match packet {
                    Packet::ClipboardEnabled(enabled) => peer.clipboard = enabled,
                    Packet::Text(text)
                        if peer.clipboard && !text.is_empty() && text.len() <= MAX_TEXT =>
                    {
                        if let Some(clip) = &mut self.clip {
                            self.clip_error = !clip.put(text.clone());
                            if self.host {
                                self.broadcast(id, &text);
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
        if last_clip.elapsed() >= Duration::from_millis(350) {
            if let Some(text) = runtime.clip.as_mut().and_then(|c| c.poll(&config.key)) {
                runtime.broadcast(LOCAL, &text);
            }
            last_clip = Instant::now();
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
    #[test]
    fn clipboard_negotiation_excludes_disabled_peers_and_origin() {
        let size = Screen { w: 800, h: 600 };
        let mut app = Runtime {
            peers: HashMap::new(),
            router: Arc::new(Mutex::new(Router::new(size))),
            injector: Injector::default(),
            size,
            host: true,
            clip: None,
            clip_error: false,
            focused: false,
        };
        let mut receivers = vec![];
        for id in 1..=3 {
            let (tx, rx) = unbounded();
            app.event(Event::Joined(
                id,
                id.to_string(),
                size,
                Link {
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
