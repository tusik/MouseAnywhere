use crate::{
    platform::{clipboard_revision, has_file_list},
    wire::{Id, Key, Link, Packet, CHUNK, MAX_TEXT},
};
use std::{
    collections::{HashSet, VecDeque},
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
};
use tempfile::TempDir;

const MAX_FILES: usize = 64;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
type Manifest = Vec<(String, u64)>;

pub enum Change {
    Text(String),
    Files(Vec<PathBuf>),
    Other,
}

pub struct Clipboard {
    system: arboard::Clipboard,
    revision: u64,
    // Finder and Explorer consume these paths later, when the user pastes.
    cache: Option<Cache>,
}
impl Clipboard {
    pub fn open() -> Option<Self> {
        let system = arboard::Clipboard::new().ok()?;
        Some(Self {
            system,
            revision: clipboard_revision(),
            cache: None,
        })
    }

    pub fn poll(&mut self, key: &Key, text_enabled: bool, files_enabled: bool) -> Option<Change> {
        let revision = clipboard_revision();
        if revision == self.revision {
            return None;
        }
        // Finder can advertise the same item as a URL, a file and plain text.
        // A local path must never be sent as a fallback for file contents.
        let change = match (has_file_list(), files_enabled, text_enabled) {
            (true, true, _) => match self.system.get().file_list() {
                Ok(paths) if !paths.is_empty() => Change::Files(paths),
                Err(arboard::Error::ClipboardOccupied) => return None,
                _ => Change::Other,
            },
            (false, _, true) => match self.system.get_text() {
                Ok(text)
                    if !text.is_empty()
                        && text.len() <= MAX_TEXT
                        && !text.contains(&hex::encode(key)) =>
                {
                    Change::Text(text)
                }
                Err(arboard::Error::ClipboardOccupied) => return None,
                _ => Change::Other,
            },
            _ => Change::Other,
        };
        if clipboard_revision() != revision {
            return None;
        }
        self.revision = revision;
        Some(change)
    }

    pub fn put(&mut self, text: String) -> bool {
        if self.system.set_text(text).is_err() {
            return false;
        }
        self.revision = clipboard_revision();
        true
    }

    fn publish(&mut self, cache: Cache) -> bool {
        if clipboard_revision() != self.revision {
            return false;
        }
        #[cfg(windows)]
        if self.system.clear().is_err() {
            return false;
        }
        if self.system.set().file_list(&cache.paths).is_err() {
            return false;
        }
        self.revision = clipboard_revision();
        self.cache = Some(cache);
        true
    }
}

// Wire names must be safe single components on *both* platforms. In
// particular, Windows treats device names specially even with an extension.
fn valid_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 255
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}

fn check_manifest(items: &Manifest) -> Result<u64, &'static str> {
    if items.is_empty() || items.len() > MAX_FILES {
        return Err("一次可复制 1 到 64 个普通文件");
    }
    let mut total = 0;
    let mut names = HashSet::new();
    for (name, size) in items {
        if !valid_name(name) || !names.insert(name.to_lowercase()) {
            return Err("文件名重复或不兼容，请重命名后再复制");
        }
        if *size > MAX_BYTES - total {
            return Err("文件总大小超过 512 MiB，请使用文件传输");
        }
        total += size;
    }
    Ok(total)
}

struct Cache {
    _dir: TempDir,
    paths: Vec<PathBuf>,
}

struct Batch {
    id: Id,
    queue: VecDeque<(File, u64)>,
    total: u64,
    done: u64,
}

