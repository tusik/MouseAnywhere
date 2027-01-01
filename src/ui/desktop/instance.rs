//! A manual launch should show the running session, not bind the host port twice.
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
};

pub(super) struct Instance {
    _lock: File,
    show: PathBuf,
}

impl Instance {
    pub(super) fn acquire(dir: &Path, login: bool) -> io::Result<Option<Self>> {
        fs::create_dir_all(dir)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("app.lock"))?;
        let show = dir.join("show-window");
        match lock.try_lock() {
            Ok(()) => {
                // Discard any request left by a previous process.
                let instance = Self { _lock: lock, show };
                instance.take_request();
                Ok(Some(instance))
            }
            Err(TryLockError::WouldBlock) => {
                if !login {
                    match File::create_new(show) {
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                        other => {
                            other?;
                        }
                    }
                }
                Ok(None)
            }
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    pub(super) fn take_request(&self) -> bool {
        self.show.exists() && fs::remove_file(&self.show).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_launch_reopens_the_background_instance_once() {
        let root = tempfile::tempdir().unwrap();
        let launch = |login| Instance::acquire(root.path(), login).unwrap();
        let background = launch(true).unwrap();
        assert!(launch(true).is_none());
        assert!(!background.take_request());
        assert!(launch(false).is_none());
        assert!(background.take_request());
        assert!(!background.take_request());
        drop(background);
        assert!(launch(false).is_some());
    }
}
