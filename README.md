<h1 align="center">
  <img src="docs/images/banner.svg" width="100%" alt="MouseAnywhere · 一套键鼠，控制多台电脑">
</h1>

<p align="center">
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest/download/mouse-anywhere.exe"><strong>下载 Windows x64 版</strong></a>　·　
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest/download/MouseAnywhere-macOS.dmg"><strong>下载 macOS 版</strong></a>　·　
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest/download/MouseAnywhere-Linux-x86_64.tar.gz"><strong>下载 Linux x86_64 版</strong></a>　·　
  <a href="https://github.com/tusik/MouseAnywhere/releases">所有版本</a>
</p>

<p align="center">
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest"><img src="https://img.shields.io/github/v/release/tusik/MouseAnywhere?label=version&amp;labelColor=1d211c&amp;color=bdee63" alt="MouseAnywhere 最新版本"></a>
  <a href="https://github.com/tusik/MouseAnywhere/actions/workflows/build.yml"><img src="https://github.com/tusik/MouseAnywhere/actions/workflows/build.yml/badge.svg?branch=master" alt="Windows、macOS 和 Linux 构建状态"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-bdee63?labelColor=1d211c" alt="MIT License"></a>
</p>

假设你的 Windows 电脑在左边，Mac 在右边。把鼠标移出 Windows 屏幕的右边缘，就能在 Mac 上点击、打字。想回到 Windows，往左移回来，或按一下 <kbd>F10</kbd>。

**MouseAnywhere** 让同一局域网里的电脑共用一套键鼠。开启剪贴板同步后，还能在一台电脑上复制，在另一台上粘贴。

![MouseAnywhere 连接界面，主控机 Mac mini 位于 PC 和 MacBook 之间](docs/images/layout.png)

<p align="center"><em>按桌上的位置排列电脑。图中的绿色粗线标出了鼠标可以穿过的地方。</em></p>

## 快速开始

连接键鼠的电脑叫**主控机**，由它控制的电脑叫**接收机**。Windows、macOS 和 Linux 都能当主控机，最多同时连接 8 台接收机。

