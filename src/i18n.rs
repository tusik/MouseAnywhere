use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    Chinese,
    English,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    Zh,
    En,
}

impl Language {
    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::System => locale.text("跟随系统", "System default"),
            Self::Chinese => "简体中文",
            Self::English => "English",
        }
    }

    pub fn resolve(self) -> Locale {
        match self {
            Self::System => system_locale(),
            Self::Chinese => Locale::Zh,
            Self::English => Locale::En,
        }
    }
}

impl Locale {
    pub fn text<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }
}

#[cfg(target_os = "macos")]
fn system_locale() -> Locale {
    use objc2_foundation::NSLocale;
    objc2::rc::autoreleasepool(|_| {
        NSLocale::preferredLanguages()
            .firstObject()
            .map_or(Locale::En, |tag| locale_from_tag(&tag.to_string()))
    })
}

#[cfg(target_os = "linux")]
fn system_locale() -> Locale {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|s| !s.is_empty())
        .map_or(Locale::En, |s| locale_from_tag(&s))
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn locale_from_tag(tag: &str) -> Locale {
    if tag
        .split(['-', '_', '.', '@'])
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("zh"))
    {
        Locale::Zh
    } else {
        Locale::En
    }
}

#[cfg(windows)]
fn system_locale() -> Locale {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    // The low ten bits of a LANGID hold the primary language (LANG_CHINESE).
    let id = unsafe { GetUserDefaultUILanguage() };
    if id & 0x03ff == 0x04 {
        Locale::Zh
    } else {
        Locale::En
    }
}

// Keep session state language-neutral so existing messages can be redrawn
// immediately when the user changes languages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Message {
    #[default]
    Empty,
    NameRequired,
    InvalidKey,
    HostRequired,
    KeyRequired,
    CredentialRead,
    CredentialWrite,
    Starting,
    ConnectFailed,
    PairFailed,
    PairCancelled,
    ResumeFailed,
    MultiPeer,
    EnableFiles,
    FilesReady,
    Waiting,
    Connecting,
    ReceivingInput,
    ConnectedToHost,
    Disconnected,
    InvalidFile,
    ReadFailed,
    FileExists,
    InvalidFolder,
    Declined,
    PeerDeclined,
    ReceiveFailed,
    PeerSaveFailed,
    FileCount,
    DuplicateName,
    TooLarge,
    TooMany,
    LocalOnly,
    #[cfg(windows)]
    NetworkFile,
    InvalidName,
    RegularOnly,
    ClipboardRead,
    SizeFailed,
    CacheFailed,
    TempFileFailed,
    AwaitClipboard,
    CopyFailed,
    ClipboardWrite,
    PasteReady,
    CopyInterrupted,
    PeerPasteReady,
    CopyRejected,
    #[cfg(windows)]
    WindowsAccess,
    #[cfg(target_os = "linux")]
    WaylandPrompt,
    #[cfg(target_os = "linux")]
    WaylandDenied,
    #[cfg(target_os = "linux")]
    WaylandUnavailable(bool),
    #[cfg(target_os = "linux")]
    WaylandClosed,
    #[cfg(target_os = "linux")]
    X11Access,
    #[cfg(target_os = "linux")]
    XTestUnavailable,
    #[cfg(target_os = "macos")]
    MacAccess,
    #[cfg(target_os = "macos")]
    MacControl,
    #[cfg(target_os = "macos")]
    MacMonitor,
    #[cfg(target_os = "macos")]
    MacLocked,
    #[cfg(target_os = "macos")]
    MacListener,
    Connected(usize),
    ClipboardReceiving(u64),
    ClipboardSending(u64),
    WaitingForSave(String),
    Sending(String),
    WaitingForPeer(String),
    Receiving(String),
    Saved(String),
    Sent(String),
    ListenFailed(u16, String),
    SettingsUnavailable,
    SettingsRead(String),
    SettingsWrite(String),
}

