use crate::{
    i18n::{Language, Message},
    keystore::{KeyStore, Slot},
    router::{Cell, EdgeRules},
    session::Options,
    wire::{DeviceId, Key},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tempfile::NamedTempFile;

pub type Positions = BTreeMap<String, Cell>;
pub type SharedPositions = Arc<Mutex<Positions>>;

// Only non-secret preferences belong here. Pairing keys live in the separate local store.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub device: DeviceId,
    pub discoverable: bool,
    pub pairs: Vec<crate::wire::pairing::Record>,
    pub language: Language,
    pub close_to_tray: bool,
    pub host: bool,
    pub name: String,
    pub ip: String,
    pub addr: String,
    pub options: Options,
    pub positions: Positions,
    pub edges: EdgeRules,
    pub edge_source: String,
    pub device_names: BTreeMap<String, String>,
    pub moving: String,
    pub anchor: String,
    pub file_target: String,
}

impl Default for Preferences {
    fn default() -> Self {
        let name = env::var("COMPUTERNAME")
            .or_else(|_| env::var("HOSTNAME"))
            .unwrap_or_else(|_| {
                if cfg!(windows) {
                    "Windows PC".into()
                } else if cfg!(target_os = "linux") {
                    "Linux PC".into()
                } else {
                    "Mac".into()
                }
            });
        Self {
            device: rand::random(),
            discoverable: true,
            pairs: Vec::new(),
            language: Language::System,
            close_to_tray: true,
            host: true,
            name: name.chars().take(24).collect(),
            ip: String::new(),
            addr: String::new(),
            options: Options::default(),
            positions: Positions::new(),
            edges: EdgeRules::default(),
            edge_source: String::new(),
            device_names: BTreeMap::new(),
            moving: String::new(),
            anchor: String::new(),
            file_target: String::new(),
        }
    }
}

pub fn path() -> Result<PathBuf, Message> {
    #[cfg(target_os = "linux")]
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    #[cfg(windows)]
    let root = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let root =
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    let root = root
        .filter(|p| p.is_absolute())
        .ok_or(Message::SettingsUnavailable)?;
    Ok(root.join("MouseAnywhere/settings.json"))
}

impl Preferences {
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let mut prefs: Self = serde_json::from_slice(&bytes)?;
        let range = prefs.options.edge_range;
        if range.start >= range.end || range.end > 100 {
            prefs.options.edge_range = crate::router::EdgeRange::FULL;
        }
        let mut occupied = HashSet::from([(0, 0)]);
        prefs.positions.retain(|key, cell| {
            !key.is_empty()
                && cell.0.unsigned_abs() <= 1_000_000
                && cell.1.unsigned_abs() <= 1_000_000
                && occupied.insert(*cell)
        });
        Ok(prefs)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(parent)?;
        let mut file = NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(file.as_file_mut(), self)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
}

pub fn parse_key(value: &str) -> Option<Key> {
    hex::decode(value.trim()).ok()?.try_into().ok()
}

pub struct Credential {
    store: KeyStore,
    slot: Slot,
    pub value: String,
    saved: Option<Key>,
    pub error: Option<Message>,
}

impl Credential {
    pub fn load(store: &KeyStore, slot: Slot) -> Self {
        let (saved, error) = match store.read(slot) {
            Ok(saved) => (saved, None),
            Err(_) => (None, Some(Message::CredentialRead)),
        };
        let value = match saved {
            Some(key) => hex::encode(key),
            None if matches!(slot, Slot::Host) => hex::encode(rand::random::<Key>()),
            None => String::new(),
        };
        Self {
            store: store.clone(),
            slot,
            value,
            saved,
            error,
        }
    }

    pub fn change(&mut self, key: Option<Key>) {
        self.value = key.map(hex::encode).unwrap_or_default();
        // Explicit rotation or removal may replace an unreadable file.
        self.error = None;
        self.save();
    }

