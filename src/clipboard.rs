use crate::i18n::Message;
#[cfg(not(target_os = "linux"))]
use crate::platform::{clipboard_revision, has_file_list};
use crate::wire::{Id, Key, Link, Packet, CHUNK, MAX_TEXT};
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
    #[cfg(target_os = "linux")]
    watch: crate::platform::ClipboardWatch,
    revision: u64,
    // Finder and Explorer consume these paths later, when the user pastes.
    cache: Option<Cache>,
}
impl Clipboard {
    pub fn open() -> Option<Self> {
        let system = arboard::Clipboard::new().ok()?;
        Some(Self {
            system,
            #[cfg(target_os = "linux")]
            watch: crate::platform::ClipboardWatch::open().ok()?,
            #[cfg(target_os = "linux")]
            revision: 0,
            #[cfg(not(target_os = "linux"))]
            revision: clipboard_revision(),
            cache: None,
        })
    }

    fn current_revision(&mut self) -> u64 {
        #[cfg(target_os = "linux")]
        {
            self.watch.revision()
        }
        #[cfg(not(target_os = "linux"))]
        {
            clipboard_revision()
        }
    }

    pub fn poll(&mut self, key: &Key, text_enabled: bool, files_enabled: bool) -> Option<Change> {
        let revision = self.current_revision();
        if revision == self.revision {
            return None;
        }
        // Finder can advertise the same item as a URL, a file and plain text.
        // A local path must never be sent as a fallback for file contents.
        #[cfg(not(target_os = "linux"))]
        let has_files = has_file_list();
        // X11 exposes file lists as text/uri-list. Reuse the probe result and
        // only fall back to plain text when this target is absent.
        #[cfg(target_os = "linux")]
        let files = self.system.get().file_list();
        #[cfg(target_os = "linux")]
        let has_files = !matches!(files, Err(arboard::Error::ContentNotAvailable));
        let change = match (has_files, files_enabled, text_enabled) {
            (true, true, _) => {
                #[cfg(not(target_os = "linux"))]
                let files = self.system.get().file_list();
                match files {
                    Ok(paths) if !paths.is_empty() => Change::Files(paths),
                    Err(arboard::Error::ClipboardOccupied) => return None,
                    _ => Change::Other,
                }
            }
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
        if self.current_revision() != revision {
            return None;
        }
        self.revision = revision;
        Some(change)
    }

    pub fn put(&mut self, text: String) -> bool {
        if self.system.set_text(text).is_err() {
            return false;
        }
        self.revision = self.current_revision();
        true
    }

    fn publish(&mut self, cache: Cache) -> bool {
        if self.current_revision() != self.revision {
            return false;
        }
        #[cfg(windows)]
        if self.system.clear().is_err() {
            return false;
        }
        if self.system.set().file_list(&cache.paths).is_err() {
            return false;
        }
        self.revision = self.current_revision();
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

fn check_manifest(items: &Manifest) -> Result<u64, Message> {
    if items.is_empty() || items.len() > MAX_FILES {
        return Err(Message::FileCount);
    }
    let mut total = 0;
    let mut names = HashSet::new();
    for (name, size) in items {
        if !valid_name(name) || !names.insert(name.to_lowercase()) {
            return Err(Message::DuplicateName);
        }
        if *size > MAX_BYTES - total {
            return Err(Message::TooLarge);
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
    fn open(paths: Vec<PathBuf>) -> Result<(Manifest, Self), Message> {
        if paths.len() > MAX_FILES {
            return Err(Message::TooMany);
        }
        let mut items = Vec::new();
        let mut queue = VecDeque::new();
        for path in paths {
            if !path.is_absolute() {
                return Err(Message::LocalOnly);
            }
            #[cfg(windows)]
            if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
            {
                return Err(Message::NetworkFile);
            }
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or(Message::InvalidName)?;
            if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(Message::RegularOnly);
            }
            let file = File::open(&path).map_err(|_| Message::ClipboardRead)?;
            let size = file.metadata().map_err(|_| Message::SizeFailed)?.len();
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

    fn create(id: Id, items: Manifest) -> Result<(Self, Cache), Message> {
        let total = check_manifest(&items)?;
        let dir = tempfile::Builder::new()
            .prefix("MouseAnywhere-")
            .tempdir()
            .map_err(|_| Message::CacheFailed)?;
        let mut queue = VecDeque::new();
        let mut paths = Vec::new();
        for (name, size) in items {
            let path = dir.path().join(name);
            let file = File::create_new(&path).map_err(|_| Message::TempFileFailed)?;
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
    note: Message,
}

impl FileSync {
    pub fn receiving(&self) -> bool {
        self.receiving.is_some()
    }
    pub fn status(&self) -> Message {
        let percent = |b: &Batch| b.done * 100 / b.total.max(1);
        if let Some((batch, _)) = &self.receiving {
            Message::ClipboardReceiving(percent(batch))
        } else if let Some(batch) = &self.sending {
            Message::ClipboardSending(percent(batch))
        } else {
            self.note.clone()
        }
    }

    pub fn cancel(&mut self, link: &Link) {
        if self.sending.take().is_some() {
            link.send(Packet::ClipFinish(false));
        }
        if let Some((batch, _)) = self.receiving.take() {
            link.send(Packet::ClipResult(batch.id, false));
        }
        self.awaiting = None;
        self.note = Message::Empty;
    }

    pub fn start(&mut self, paths: Vec<PathBuf>, link: &Link) {
        self.cancel(link);
        match Batch::open(paths) {
            Ok((items, batch)) => {
                if link.send(Packet::ClipStart(batch.id, items)) {
                    self.sending = Some(batch);
                }
            }
            Err(msg) => self.note = msg,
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
                        self.note = Message::AwaitClipboard;
                    } else {
                        self.note = Message::CopyFailed;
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
                        self.note = msg;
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
                    self.note = Message::ClipboardWrite;
                }
            }
            Packet::ClipFinish(ok) => {
                let Some((batch, cache)) = self.receiving.take() else {
                    return;
                };
                let saved = ok && batch.queue.is_empty() && publish(cache);
                link.send(Packet::ClipResult(batch.id, saved));
                self.note = if saved {
                    Message::PasteReady
                } else {
                    Message::CopyInterrupted
                };
            }
            Packet::ClipResult(id, ok)
                if self.awaiting == Some(id)
                    || self.sending.as_ref().is_some_and(|b| b.id == id) =>
            {
                self.awaiting = None;
                self.sending = None;
                self.note = if ok {
                    Message::PeerPasteReady
                } else {
                    Message::CopyRejected
                };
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
                layout_sync: false,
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
        assert_eq!(tx.status(), Message::PeerPasteReady);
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