impl Batch {
    fn open(paths: Vec<PathBuf>) -> Result<(Manifest, Self), &'static str> {
        if paths.len() > MAX_FILES {
            return Err("一次最多复制 64 个文件");
        }
        let mut items = Vec::new();
        let mut queue = VecDeque::new();
        for path in paths {
            if !path.is_absolute() {
                return Err("仅支持本机文件");
            }
            #[cfg(windows)]
            if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
            {
                return Err("请先将网络文件保存到本机");
            }
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or("无法识别文件名")?;
            if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err("只支持普通文件，文件夹请先压缩");
            }
            let file = File::open(&path).map_err(|_| "无法读取复制的文件")?;
            let size = file.metadata().map_err(|_| "无法读取文件大小")?.len();
            items.push((name.to_owned(), size));
            if size > 0 {
                queue.push_back((file, size));
            }
        }
        let total = check_manifest(&items)?;
        Ok((
            items,
            Self {
                id: rand::random(),
                queue,
                total,
                done: 0,
            },
        ))
    }

    fn create(id: Id, items: Manifest) -> Result<(Self, Cache), &'static str> {
        let total = check_manifest(&items)?;
        let dir = tempfile::Builder::new()
            .prefix("MouseAnywhere-")
            .tempdir()
            .map_err(|_| "无法创建剪贴板缓存")?;
        let mut queue = VecDeque::new();
        let mut paths = Vec::new();
        for (name, size) in items {
            let path = dir.path().join(name);
            let file = File::create_new(&path).map_err(|_| "无法创建临时文件，请检查文件名")?;
            if size > 0 {
                queue.push_back((file, size));
            }
            paths.push(path);
        }
        Ok((
            Self {
                id,
                queue,
                total,
                done: 0,
            },
            Cache { _dir: dir, paths },
        ))
    }

    fn advance(&mut self, n: usize) {
        let (_, remaining) = self.queue.front_mut().unwrap();
        *remaining -= n as u64;
        self.done += n as u64;
        if *remaining == 0 {
            self.queue.pop_front();
        }
    }

    fn read(&mut self) -> io::Result<Option<Vec<u8>>> {
        let Some((file, remaining)) = self.queue.front_mut() else {
            return Ok(None);
        };
        let mut data = vec![0; (*remaining).min(CHUNK as u64) as usize];
        file.read_exact(&mut data)?;
        self.advance(data.len());
        Ok(Some(data))
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let Some((file, remaining)) = self.queue.front_mut() else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        if data.is_empty() || data.len() > CHUNK || data.len() as u64 > *remaining {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.write_all(data)?;
        self.advance(data.len());
        Ok(())
    }
}

#[derive(Default)]
pub struct FileSync {
    sending: Option<Batch>,
    awaiting: Option<Id>,
    receiving: Option<(Batch, Cache)>,
    note: String,
}

impl FileSync {
    pub fn receiving(&self) -> bool {
        self.receiving.is_some()
    }
    pub fn status(&self) -> String {
        let (action, batch) = if let Some((b, _)) = &self.receiving {
            ("接收", b)
        } else if let Some(b) = &self.sending {
            ("发送", b)
        } else {
            return self.note.clone();
        };
        format!(
            "文件剪贴板正在{action} · {}%",
            batch.done * 100 / batch.total.max(1)
        )
    }

    pub fn cancel(&mut self, link: &Link) {
        if self.sending.take().is_some() {
            link.send(Packet::ClipFinish(false));
        }
        if let Some((batch, _)) = self.receiving.take() {
            link.send(Packet::ClipResult(batch.id, false));
        }
        self.awaiting = None;
        self.note.clear();
    }

    pub fn start(&mut self, paths: Vec<PathBuf>, link: &Link) {
        self.cancel(link);
        match Batch::open(paths) {
            Ok((items, batch)) => {
                if link.send(Packet::ClipStart(batch.id, items)) {
                    self.sending = Some(batch);
                }
            }
            Err(msg) => self.note = msg.into(),
        }
    }

    pub fn pump(&mut self, link: &Link) {
        let Some(batch) = self.sending.as_mut() else {
            return;
        };
        for _ in 0..4 {
            if link.normal.len() >= 8 {
                return;
            }
            match batch.read() {
                Ok(Some(data)) => {
                    if !link.send(Packet::ClipData(data)) {
                        return;
                    }
                }
                result => {
                    link.send(Packet::ClipFinish(result.is_ok()));
                    if result.is_ok() {
                        self.awaiting = Some(batch.id);
                        self.note = "等待对端写入剪贴板".into();
                    } else {
                        self.note = "读取失败，请重新复制文件".into();
                    }
                    self.sending = None;
                    return;
                }
            }
        }
    }

    pub fn receive(&mut self, packet: Packet, link: &Link, clip: &mut Clipboard) {
        self.handle(packet, link, |cache| clip.publish(cache));
    }

