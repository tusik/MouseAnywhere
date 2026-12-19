//! Pairing secrets live apart from the JSON preferences, one file per grant.
use crate::wire::{DeviceId, Key};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Default)]
pub struct KeyStore(Option<PathBuf>);

#[derive(Clone, Copy)]
pub enum Slot {
    Host,
    Receiver,
    Pair(DeviceId, DeviceId),
}

impl KeyStore {
    pub fn new(settings: Option<&Path>) -> Self {
        Self(settings.and_then(Path::parent).map(|p| p.join("keys")))
    }

    fn path(&self, slot: Slot) -> io::Result<PathBuf> {
        let dir = self.0.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        match dir.symlink_metadata() {
            Ok(m) if !m.is_dir() => return Err(io::ErrorKind::InvalidInput.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let name = match slot {
            Slot::Host => "host.key".into(),
            Slot::Receiver => "receiver.key".into(),
            Slot::Pair(device, ticket) => {
                format!("pair-{}-{}.key", hex::encode(device), hex::encode(ticket))
            }
        };
        Ok(dir.join(name))
    }

    pub fn read(&self, slot: Slot) -> io::Result<Option<Key>> {
        let path = self.path(slot)?;
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || m.len() > 16384 => {
                return Err(io::ErrorKind::InvalidData.into())
            }
            Ok(_) => {}
        }
        let bytes = fs::read(path)?;
        #[cfg(windows)]
        let bytes = dpapi(bytes, false)?;
        let key = bytes.try_into().map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Some(key))
    }

    pub fn write(&self, slot: Slot, key: &Key) -> io::Result<()> {
        let path = self.path(slot)?;
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
        if !dir.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        // Create the private file in the same directory so replacement is atomic.
        let mut file = NamedTempFile::new_in(dir)?;
        #[cfg(windows)]
        file.write_all(&dpapi(key.to_vec(), true)?)?;
        #[cfg(unix)]
        file.write_all(key)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn remove(&self, slot: Slot) -> io::Result<()> {
        match fs::remove_file(self.path(slot)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

// Use current-user data protection, without a credential-manager entry or UI.
#[cfg(windows)]
fn dpapi(mut bytes: Vec<u8>, protect: bool) -> io::Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes
            .len()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidData)?,
        pbData: bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: input owns the buffer for the entire call. On success DPAPI
    // returns an allocated blob; copy it before releasing it with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_isolated_by_device_and_ticket() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(Some(&dir.path().join("settings.json")));
        let slots = [
            Slot::Host,
            Slot::Receiver,
            Slot::Pair([1; 16], [2; 16]),
            Slot::Pair([1; 16], [3; 16]),
            Slot::Pair([2; 16], [2; 16]),
        ];
        for (i, slot) in slots.into_iter().enumerate() {
            store.write(slot, &[i as u8; 32]).unwrap();
        }
        for (i, slot) in slots.into_iter().enumerate() {
            let key = [i as u8; 32];
            assert_eq!(store.read(slot).unwrap(), Some(key));
            #[cfg(windows)]
            assert_ne!(fs::read(store.path(slot).unwrap()).unwrap(), key);
            store.remove(slot).unwrap();
            store.remove(slot).unwrap();
            assert_eq!(store.read(slot).unwrap(), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_permissions_and_no_symlink_traversal() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(Some(&dir.path().join("settings.json")));
        store.write(Slot::Host, &[3; 32]).unwrap();
        let path = store.path(Slot::Host).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let keys = path.parent().unwrap();
        assert_eq!(keys.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        let real = dir.path().join("original");
        fs::rename(keys, &real).unwrap();
        symlink(&real, keys).unwrap();
        assert!(store.read(Slot::Host).is_err());
        assert!(store.write(Slot::Host, &[4; 32]).is_err());
        assert!(store.remove(Slot::Host).is_err());
        assert_eq!(fs::read(real.join("host.key")).unwrap(), [3; 32]);
    }
}