    pub fn save(&mut self) {
        let key = match parse_key(&self.value) {
            Some(key) => Some(key),
            None if self.value.trim().is_empty() => None,
            None => return,
        };
        if self.error == Some(Message::CredentialRead) && matches!(self.slot, Slot::Host) {
            // Don't overwrite an unreadable file with the temporary startup key.
            return;
        }
        if key == self.saved {
            if self.error == Some(Message::CredentialWrite) {
                self.error = None;
            }
            return;
        }
        let result = match key {
            Some(ref bytes) => self.store.write(self.slot, bytes),
            None => self.store.remove(self.slot),
        };
        match result {
            Ok(()) => {
                self.saved = key;
                self.error = None;
            }
            Err(_) => self.error = Some(Message::CredentialWrite),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::EdgeRange;

    #[test]
    fn preferences_round_trip_and_replace_the_previous_file() {
        use crate::router::{Direction::*, ScreenEdge};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app/settings.json");
        let mut prefs = Preferences::load(&path).unwrap();
        prefs.save(&path).unwrap();
        prefs.language = Language::English;
        prefs.close_to_tray = false;
        prefs.host = false;
        prefs.name = "工作电脑".into();
        prefs.ip = "192.168.1.11".into();
        prefs.addr = "192.168.1.5".into();
        prefs.options = Options {
            edge: false,
            default_side: crate::router::Direction::Up,
            edge_range: EdgeRange { start: 16, end: 83 },
            hotkeys: false,
            adapt_shortcuts: false,
            clipboard: true,
            file_clipboard: true,
        };
        prefs.positions.insert("name:笔记本".into(), (-1, -2));
        prefs.moving = "name:笔记本".into();
        prefs.anchor = "name:台式机".into();
        prefs.file_target = "name:台式机".into();
        prefs
            .device_names
            .insert("name:台式机".into(), "台式机".into());
        prefs.edge_source = "name:台式机".into();
        prefs.edges.pair(
            ScreenEdge {
                device: String::new(),
                side: Left,
            },
            ScreenEdge {
                device: prefs.edge_source.clone(),
                side: Up,
            },
        );
        prefs.edges.disable(ScreenEdge {
            device: String::new(),
            side: Down,
        });
        prefs.save(&path).unwrap();
        assert!(Preferences::load(&path).unwrap() == prefs);
        let json = fs::read_to_string(&path).unwrap();
        assert!(!json.contains("\"key\"") && !json.contains("\"code\""));
    }

    #[test]
    fn missing_settings_use_defaults_and_invalid_coordinates_are_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{
            "options":{"edge_range":{"start":95,"end":0}},
            "positions":{"a":[1,0],"b":[1,0],"c":[0,0]}
        }"#,
        )
        .unwrap();
        let prefs = Preferences::load(&path).unwrap();
        assert_eq!(prefs.language, Language::System);
        assert!(prefs.close_to_tray);
        assert!(prefs.options == Options::default());
        assert_eq!(prefs.positions.len(), 1);
        assert_eq!(prefs.positions["a"], (1, 0));
        fs::write(&path, "{").unwrap();
        assert!(Preferences::load(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    }

    #[test]
    fn credential_round_trip_rotation_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(Some(&dir.path().join("settings.json")));
        let mut host = Credential::load(&store, Slot::Host);
        let mut receiver = Credential::load(&store, Slot::Receiver);
        assert!(receiver.value.is_empty());
        host.save();
        assert_eq!(Credential::load(&store, Slot::Host).value, host.value);
        receiver.value.clone_from(&host.value);
        receiver.save();
        host.change(Some([42; 32]));
        assert_eq!(store.read(Slot::Host).unwrap(), Some([42; 32]));
        assert_ne!(host.value, receiver.value);
        assert_eq!(
            Credential::load(&store, Slot::Receiver).value,
            receiver.value
        );
        receiver.change(None);
        assert_eq!(store.read(Slot::Receiver).unwrap(), None);
        assert_eq!(store.read(Slot::Host).unwrap(), Some([42; 32]));
    }

    #[test]
    fn bad_input_and_failed_writes_do_not_destroy_the_last_good_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(Some(&dir.path().join("settings.json")));
        let mut receiver = Credential::load(&store, Slot::Receiver);
        receiver.change(Some([7; 32]));
        receiver.value = "123456".into();
        receiver.save();
        assert_eq!(store.read(Slot::Receiver).unwrap(), Some([7; 32]));
        let keys = dir.path().join("keys");
        let backup = dir.path().join("backup");
        fs::rename(&keys, &backup).unwrap();
        fs::write(&keys, b"blocked").unwrap();
        receiver.change(Some([8; 32]));
        assert_eq!(receiver.error, Some(Message::CredentialWrite));
        fs::remove_file(&keys).unwrap();
        fs::rename(backup, keys).unwrap();
        assert_eq!(store.read(Slot::Receiver).unwrap(), Some([7; 32]));
        receiver.save();
        assert_eq!(receiver.error, None);
        assert_eq!(store.read(Slot::Receiver).unwrap(), Some([8; 32]));
    }

    #[test]
    fn unreadable_host_key_requires_explicit_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(Some(&dir.path().join("settings.json")));
        store.write(Slot::Host, &[1; 32]).unwrap();
        let file = dir.path().join("keys/host.key");
        fs::write(&file, b"broken").unwrap();
        let mut host = Credential::load(&store, Slot::Host);
        assert!(parse_key(&host.value).is_some());
        host.save();
        assert_eq!(host.error, Some(Message::CredentialRead));
        assert_eq!(fs::read(&file).unwrap(), b"broken");
        host.change(Some([2; 32]));
        assert_eq!(host.error, None);
        assert_eq!(store.read(Slot::Host).unwrap(), Some([2; 32]));
    }
}
