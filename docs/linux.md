# Linux 桌面使用说明

在桌面终端运行 `echo "$XDG_SESSION_TYPE"` 查看当前会话。MouseAnywhere 自动选择 **X11（Xorg）** 或 **Wayland**。两种桌面都可以与 Windows、macOS 或其他 Linux 电脑配对。

## 在 Wayland 桌面上使用

请从桌面以普通用户身份运行应用。启动共享或连接时，系统会弹出授权窗口，请允许键盘和鼠标访问。每次连接都会重新请求权限，无需以 root 运行或手动开放输入设备。

- **主控机**需要桌面实现 [InputCapture](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.InputCapture.html) 和 EIS。开启「屏幕边缘切换」，连接接收机后把鼠标移到对应外边缘。在本机时 F8、F9 仍由桌面处理。穿屏后可用 F8、F9 切换，按 F10 回到本机。
- **接收机**需要 [RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html) 和支持绝对定位的 EIS 设备。应用只请求键鼠控制权限，不采集屏幕内容。是否自动亮屏取决于桌面电源管理。
- **停止共享**会结束授权会话。撤销权限、显示器布局变化或输入设备断开后，请重新连接。若没有弹窗，请检查桌面是否已提供 `xdg-desktop-portal` 和匹配的桌面后端。不支持所需接口时可注销并选择 Xorg 会话。
- 剪贴板继续使用 X11 接口。Wayland 下需要 XWayland 和桌面剪贴板桥接，纯 Wayland 环境仍能使用键鼠共享。

## 启动

先运行 `uname -m` 查看架构。在 [Releases](https://github.com/tusik/MouseAnywhere/releases) 中，`x86_64` 选择 `MouseAnywhere-Linux-x86_64.tar.gz`，`aarch64` 选择 `MouseAnywhere-Linux-aarch64.tar.gz`。旧版本可能只提供 x86_64 包。在下载目录打开终端，以当前桌面用户的身份运行以下命令。

```sh
tar -xzf "MouseAnywhere-Linux-$(uname -m).tar.gz"
./mouse-anywhere
```

两个架构的发布包都在对应架构的 Ubuntu 24.04 上构建。若缺少运行库或中文字体，可在 Ubuntu 上安装以下依赖。

```sh
sudo apt install libx11-6 libxcursor1 libxi6 libxrandr2 libxkbcommon-x11-0 libgl1 libgl1-mesa-dri fonts-noto-cjk
```

从源码构建时，另需安装稳定版 Rust、`build-essential` 和 `pkg-config`，然后在仓库根目录运行 `cargo build --release --locked`，启动 `./target/release/mouse-anywhere`。

## 连接和检查

1. 在连接键鼠的电脑上启动主控，在另一台电脑上选择接收。可按[快速开始](../README.md#连接两台电脑)配对。关闭局域网发现时，也可输入主控 IP 请求验证或使用密钥。
2. 按实际位置排列屏幕。先测试移到边缘穿屏，再按 **F10** 返回主控。桌面快捷键可能占用 F8 或 F9，穿屏功能仍可使用。Linux 与 Windows 使用相同的 Ctrl 快捷键，控制 Mac 时默认将 Ctrl 映射到 Command，Super 映射到 Control。
3. 在两端按需开启剪贴板同步。Linux 监听复制到剪贴板的内容，鼠标选中文字不会触发同步。文件同步依赖文件管理器提供标准的 `text/uri-list` 格式。
4. X11 和 Wayland 桌面都可以使用系统托盘。桌面需要支持 StatusNotifierItem，且「设置 → 通用 → 关闭窗口后在后台运行」已打开。关闭窗口后连接会保留，点击托盘图标或选择「显示窗口」可以重新打开窗口。也可以直接在托盘菜单中停止共享、断开连接或退出。
5. 如果桌面没有可用托盘，关闭窗口会退出应用。如果托盘服务在后台运行期间消失，主窗口会自动重新打开。Wayland 下窗口的位置和焦点由桌面决定。

X11 接收端需要 XTEST，剪贴板监听需要 XFIXES。穿屏时应用会请求亮屏，电脑必须保持唤醒和连接。每台电脑按一个逻辑桌面计算穿屏边缘，调整分辨率或键盘布局后请重新启动共享。特殊键、非美式键盘和不同桌面环境仍需实机验证。

设置保存在 `$XDG_CONFIG_HOME/MouseAnywhere/settings.json`，默认路径为 `~/.config/MouseAnywhere/settings.json`。请勿分享配置目录中的配对数据和密钥文件。

## 在隔离桌面验证

安装 `xvfb` 和 `xauth` 后运行以下命令。Xvfb 命令会在虚拟显示器上移动鼠标、模拟按键并写入剪贴板，请保留 `xvfb-run`。

```sh
cargo test --locked
XDG_SESSION_TYPE=x11 xvfb-run -a cargo test --locked platform:: -- --ignored --test-threads=1 --skip private_bus
XDG_SESSION_TYPE=x11 xvfb-run -a dbus-run-session -- env MOUSEANYWHERE_PRIVATE_TEST_BUS=1 XDG_CONFIG_HOME="$(mktemp -d)" cargo test --locked private_bus_tray_lifecycle -- --ignored
for role in host receiver; do
    dbus-run-session -- env MOUSEANYWHERE_PRIVATE_TEST_BUS=1 cargo test --locked "private_bus_$role" -- --ignored
done
```

Linux 构建流程还在无 XWayland 的 Weston 会话中运行同一套托盘测试，检查窗口反复关闭和恢复、隐藏时停止和退出。主控与接收的授权测试使用隔离的模拟门户和 EI 连接，真实桌面的授权弹窗和设备支持需要在目标机器上确认。
