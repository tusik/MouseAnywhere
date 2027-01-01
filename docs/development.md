# MouseAnywhere 开发指南

[返回首页](../README.md) · [从源码构建](#从源码构建) · [参与贡献](#参与贡献) · [代码导览](#代码导览) · [双机测试清单](#双机测试清单)

## 从源码构建

安装 [Rust stable](https://rustup.rs/) 和 Git。Rust 依赖全部来自 crates.io，首次构建会按 `Cargo.lock` 下载。Windows 还需要 MSVC C++ 工具链和 Windows SDK，macOS 打包需要 Xcode Command Line Tools 和带有 `venv` 的 Python 3。

```sh
git clone https://github.com/tusik/MouseAnywhere.git
cd MouseAnywhere
cargo build --release --locked
```

开发时可用 `cargo run --release --locked` 直接启动。Windows 可执行文件位于 `target/release/mouse-anywhere.exe`。在 macOS 上，建议使用打包脚本生成适用于本机架构的应用，方便从访达启动和管理授权。

```sh
sh scripts/package-macos.sh
```

首次打包时，脚本在 `target/dmg-tools/` 创建独立的 Python 虚拟环境并安装 `dmgbuild`。构建产物为 `target/release/MouseAnywhere.app` 和 `target/release/MouseAnywhere-macOS.dmg`。脚本使用 AppKit 生成应用图标和中英文安装背景，将版本号写入背景，再生成并校验只读压缩镜像。无需授权自动控制访达。

本地验收时，打开 DMG，将左侧的 MouseAnywhere 拖到右侧的「应用程序」文件夹。复制完成后推出镜像，从「应用程序」启动。升级前请先退出旧版。

Linux x86_64 和 ARM64 的构建依赖和桌面测试步骤见 [Linux 桌面使用说明](linux.md)。

### 自动构建与发布包

[桌面工作流](../.github/workflows/build.yml) 在推送、拉取请求和手动触发时运行。六个目标分别编译并运行测试。[Linux 工作流](../.github/workflows/linux.yml) 在两个架构上都验证 X11 和 Wayland。

| 系统 | 架构 | Release 附件 |
| --- | --- | --- |
| Windows | x64 | `mouse-anywhere.exe` |
| Windows | ARM64 | `mouse-anywhere-arm64.exe` |
| macOS | Apple Silicon 和 Intel | `MouseAnywhere-macOS.dmg` |
| Linux | x86_64 | `MouseAnywhere-Linux-x86_64.tar.gz` |
| Linux | ARM64 | `MouseAnywhere-Linux-aarch64.tar.gz` |

macOS 的两个构建任务分别上传单架构程序，打包任务用 `lipo` 合并后签名。挂载 DMG 后，脚本会再次检查两种架构、执行权限和签名。要在 Mac 上本地构建同样的通用包，运行以下命令。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin
cargo build --release --locked --target x86_64-apple-darwin
sh scripts/package-macos.sh --universal \
  target/aarch64-apple-darwin/release/mouse-anywhere \
  target/x86_64-apple-darwin/release/mouse-anywhere
```

### 更新版本

只需修改 [Cargo.toml](../Cargo.toml) 中 `[package]` 下的 `version`，不加 `v` 前缀。稳定版用三段数字，例如 `0.2.0`。首个 Beta 写作 `0.2.0-beta`，窗口、应用顶部和 GitHub 标签显示 `v0.2.0.beta`。macOS 短版本号为 `0.2.0`，构建号为 `0.2.0b1`。后续可用 `0.2.0-beta.2` 发布第二个 Beta。

macOS 打包脚本和 GitHub Actions 会在构建前同步项目在 `Cargo.lock` 中的版本。若在本地直接运行带 `--locked` 的命令，改版后先执行一次 `cargo update -p mouse-anywhere`，将自动更新的 `Cargo.lock` 一并提交。

推送到 `master` 后，Windows、macOS 和 Linux 均通过测试并完成打包时，GitHub 会创建 Release。预发布版会标为 Pre-release，稳定版下载链接保持不变。已发布的同名版本不会被覆盖。

### macOS 开发签名

脚本默认使用临时签名，重新构建后可能需要重新授权，详见 [Apple 对临时签名身份的说明](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)。如果本机有 Apple 开发签名证书，可指定固定的签名身份。脚本不会自动选择证书或提交公证。

```sh
security find-identity -v -p codesigning
MOUSEANYWHERE_SIGN_IDENTITY="替换为上述输出中开发证书的 SHA-1 值" sh scripts/package-macos.sh
```

## 参与贡献

欢迎通过 [Issues](https://github.com/tusik/MouseAnywhere/issues) 反馈问题，也欢迎提交 Pull Request。报告问题时，请注明哪台电脑是主控机、两端的系统和应用版本、复现步骤及实际结果。请先遮盖截图中的配对密钥、地址和剪贴板内容。

提交代码前，可在 Windows 或 macOS 上运行与 [GitHub Actions](../.github/workflows/build.yml) 相同的检查。

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

在允许组播的网络中，可另外运行 `cargo test --locked advertise_find_and_withdraw -- --ignored`。这项测试会临时发布一个名为「演示主机」的服务，确认能发现并移除它。

自动化测试使用模拟键鼠消息，覆盖焦点切换、断线回退、剪贴板协商、文件保存和加密 TCP 回环，不会向真实桌面注入输入。

### 代码导览

| 文件 | 职责 |
| --- | --- |
| [`src/ui.rs`](../src/ui.rs) | 中英文界面、设备排列、配对和文件选择 |
| [`src/discovery.rs`](../src/discovery.rs) | 局域网服务发布与搜索 |
| [`src/wire/pairing.rs`](../src/wire/pairing.rs) | Noise 握手、六位码核对、双端确认、设备密钥与重连 |
| [`src/settings.rs`](../src/settings.rs) | 用户配置文件、设备标识和手动密钥管理 |
| [`src/keystore.rs`](../src/keystore.rs) | 本地密钥文件、原子替换和 Windows DPAPI 保护 |
| [`src/session.rs`](../src/session.rs) | 会话管理、剪贴板协商和转发 |
| [`src/clipboard.rs`](../src/clipboard.rs) | 系统剪贴板变更、文件分块传输和临时缓存 |
| [`src/router.rs`](../src/router.rs) | 焦点、边缘判断、坐标换算和快捷键 |
| [`src/platform/`](../src/platform/) | Windows 低级输入钩子、macOS Quartz 事件和输入释放 |
| [`src/wire.rs`](../src/wire.rs) | 加密握手、消息帧、心跳和优先队列 |
| [`src/transfer.rs`](../src/transfer.rs) | 文件请求、分块传输和临时文件提交 |

### 双机测试清单

在两台电脑上各打开一个空白文本编辑器，轮流用 Windows 和 Mac 作为主控机，检查以下操作。涉及多台接收机时，再连接一台电脑。

- [ ] 在接收机发现主控机，核对两端的六位验证码。分别测试拒绝、取消、超时和双方确认，确认前不能传输输入。
- [ ] 在主控机关闭发现并开始共享。用未配对的接收机手动输入 IP，选择主控验证，确认主控机弹出请求且双方确认后能连接。
- [ ] 重启后更换主控机地址，验证已配对设备能以新地址连接。关闭发现后测试上次地址，移除设备后测试旧密钥失效。
- [ ] 从旧版升级，在两端重新配对，确认重启后能直接连接。检查 macOS 的 `keys` 目录权限为 `0700`、文件为 `0600`，Windows 密钥文件受 DPAPI 保护。
- [ ] 使用手动密钥连接旧版，确认更换手动密钥不会影响验证码配对。
- [ ] 分别将接收机放在本机的左、右、上、下方，测试不同分辨率之间的往返定位。
- [ ] 将竖屏放在横屏左侧，竖屏底边低于横屏。分别让双屏电脑担任主控机和接收机，确认两屏接缝不会切换，向下移动时各自在实际底边穿屏，返回落点在原屏幕内。
- [ ] 设置 25% 至 75% 的触发范围，验证边缘中间可以穿屏、两端不会误切换。恢复整条边后测试四角。
- [ ] 把本机右边连到接收机上边，验证双向穿屏。断开接收机，确认该边不会切到其他设备，重连后无需重新指定。
- [ ] 改动屏幕排列、触发范围及各项开关，退出并重启两端，以不同顺序连接接收机，核对布局、开关和配对信息。
- [ ] 用 F8、F9、F10 切换，验证输入只到当前设备。检查单击、右键、中键、拖动、滚轮、修饰键及中文输入法。
- [ ] 双端开启同步，分别复制中文和多行文本。关闭一端后确认后续文本不再同步。
- [ ] 开启文件剪贴板，分别在访达和资源管理器复制多个文件，等待就绪后在对端粘贴。测试重复制同一路径、关闭单端开关及传输中断。
- [ ] 双向传输空文件和大文件，比较源文件和目标文件的 SHA-256。验证拒绝、重名与中断不会覆盖已有文件。
- [ ] 在接收机按住 Shift 时断网，确认主控机恢复控制、接收机释放按键。重连后确认同一按键可以正常使用。