impl Message {
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub fn render(&self, lang: Locale) -> String {
        let text = match self {
            Self::Empty => "",
            Self::NameRequired => lang.text("请输入电脑名称", "Enter a computer name."),
            Self::InvalidKey => lang.text("本机密钥无效", "The local pairing key is invalid."),
            Self::HostRequired => {
                lang.text("请输入主控机 IPv4 地址", "Enter the host’s IPv4 address.")
            }
            Self::KeyRequired => lang.text(
                "请粘贴主控机「手动配对」里的 64 位密钥",
                "Paste the 64-character key from Manual pairing on the host.",
            ),
            Self::CredentialRead => lang.text(
                "本地密钥无法读取。请更换主控机密钥或重新粘贴收到的密钥。",
                "Cannot read the local key. Generate a new host key or paste the host’s key again.",
            ),
            Self::CredentialWrite => lang.text(
                "密钥更改尚未保存，请检查本地 keys 目录的写入权限。",
                "Key changes are not saved. Check write access to the local keys folder.",
            ),
            Self::Starting => lang.text("正在启动…", "Starting…"),
            Self::ConnectFailed => lang.text(
                "连接失败，请检查地址、局域网及防火墙",
                "Can’t connect. Check the address, local network and firewall.",
            ),
            Self::PairCancelled => lang.text(
                "配对未完成，请确认对方允许新设备加入后重试。",
                "Pairing didn’t finish. Check that the host allows pairing and try again.",
            ),
            Self::ResumeFailed => lang.text(
                "无法验证已配对设备，请在两端移除设备后重新配对。",
                "Couldn’t verify this device. Remove it on both computers and pair again.",
            ),
            Self::PairFailed => lang.text(
                "配对失败，请确认密钥和软件版本",
                "Pairing failed. Check the key and app version on both computers.",
            ),
            Self::MultiPeer => lang.text(
                "多台接收机在线，文件剪贴板已暂停",
                "File clipboard paused while multiple computers are connected.",
            ),
            Self::EnableFiles => lang.text(
                "请在对端更新程序并开启文件剪贴板",
                "Update the app and enable file clipboard on the other computer.",
            ),
            Self::FilesReady => lang.text(
                "已连接，可复制普通文件",
                "Connected. You can now copy files.",
            ),
            Self::Waiting => lang.text("等待其他电脑加入", "Waiting for other computers"),
            Self::Connecting => lang.text("正在连接主控机…", "Connecting to host…"),
            Self::ReceivingInput => {
                lang.text("正在接收键鼠输入", "Receiving keyboard and mouse input")
            }
            Self::ConnectedToHost => lang.text("已连接主控机", "Connected to host"),
            Self::Disconnected => lang.text("连接已断开", "Connection lost"),
            Self::InvalidFile => lang.text(
                "请选择文件名有效的普通文件",
                "Choose a regular file with a valid name.",
            ),
            Self::ReadFailed => lang.text("无法读取文件", "Can’t read this file."),
            Self::FileExists => lang.text(
                "文件已存在，请换一个文件名",
                "A file with this name already exists. Choose another name.",
            ),
            Self::InvalidFolder => lang.text(
                "无法写入此目录，请重新选择",
                "Can’t write to this folder. Choose another folder.",
            ),
            Self::Declined => lang.text("已拒绝文件", "File declined"),
            Self::PeerDeclined => lang.text("对方已拒绝", "The other computer declined the file."),
            Self::ReceiveFailed => lang.text(
                "接收失败，未保存文件",
                "Transfer failed. The file wasn’t saved.",
            ),
            Self::PeerSaveFailed => lang.text(
                "对方未能保存文件",
                "The other computer couldn’t save the file.",
            ),
            Self::FileCount => lang.text(
                "一次可复制 1 到 64 个普通文件",
                "Copy 1 to 64 regular files at a time.",
            ),
            Self::DuplicateName => lang.text(
                "文件名重复或不兼容，请重命名后再复制",
                "Duplicate or unsupported file names. Rename the files and copy again.",
            ),
            Self::TooLarge => lang.text(
                "文件总大小超过 512 MiB，请使用文件传输",
                "Files exceed 512 MiB. Use File transfer instead.",
            ),
            Self::TooMany => lang.text("一次最多复制 64 个文件", "Copy up to 64 files at a time."),
            Self::LocalOnly => lang.text("仅支持本机文件", "Only local files are supported."),
            #[cfg(windows)]
            Self::NetworkFile => lang.text(
                "请先将网络文件保存到本机",
                "Save network files locally first.",
            ),
            Self::InvalidName => lang.text("无法识别文件名", "Unrecognized file name."),
            Self::RegularOnly => lang.text(
                "只支持普通文件，文件夹请先压缩",
                "Only regular files are supported. Zip folders first.",
            ),
            Self::ClipboardRead => lang.text("无法读取复制的文件", "Can’t read the copied file."),
            Self::SizeFailed => lang.text("无法读取文件大小", "Can’t read the file size."),
            Self::CacheFailed => {
                lang.text("无法创建剪贴板缓存", "Can’t create the clipboard cache.")
            }
            Self::TempFileFailed => lang.text(
                "无法创建临时文件，请检查文件名",
                "Can’t create a temporary file. Check the file name.",
            ),
            Self::AwaitClipboard => lang.text(
                "等待对端写入剪贴板",
                "Waiting for the other computer’s clipboard",
            ),
            Self::CopyFailed => lang.text(
                "读取失败，请重新复制文件",
                "Read failed. Copy the files again.",
            ),
            Self::ClipboardWrite => lang.text(
                "文件剪贴板写入失败",
                "Couldn’t write files to the clipboard.",
            ),
            Self::PasteReady => lang.text("文件已就绪，可以粘贴", "Files are ready to paste."),
            Self::CopyInterrupted => lang.text(
                "同步中断或剪贴板已变化，请重新复制",
                "Sync interrupted or clipboard changed. Copy again.",
            ),
            Self::PeerPasteReady => lang.text(
                "对方已可粘贴文件",
                "Files are ready to paste on the other computer.",
            ),
            Self::CopyRejected => lang.text(
                "对端未接收，请重新复制文件",
                "Files weren’t received. Copy them again.",
            ),
            #[cfg(target_os = "linux")]
            Self::WaylandPrompt => lang.text("请在系统弹窗中允许键盘和鼠标访问", "Allow keyboard and pointer access in the desktop prompt"),
            #[cfg(target_os="linux")]
            Self::WaylandDenied => lang.text("未获键鼠授权，请重新启动会话并允许访问。","Keyboard or pointer access denied. Restart sharing to grant access."),
            #[cfg(target_os="linux")]
            Self::WaylandUnavailable(true) => lang.text("Wayland 主控需要 InputCapture 和 EIS，请检查桌面门户或改用 X11。","Wayland hosting needs InputCapture and EIS. Check your desktop portal or use X11."),
            #[cfg(target_os="linux")]
            Self::WaylandUnavailable(false) => lang.text("Wayland 接收需要 RemoteDesktop 和 EIS 绝对定位，请检查桌面门户或改用 X11。","Wayland needs RemoteDesktop and EIS absolute input. Check your desktop portal or use X11."),
            #[cfg(target_os="linux")]
            Self::WaylandClosed => lang.text("Wayland 键鼠会话已关闭或屏幕发生变化，请重新连接。","Wayland input ended or displays changed. Reconnect to continue."),
            #[cfg(target_os = "linux")]
            Self::X11Access => lang.text(
                "无法访问 X11 键鼠，请在本机 X11 桌面中重试。",
                "Cannot access X11 input. Try again from the local X11 desktop.",
            ),
            #[cfg(target_os = "linux")]
            Self::XTestUnavailable => lang.text(
                "接收键鼠需要 X11 服务器支持 XTEST 扩展。",
                "Receiving input requires the XTEST extension on your X11 server.",
            ),
            #[cfg(windows)]
            Self::WindowsAccess => lang.text(
                "无法监听键鼠，请检查 Windows 权限",
                "Can’t monitor input. Check Windows permissions.",
            ),
            #[cfg(target_os = "macos")]
            Self::MacAccess => lang.text(
                "请在「设置权限」中开启键鼠控制，再连接主控机。",
                "Open “Set up permissions” and allow input control before connecting.",
            ),
            #[cfg(target_os = "macos")]
            Self::MacControl => lang.text(
                "请在「设置权限」中开启键鼠控制，再开始共享。",
                "Open “Set up permissions” and allow input control before sharing.",
            ),
            #[cfg(target_os = "macos")]
            Self::MacMonitor => lang.text(
                "请在「设置权限」中开启输入监控，再开始共享。",
                "Open “Set up permissions” and allow Input Monitoring before sharing.",
            ),
            #[cfg(target_os = "macos")]
            Self::MacLocked => lang.text(
                "无法创建键鼠监听。系统权限预检已通过，请在已登录且未锁屏的桌面重试。",
                "Permissions granted. Sign in, unlock the screen and try again.",
            ),
            #[cfg(target_os = "macos")]
            Self::MacListener => lang.text("无法创建输入监听", "Couldn’t start input monitoring."),
            Self::Connected(n) => {
                return match lang {
                    Locale::Zh => format!("已连接 {n} 台电脑"),
                    Locale::En if *n == 1 => "1 computer connected".into(),
                    Locale::En => format!("{n} computers connected"),
                }
            }
            Self::ClipboardReceiving(p) => {
                return format!(
                    "{} · {p}%",
                    lang.text("文件剪贴板正在接收", "Receiving clipboard files")
                );
            }
            Self::ClipboardSending(p) => {
                return format!(
                    "{} · {p}%",
                    lang.text("文件剪贴板正在发送", "Sending clipboard files")
                );
            }
            Self::WaitingForSave(name) => {
                return format!("{} · {name}", lang.text("等待保存", "Waiting for save"));
            }
            Self::Sending(name) => {
                return format!("{} · {name}", lang.text("正在发送", "Sending"));
            }
            Self::WaitingForPeer(name) => {
                return format!(
                    "{} · {name}",
                    lang.text("等待对方接收", "Waiting for acceptance")
                );
            }
            Self::Receiving(name) => {
                return format!("{} · {name}", lang.text("正在接收", "Receiving"));
            }
            Self::Saved(name) => {
                return format!("{} · {name}", lang.text("已保存", "Saved"));
            }
            Self::Sent(name) => {
                return format!("{} · {name}", lang.text("发送完成", "Sent"));
            }
            Self::ListenFailed(port, e) => {
                return format!(
                    "{} {port} · {e}",
                    lang.text("无法监听端口", "Can’t listen on port")
                );
            }
            Self::SettingsUnavailable => lang.text(
                "找不到用户配置目录，本次使用默认设置。",
                "Settings folder unavailable. Using defaults for this session.",
            ),
            Self::SettingsRead(e) => {
                return format!(
                    "{} {e}",
                    lang.text(
                        "无法读取设置，本次使用默认值并保留原文件。",
                        "Couldn’t load settings. Using defaults and keeping the original file.",
                    )
                )
            }
            Self::SettingsWrite(e) => {
                return format!(
                    "{} {e}",
                    lang.text("设置未保存。", "Couldn’t save settings.")
                )
            }
        };
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_variants_use_simplified_chinese_and_other_languages_use_english() {
        for tag in ["zh", "zh-Hans-CN", "zh-Hant-TW", "ZH_HK"] {
            assert_eq!(locale_from_tag(tag), Locale::Zh);
        }
        for tag in ["en", "en-US", "de-DE", "", "zhx"] {
            assert_eq!(locale_from_tag(tag), Locale::En);
        }
    }

    #[test]
    fn existing_messages_follow_language_changes_without_translating_file_names() {
        let status = Message::Sending("工作.doc".into());
        assert_eq!(
            status.render(Language::Chinese.resolve()),
            "正在发送 · 工作.doc"
        );
        assert_eq!(
            status.render(Language::English.resolve()),
            "Sending · 工作.doc"
        );
        assert_eq!(
            Message::Connected(1).render(Locale::En),
            "1 computer connected"
        );
        assert_eq!(
            Message::Connected(2).render(Locale::En),
            "2 computers connected"
        );
    }
}
