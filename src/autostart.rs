//! Per-user login items. The registration itself is the switch, so removing it
//! outside the app also disables automatic sharing on the next launch.
use std::{env, io};

const LOGIN_ARG: &str = "--autostart";

pub fn launched_at_login() -> bool {
    env::args_os().skip(1).any(|arg| arg == LOGIN_ARG)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{mem::size_of_val, os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
            System::Registry::*,
        },
    };

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const NAME: PCWSTR = w!("MouseAnywhere");

    fn command() -> io::Result<Vec<u16>> {
        let exe = env::current_exe()?;
        let quote = b'"' as u16;
        let value: Vec<_> = std::iter::once(quote)
            .chain(exe.as_os_str().encode_wide())
            .chain([quote, b' ' as u16])
            .chain(LOGIN_ARG.encode_utf16())
            .chain([0])
            .collect();
        if value.len() > 260 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        Ok(value)
    }

    #[test]
    fn run_command_quotes_only_the_path_and_includes_the_login_argument() {
        let value = command().unwrap();
        assert_eq!(
            String::from_utf16(&value).unwrap(),
            format!(
                "\"{}\" --autostart\0",
                env::current_exe().unwrap().display()
            )
        );
    }

    pub fn enabled() -> io::Result<bool> {
        let expected = command()?;
        let mut buf = [0u16; 260];
        let mut size = size_of_val(&buf) as u32;
        // SAFETY: the strings are nul-terminated and size is the buffer size in bytes.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match result {
            ERROR_SUCCESS => Ok(buf[..size as usize / 2] == expected),
            ERROR_FILE_NOT_FOUND | ERROR_MORE_DATA => Ok(false),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    pub fn set(enabled: bool) -> io::Result<()> {
        let result = if enabled {
            let value = command()?;
            // SAFETY: value remains live during the call, including its trailing nul.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    NAME,
                    REG_SZ,
                    value.as_ptr().cast(),
                    size_of_val(value.as_slice()) as u32,
                )
            }
        } else {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
        };
        match result {
            ERROR_SUCCESS => Ok(()),
            ERROR_FILE_NOT_FOUND if !enabled => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
}
#[cfg(windows)]
pub use windows::{enabled, set};

#[cfg(unix)]
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
fn path() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Library/LaunchAgents/local.mouseanywhere.desktop.plist"))
        .ok_or(io::ErrorKind::NotFound.into())
}

#[cfg(target_os = "linux")]
fn path() -> io::Result<PathBuf> {
    Ok(crate::settings::config_dir()
        .ok_or(io::ErrorKind::NotFound)?
        .join("autostart/MouseAnywhere.desktop"))
}

#[cfg(any(target_os = "macos", test))]
fn plist(exe: &str) -> String {
    let exe = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key><string>local.mouseanywhere.desktop</string>
    <key>ProgramArguments</key><array><string>{exe}</string><string>{LOGIN_ARG}</string></array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>
"#
    )
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry(exe: &str) -> String {
    // Exec argument quoting is decoded after desktop entry string escapes.
    let exe = exe
        .replace('\\', r"\\")
        .replace('"', r#"\""#)
        .replace('$', r"\$")
        .replace('`', r"\`")
        .replace('%', "%%")
        .replace('\\', r"\\");
    format!(
        "[Desktop Entry]\nType=Application\nName=MouseAnywhere\nExec=\"{exe}\" {LOGIN_ARG}\nTerminal=false\n"
    )
}

#[cfg(unix)]
fn entry() -> io::Result<String> {
    let exe = env::current_exe()?;
    let exe = exe
        .to_str()
        .filter(|s| !s.contains(char::is_control))
        .ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(target_os = "macos")]
    let data = plist(exe);
    #[cfg(target_os = "linux")]
    let data = desktop_entry(exe);
    Ok(data)
}

#[cfg(unix)]
pub fn enabled() -> io::Result<bool> {
    match fs::read(path()?) {
        Ok(data) => Ok(data == entry()?.as_bytes()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
pub fn set(enabled: bool) -> io::Result<()> {
    write_entry(&path()?, enabled)
}

#[cfg(unix)]
fn write_entry(path: &Path, enabled: bool) -> io::Result<()> {
    if !enabled {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    let data = entry()?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data.as_bytes())?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_items_keep_the_executable_as_a_single_argument() {
        let xml = plist("/Apps/工作 & <test>/MouseAnywhere");
        assert!(xml.contains(
            "<array><string>/Apps/工作 &amp; &lt;test&gt;/MouseAnywhere</string><string>--autostart</string></array>"
        ));
        let desktop = desktop_entry(r#"/Apps/工作 %u "$x"\test"#);
        assert!(desktop.contains(r#"Exec="/Apps/工作 %%u \\"\\$x\\"\\\\test" --autostart"#));
    }

    #[cfg(unix)]
    #[test]
    fn login_item_can_be_updated_and_removed_in_a_temporary_profile() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("startup/app");
        write_entry(&path, false).unwrap();
        write_entry(&path, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), entry().unwrap());
        fs::write(&path, "old location").unwrap();
        write_entry(&path, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), entry().unwrap());
        #[cfg(target_os = "macos")]
        assert!(std::process::Command::new("/usr/bin/plutil")
            .args(["-lint", "-s"])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        write_entry(&path, false).unwrap();
        assert!(!path.exists());
        write_entry(&path, false).unwrap();
    }
}
