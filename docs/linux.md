# Linux 桌面试用

首版面向 **X11（Xorg）**。在桌面终端运行 `echo "$XDG_SESSION_TYPE"` 查看当前会话。如果结果是 `wayland`，请先保存工作，注销并在登录界面选择 Xorg 会话。Wayland 下可以打开界面，启动主控或接收时会提示切换会话。仅设置 `DISPLAY` 或使用 XWayland 无法控制整个桌面。

## 启动

在 Ubuntu 24.04 x86_64 上使用稳定版 Rust，在仓库根目录运行以下命令。安装系统依赖后，以当前桌面用户的身份运行应用。

```sh
sudo apt install build-essential pkg-config libx11-6 libxcursor1 libxi6 libxrandr2 libxkbcommon-x11-0 libgl1 libgl1-mesa-dri fonts-noto-cjk
cargo build --release --locked
./target/release/mouse-anywhere
```

也可以在 GitHub Actions 的 **Linux X11** 成功构建中下载 `MouseAnywhere-Linux-x86_64`，解开 ZIP 后用 `tar -xzf MouseAnywhere-Linux-x86_64.tar.gz` 解包，再运行 `./mouse-anywhere`。

## 连接和检查

1. 在连接键鼠的电脑上启动主控，在另一台电脑上选择接收。可按[快速开始](../README.md#连接两台电脑)配对。关闭局域网发现时，也可输入主控 IP 请求验证或使用密钥。
2. 按实际位置排列屏幕。先测试移到边缘穿屏，再按 **F10** 返回主控。桌面快捷键可能占用 F8 或 F9，穿屏功能仍可使用。Linux 与 Windows 使用相同的 Ctrl 快捷键，控制 Mac 时默认将 Ctrl 映射到 Command，Super 映射到 Control。
3. 在两端按需开启剪贴板同步。Linux 监听复制到剪贴板的内容，鼠标选中文字不会触发同步。文件同步依赖文件管理器提供标准的 `text/uri-list` 格式。
4. 支持 StatusNotifierItem 的桌面可以关闭窗口后从托盘恢复。没有可用托盘时，关闭窗口将退出应用。

接收端需要 XTEST，剪贴板监听需要 XFIXES。穿屏时应用会请求亮屏，电脑必须保持唤醒和连接。当前将一个 X11 根窗口视为一块屏幕，调整分辨率或键盘布局后请重新启动共享。特殊键、非美式键盘和不同桌面环境仍需实机验证。

设置保存在 `$XDG_CONFIG_HOME/MouseAnywhere/settings.json`，默认路径为 `~/.config/MouseAnywhere/settings.json`。请勿分享配置目录中的配对数据和密钥文件。

## 在隔离桌面验证

安装 `xvfb` 和 `xauth` 后运行以下命令。第二条命令会在虚拟显示器上移动鼠标、模拟按键并写入剪贴板，请保留 `xvfb-run`。

```sh
cargo test --locked
XDG_SESSION_TYPE=x11 xvfb-run -a cargo test --locked platform:: -- --ignored --test-threads=1
```
