use crate::i18n::Message;
use crate::wire::{Link, Packet, CHUNK};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

struct Outbound {
    file: File,
    name: String,
    size: u64,
    sent: u64,
    accepted: bool,
    ended: bool,
}

struct Download {
    tmp: NamedTempFile,
    dest: PathBuf,
    received: u64,
    failed: bool,
}

#[derive(Default)]
pub struct Transfer {
    outbound: Option<Outbound>,
    offer: Option<(String, u64)>,
    download: Option<Download>,
    note: Message,
}

#[derive(Clone, Default)]
pub struct Progress {
    pub offer: Option<(String, u64)>,
    pub busy: bool,
    pub status: Message,
    pub ratio: Option<f32>,
}

pub fn readable_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{:.1} MB", n as f64 / 1048576.)
    }
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

impl Transfer {
    pub fn progress(&self) -> Progress {
        let mut info = Progress {
            busy: self.outbound.is_some(),
            status: self.note.clone(),
            ..Default::default()
        };
        if let Some(out) = &self.outbound {
            info.status = if out.ended {
                Message::WaitingForSave(out.name.clone())
            } else if out.accepted {
                Message::Sending(out.name.clone())
            } else {
                Message::WaitingForPeer(out.name.clone())
            };
            if out.accepted {
                info.ratio = Some(out.sent as f32 / out.size.max(1) as f32);
            }
        }
        if let Some((name, size)) = &self.offer {
            if let Some(d) = &self.download {
                info.status = Message::Receiving(name.clone());
                info.ratio = Some(d.received as f32 / (*size).max(1) as f32);
            } else {
                info.offer = self.offer.clone();
            }
        }
        info
    }

    pub fn offer(&mut self, path: &Path, link: &Link) {
        if self.outbound.is_some() {
            return;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !valid(&name) || !path.is_file() {
            self.note = Message::InvalidFile;
            return;
        }
        let Ok((size, file)) = File::open(path).and_then(|f| Ok((f.metadata()?.len(), f))) else {
            self.note = Message::ReadFailed;
            return;
        };
        if link.send(Packet::Offer(name.clone(), size)) {
            self.outbound = Some(Outbound {
                file,
                name,
                size,
                sent: 0,
                accepted: false,
                ended: false,
            });
        }
    }

    pub fn answer(&mut self, path: Option<PathBuf>, link: &Link) {
        if self.download.is_some() || self.offer.is_none() {
            return;
        }
        if let Some(dest) = path {
            if dest.exists() {
                self.note = Message::FileExists;
                return;
            }
            let Some(parent) = dest.parent() else { return };
            match NamedTempFile::new_in(parent) {
                Ok(tmp) => {
                    self.download = Some(Download {
                        tmp,
                        dest,
                        received: 0,
                        failed: false,
                    });
                    link.send(Packet::Accept(true));
                    return;
                }
                Err(_) => {
                    self.note = Message::InvalidFolder;
                    return;
                }
            }
        }
        self.offer = None;
        self.note = Message::Declined;
        link.send(Packet::Accept(false));
    }

    pub fn receive(&mut self, p: Packet, link: &Link) {
        match p {
            Packet::Offer(name, size) if self.offer.is_none() && valid(&name) => {
                self.offer = Some((name, size));
                self.note = Message::Empty;
            }
            Packet::Accept(yes) if self.outbound.as_ref().is_some_and(|s| !s.accepted) => {
                if yes {
                    self.outbound.as_mut().unwrap().accepted = true;
                } else {
                    self.outbound = None;
                    self.note = Message::PeerDeclined;
                }
            }
            Packet::Data(data) if !data.is_empty() && data.len() <= CHUNK => {
                let (Some(d), Some((_, size))) = (&mut self.download, &self.offer) else {
                    link.close();
                    return;
                };
                if data.len() as u64 > *size - d.received {
                    link.close();
                    return;
                }
                if !d.failed && d.tmp.write_all(&data).is_err() {
                    d.failed = true
                }
                d.received += data.len() as u64;
            }
            Packet::End => {
                let (Some(d), Some((_, size))) = (self.download.take(), self.offer.take()) else {
                    link.close();
                    return;
                };
                let ok = !d.failed
                    && d.received == size
                    && d.tmp.as_file().sync_all().is_ok()
                    && d.tmp.persist_noclobber(&d.dest).is_ok();
                self.note = if ok {
                    Message::Saved(d.dest.display().to_string())
                } else {
                    Message::ReceiveFailed
                };
                link.send(Packet::Receipt(ok));
            }
            Packet::Receipt(ok) if self.outbound.as_ref().is_some_and(|s| s.ended) => {
                let out = self.outbound.take().unwrap();
                self.note = if ok {
                    Message::Sent(out.name)
                } else {
                    Message::PeerSaveFailed
                };
            }
            _ => link.close(),
        }
    }

    pub fn pump(&mut self, link: &Link) {
        let Some(out) = &mut self.outbound else {
            return;
        };
        if !out.accepted || out.ended {
            return;
        }
        for _ in 0..4 {
            if link.normal.len() >= 8 {
                return;
            }
            let remaining = out.size - out.sent;
            let mut data = vec![0; remaining.min(CHUNK as u64) as usize];
            match out.file.read(&mut data) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(0) | Err(_) => {
                    link.send(Packet::End);
                    out.ended = true;
                    return;
                }
                Ok(n) => {
                    data.truncate(n);
                    out.sent += n as u64;
                    if !link.send(Packet::Data(data)) {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;
    use std::sync::{atomic::AtomicBool, Arc};
    fn pair() -> (Link, crossbeam_channel::Receiver<Packet>) {
        let (tx, rx) = unbounded();
        (
            Link {
                layout_sync: false,
                platform: None,
                fast: tx.clone(),
                normal: tx,
                closed: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }
    #[test]
    fn file_roundtrip_requires_approval_and_preserves_existing() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("源文件.bin");
        let dest = dir.path().join("副本.bin");
        for size in [0, CHUNK * 5 + 1] {
            let data = vec![42; size];
            std::fs::write(&src, &data).unwrap();
            let (a, rx) = pair();
            let (b, reply) = pair();
            let mut tx = Transfer::default();
            let mut recv = Transfer::default();
            tx.offer(&src, &a);
            recv.receive(rx.recv().unwrap(), &b);
            tx.pump(&a);
            assert!(rx.is_empty());
            recv.answer(Some(src.clone()), &b);
            assert!(reply.is_empty());
            let path = dest.with_extension(size.to_string());
            recv.answer(Some(path.clone()), &b);
            tx.receive(reply.recv().unwrap(), &a);
            for _ in 0..5 {
                tx.pump(&a);
                for p in rx.try_iter() {
                    recv.receive(p, &b);
                }
            }
            tx.receive(reply.try_recv().unwrap(), &a);
            assert!(!tx.progress().busy);
            assert_eq!(std::fs::read(path).unwrap(), data);
        }
    }
    #[test]
    fn invalid_paths_and_unapproved_content_close_link() {
        for bad in [Packet::Offer("../x".into(), 3), Packet::Data(vec![1])] {
            let (link, _rx) = pair();
            Transfer::default().receive(bad, &link);
            assert!(link.dead());
        }
    }
}