    fn handle(&mut self, packet: Packet, link: &Link, publish: impl FnOnce(Cache) -> bool) {
        match packet {
            Packet::ClipStart(id, items) => {
                self.receiving = None;
                match Batch::create(id, items) {
                    Ok(incoming) => self.receiving = Some(incoming),
                    Err(msg) => {
                        self.note = msg.into();
                        link.send(Packet::ClipResult(id, false));
                    }
                }
            }
            Packet::ClipData(data) => {
                let Some((batch, _)) = &mut self.receiving else {
                    return;
                };
                if batch.write(&data).is_err() {
                    link.send(Packet::ClipResult(batch.id, false));
                    self.receiving = None;
                    self.note = "文件剪贴板写入失败".into();
                }
            }
            Packet::ClipFinish(ok) => {
                let Some((batch, cache)) = self.receiving.take() else {
                    return;
                };
                let saved = ok && batch.queue.is_empty() && publish(cache);
                link.send(Packet::ClipResult(batch.id, saved));
                self.note = if saved {
                    "文件已就绪，可以粘贴"
                } else {
                    "同步中断或剪贴板已变化，请重新复制"
                }
                .into();
            }
            Packet::ClipResult(id, ok)
                if self.awaiting == Some(id)
                    || self.sending.as_ref().is_some_and(|b| b.id == id) =>
            {
                self.awaiting = None;
                self.sending = None;
                self.note = if ok {
                    "对方已可粘贴文件"
                } else {
                    "对端未接收，请重新复制文件"
                }
                .into();
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{bounded, Receiver};
    use std::{
        fs,
        sync::{atomic::AtomicBool, Arc},
    };

    fn channel() -> (Link, Receiver<Packet>) {
        let (tx, rx) = bounded(16);
        (
            Link {
                platform: Some(crate::wire::Platform::Mac),
                fast: tx.clone(),
                normal: tx,
                closed: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }

    #[test]
    fn copied_files_are_published_together_and_only_after_completion() {
        let folder = tempfile::tempdir().unwrap();
        let paths = ["设计 文稿.bin", "empty.txt", "last.dat"].map(|name| folder.path().join(name));
        let contents = [vec![0xff; CHUNK * 10 + 77], vec![], vec![3, 4, 5]];
        for (path, bytes) in paths.iter().zip(&contents) {
            fs::write(path, bytes).unwrap();
        }
        let (sender, packets) = channel();
        let (receiver, acks) = channel();
        let mut tx = FileSync::default();
        let mut rx = FileSync::default();
        tx.start(paths.to_vec(), &sender);
        let mut published = None;
        for _ in 0..8 {
            tx.pump(&sender);
            for packet in packets.try_iter() {
                let done = matches!(packet, Packet::ClipFinish(true));
                let encoded = postcard::to_allocvec(&packet).unwrap();
                assert!(encoded.len() + 16 <= 65535);
                rx.handle(
                    postcard::from_bytes(&encoded).unwrap(),
                    &receiver,
                    |cache| {
                        assert!(done && published.is_none());
                        published = Some(cache);
                        true
                    },
                );
            }
        }
        let cache = published.unwrap();
        assert_eq!(cache.paths.len(), 3);
        for (i, path) in cache.paths.iter().enumerate() {
            assert_ne!(path, &paths[i]);
            assert_eq!(path.file_name(), paths[i].file_name());
            assert_eq!(fs::read(path).unwrap(), contents[i]);
        }
        tx.handle(acks.try_recv().unwrap(), &sender, |_| panic!());
        assert!(tx.awaiting.is_none());
        assert_eq!(tx.status(), "对方已可粘贴文件");
        let path = cache.paths[0].clone();
        drop(cache);
        assert!(!path.exists());
    }

    #[test]
    fn reject_traversal_devices_duplicates_and_oversized_batches() {
        for name in [
            "",
            ".",
            "..",
            "../escape",
            "C:\\test",
            "item:stream",
            "NUL.txt",
            "COM1",
            "image.",
            "x/y",
        ] {
            assert!(check_manifest(&vec![(name.into(), 1)]).is_err(), "{name}");
        }
        assert!(check_manifest(&vec![("A".into(), 1), ("a".into(), 2)]).is_err());
        assert!(check_manifest(&vec![("a".into(), MAX_BYTES), ("b".into(), u64::MAX)]).is_err());
        assert!(check_manifest(&vec![("x".into(), 0); MAX_FILES + 1]).is_err());
        let folder = tempfile::tempdir().unwrap();
        assert!(Batch::open(vec![folder.path().to_owned()]).is_err());
    }

    #[test]
    fn partial_cancelled_and_oversized_copies_preserve_previous_clipboard() {
        for packet in [
            Packet::ClipFinish(true),
            Packet::ClipFinish(false),
            Packet::ClipData(vec![0; 5]),
        ] {
            let (link, acks) = channel();
            let mut rx = FileSync::default();
            rx.handle(
                Packet::ClipStart(5, vec![("data.bin".into(), 4)]),
                &link,
                |_| panic!(),
            );
            assert!(rx.receiving());
            let path = rx.receiving.as_ref().unwrap().1.paths[0].clone();
            rx.handle(packet, &link, |_| panic!("must not publish partial files"));
            assert_eq!(acks.try_recv().unwrap(), Packet::ClipResult(5, false));
            assert!(!rx.receiving());
            assert!(!path.exists());
        }
    }
}
