use crate::{
    i18n::{Language, Message},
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

// Only non-secret preferences belong here. Pairing keys use the OS credential store.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub device: DeviceId,
    pub discoverable: bool,
    pub pairs: Vec<crate::wire::pairing::Record>,
    pub language: Language,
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
                } else {
                    "Mac".into()
                }
            });
        Self {
            device: rand::random(),
            discoverable: true,
            pairs: Vec::new(),
            language: Language::System,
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
    entry: Option<keyring::Entry>,
    pub value: String,
    saved: String,
    pub error: Option<Message>,
}

impl Credential {
    pub fn load(controller: bool) -> Self {
        let account = if controller { "controller" } else { "receiver" };
        Self::read(
            keyring::Entry::new("local.mouseanywhere.desktop", account),
            controller,
        )
    }

    fn read(entry: keyring::Result<keyring::Entry>, controller: bool) -> Self {
        let mut error = None;
        let mut entry = entry.ok();
        let saved = match entry.as_ref().map(|e| e.get_password()) {
            Some(Ok(key)) if parse_key(&key).is_some() => key.trim().to_owned(),
            Some(Err(keyring::Error::NoEntry)) => String::new(),
            _ => {
                // Do not replace an existing key if the keychain was locked or inaccessible.
                error = Some(Message::CredentialRead);
                entry = None;
                String::new()
            }
        };
        let value = if saved.is_empty() && controller {
            hex::encode(rand::random::<Key>())
        } else {
            saved.clone()
        };
        Self {
            entry,
            saved,
            value,
            error,
        }
    }

    pub fn save(&mut self) {
        let Some(entry) = &self.entry else { return };
        let key = self.value.trim();
        if key == self.saved || self.error.is_some() {
            return;
        }
        let result = if key.is_empty() {
            entry.delete_credential()
        } else if parse_key(key).is_some() {
            entry.set_password(key)
        } else {
            return;
        };
        if result.is_ok() || (key.is_empty() && matches!(result, Err(keyring::Error::NoEntry))) {
            self.saved = key.to_owned();
        } else {
            self.error = Some(Message::CredentialWrite);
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
        assert!(prefs.options == Options::default());
        assert_eq!(prefs.positions.len(), 1);
        assert_eq!(prefs.positions["a"], (1, 0));
        fs::write(&path, "{").unwrap();
        assert!(Preferences::load(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    }

    #[test]
    fn credential_round_trip_rotation_and_removal() {
        let entry =
            keyring::Entry::new_with_credential(Box::<keyring::mock::MockCredential>::default());
        let mut key = Credential::read(Ok(entry), true);
        assert!(parse_key(&key.value).is_some());
        key.save();
        let original = key.value;
        let mut key = Credential::read(Ok(key.entry.unwrap()), true);
        assert_eq!(key.value, original);
        key.value = hex::encode([42u8; 32]);
        key.save();
        let mut key = Credential::read(Ok(key.entry.unwrap()), false);
        assert_eq!(key.value, hex::encode([42u8; 32]));
        key.value.clear();
        key.save();
        assert!(Credential::read(Ok(key.entry.unwrap()), false)
            .value
            .is_empty());
    }
}