请在主控机和接收机上都安装[最新正式版](https://github.com/tusik/MouseAnywhere/releases/latest)。连接后，接收机会同步显示主控机上的屏幕排列、穿屏边缘和当前控制的屏幕。

[v0.2.3](docs/releases/v0.2.3.md) 新增[开机自启动](docs/usage.md#开机自启动)和自动重连。Windows 和 Linux 新增 ARM64 下载包，macOS 通用包支持 Apple Silicon 和 Intel。

从 [v0.2.1](docs/releases/v0.2.1.md) 起，关闭窗口后默认[在后台运行](docs/usage.md#后台运行)。接收机保持连接时，鼠标穿屏切入会自动请求亮屏。

从首个 Beta 升级后，请在接收机点击 **重新配对**，核对两端的六位验证码。使用密钥连接时，请重新复制主控机的密钥。[了解密钥存储变化](docs/usage.md#设置和密钥保存在哪里)

- **Windows**　x64 电脑直接运行 `mouse-anywhere.exe`，ARM64 电脑下载并运行 [`mouse-anywhere-arm64.exe`](https://github.com/tusik/MouseAnywhere/releases/latest/download/mouse-anywhere-arm64.exe)。如果防火墙弹出提示，只允许可信的专用网络。
- **macOS**　Apple Silicon 和 Intel Mac 共用通用版 `MouseAnywhere-macOS.dmg`。打开镜像，将左侧的 MouseAnywhere 拖到右侧的「应用程序」文件夹。复制完成后推出镜像，从「应用程序」启动。旧版本提供 ZIP，解压后同样将应用拖到「应用程序」。
- **Linux x86_64 和 ARM64**　根据 `uname -m` 的输出下载 [x86_64](https://github.com/tusik/MouseAnywhere/releases/latest/download/MouseAnywhere-Linux-x86_64.tar.gz) 或 [aarch64](https://github.com/tusik/MouseAnywhere/releases/latest/download/MouseAnywhere-Linux-aarch64.tar.gz) 压缩包。在下载目录运行 `tar -xzf "MouseAnywhere-Linux-$(uname -m).tar.gz"`，再运行 `./mouse-anywhere`。支持 X11 和具备相应桌面门户的 Wayland，详见 [Linux 桌面使用说明](docs/linux.md)。

首次在 Mac 上使用时，先在主页选择角色。若右上角出现 **设置权限**，点击进入。接收机只需开启 **键鼠控制**，主控机还会检查 **输入监控**。点击 **去开启** 可进入对应的系统设置，返回应用时会自动复查。[查看 macOS 授权步骤](docs/usage.md#首次运行需要哪些权限)。当前发布包使用临时签名，未经 Apple 公证。

### 连接两台电脑

1. **开始共享**　在主控机选择 **共享本机键鼠**，点击 **开始共享**。
2. **选择电脑**　在接收机选择 **加入主控机**，找到主控机的名称，点击 **加入**。
3. **核对验证码**　确认两台电脑显示相同的六位数字，在主控机点击 **允许加入**，在接收机点击 **确认连接**。验证码 60 秒内有效。
4. **试着切换**　把鼠标移出主控机右边缘。若接收机在左边，在主控机点 **调整排列**，把它放到 **本机** 的 **左侧**。

> [!IMPORTANT]
> 连接后，主控机就能操作接收机。请只在可信局域网中使用。遇到陌生请求或两边验证码不一致，请拒绝。

<details>
<summary>查看首次配对截图</summary>

**主控机**　开始共享后，同一局域网中的电脑可以发现这台主控机。

![主控机开始共享](docs/images/host.png)

**接收机**　从附近的主控机中选择要加入的电脑。

![接收机发现附近主控机](docs/images/receiver.png)

**核对验证码**　下图使用示例设备和验证码。每次配对时请核对你自己两台电脑上的数字。

![主控机验证弹窗](docs/images/pair.png)

</details>

下次打开时，在主控机点击 **开始共享**，在接收机点击已配对电脑旁的 **连接** 即可。搜不到主控机时，可以[手动连接](docs/usage.md#找不到主控机怎么办)，输入主控机 IPv4 地址后选择 **输入密钥** 或 **主控验证**。

## 常用操作

| 想做什么 | 怎么操作 |
| --- | --- |
| 开机后自动连接 | 在两台电脑的 **设置 → 通用** 中打开 [开机自启动](docs/usage.md#开机自启动)。登录后在托盘运行，主控机自动共享，接收机连接上次的主控机。 |
| 管理已配对设备 | 在 **设置 → 设备管理** 中断开或移除设备，也可在主控机上关闭发现。 |
| 切换界面语言 | 在右上角的 **设置 → 通用** 中选择 **跟随系统**、**简体中文** 或 **English**。默认跟随系统，中文系统显示简体中文，其他系统显示英文。手动选择后会自动保存。 |
| 切到左边或右边的电脑 | 按 <kbd>F8</kbd> 向左，按 <kbd>F9</kbd> 向右。部分键盘需要同时按住 <kbd>Fn</kbd>。 |
| 立即回到主控机 | 按 <kbd>F10</kbd>，即使关闭快捷键切换也能返回。 |
| 用 Windows 键盘操作 Mac | 默认用 `Ctrl+C` 复制、`Ctrl+V` 粘贴。需要 Mac 的 `Control` 键时，按 `Win`。 |
| 跨电脑复制文字 | 在两端的 **设置 → 剪贴板** 中开启 **同步文本剪贴板**，再复制文字。 |
| 跨电脑复制文件 | 在两端的 **设置 → 剪贴板** 中开启 **同步文件剪贴板**，复制后等对方显示「文件已就绪，可以粘贴」。仅限两台电脑，每批最多 64 个普通文件，合计不超过 512 MiB。 |
| 单独发送文件 | 连接后，在主页的 **文件传输** 中选中对方，点击 **选择文件**。对方可以另存为或拒绝。 |

两种剪贴板同步默认关闭。开启后，新复制的内容会自动发送，包括密码、验证码或私人文件。只想偶尔发一个文件时，直接用 **文件传输** 即可。

<details>
<summary>查看屏幕排列、设备管理和文件传输截图</summary>

**屏幕排列**　点击主页的「调整排列」，按桌上的实际位置摆放电脑。

![屏幕排列设置，MacBook 位于本机右侧](docs/images/screens.png)

**设备管理**　在「设置 → 设备管理」中查看已配对的电脑，断开连接或移除设备。

![设备管理中显示一台在线电脑和一台离线电脑](docs/images/devices.png)

**文件传输**　在主页选中接收方，点击「选择文件」。对方接受后，进度会显示在下方。

![主控机正在向 MacBook 发送文件，传输进度为 64%](docs/images/transfer.png)

</details>

## 帮助与贡献

- [使用指南](docs/usage.md) · 自定义穿屏边缘、调整快捷键、管理配对密钥
- [常见问题](docs/usage.md#常见问题) · 连接失败、鼠标无法穿屏、macOS 权限问题
- [开发指南](docs/development.md) · 从源码构建、运行测试、参与贡献
- [反馈问题](https://github.com/tusik/MouseAnywhere/issues) · 请注明两端的系统和应用版本、哪台是主控机，以及如何复现问题

## 开源协议

MouseAnywhere 采用 [MIT 许可证](LICENSE)。
