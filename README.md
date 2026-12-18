<h1 align="center">
  <img src="docs/images/banner.svg" width="100%" alt="MouseAnywhere · 一套键鼠，控制多台电脑">
</h1>

<p align="center">
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest/download/mouse-anywhere.exe"><strong>下载 Windows 版</strong></a>　·　
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest/download/MouseAnywhere-macOS.zip"><strong>下载 macOS 版</strong></a>　·　
  <a href="https://github.com/tusik/MouseAnywhere/releases">所有版本</a>
</p>

<p align="center">
  <a href="https://github.com/tusik/MouseAnywhere/releases/latest"><img src="https://img.shields.io/github/v/release/tusik/MouseAnywhere?label=version&amp;color=006f64" alt="MouseAnywhere v0.1.0"></a>
  <a href="https://github.com/tusik/MouseAnywhere/actions/workflows/build.yml"><img src="https://github.com/tusik/MouseAnywhere/actions/workflows/build.yml/badge.svg?branch=master" alt="Windows 与 macOS 构建状态"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-006f64" alt="MIT License"></a>
</p>

假设你的 Windows 电脑在左边，Mac 在右边。把鼠标移出 Windows 屏幕的右边缘，就能在 Mac 上点击、打字。想回到 Windows，往左移回来，或按一下 <kbd>F10</kbd>。

**MouseAnywhere** 让同一局域网里的电脑共用一套键鼠。开启剪贴板同步后，还能在一台电脑上复制，在另一台上粘贴。

![MouseAnywhere 屏幕排列示例，Mac mini 居中，左边是 PC，右边是笔记本](docs/images/layout.png)

<p align="center"><em>按桌上的位置排列电脑。图中的绿色线段标出了鼠标可以穿过的地方。</em></p>

## 快速开始

连接键鼠的电脑叫**主控机**，由它控制的电脑叫**接收机**。Windows 和 Mac 都能当主控机，最多同时连接 8 台接收机。

在每台电脑上安装同一版本的 MouseAnywhere。

- **Windows**　直接运行 `mouse-anywhere.exe`。如果防火墙弹出提示，只允许可信的专用网络。
- **macOS**　解压后把 `MouseAnywhere.app` 移到「应用程序」。在 **系统设置 → 隐私与安全性 → 辅助功能** 中授权，作为主控机时还需检查 **输入监控**。授权后重启应用。当前发布包使用临时签名，未经 Apple 公证。

### 连接两台电脑

1. **主控机**　选择 **共享本机键鼠**，点击 **开始共享**。记下本机的局域网 IPv4 地址，点击 **复制** 获取配对密钥。
2. **接收机**　选择 **加入主控机**，填写主控机的地址和密钥，点击 **连接主控机**。
3. **试着切换**　默认从主控机右边移出鼠标。若接收机在左边，就在主控机的 **屏幕排列** 中把它放到 **本机** 的 **左侧**。

> [!IMPORTANT]
> 连接后，主控机就能操作接收机。请只在可信局域网中使用，私下传递配对密钥，别让它出现在公开截图里。

<details>
<summary>对照截图查看两台电脑分别要填什么</summary>

**主控机**　把「本机地址」和「配对密钥」发给接收机。图中是示例地址，请以你的电脑显示的地址为准。

![主控机的共享本机键鼠界面](docs/images/host.png)

**接收机**　在「主控地址」里只填 IPv4 地址，端口不用填。手动输入密钥时，请把两行连起来，共 64 个十六进制字符。

![接收机的加入主控机界面](docs/images/receiver.png)

</details>

应用会记住配对信息和屏幕位置。下次打开时，分别点击 **开始共享** 和 **连接主控机** 即可。

## 常用操作

| 想做什么 | 怎么操作 |
| --- | --- |
| 切到左边或右边的电脑 | 按 <kbd>F8</kbd> 向左，按 <kbd>F9</kbd> 向右。部分键盘需要同时按住 <kbd>Fn</kbd>。 |
| 立即回到主控机 | 按 <kbd>F10</kbd>，即使关闭快捷键切换也能返回。 |
| 用 Windows 键盘操作 Mac | 默认用 `Ctrl+C` 复制、`Ctrl+V` 粘贴。需要 Mac 的 `Control` 键时，按 `Win`。 |
| 跨电脑复制文字 | 在两端的 **流转设置** 中开启 **同步文本剪贴板**，再复制文字。 |
| 跨电脑复制文件 | 两端开启 **同步文件剪贴板**，复制后等对方显示「文件已就绪，可以粘贴」。仅限两台电脑，每批最多 64 个普通文件，合计不超过 512 MiB。 |
| 单独发送文件 | 在 **文件传输** 中选中对方，点击 **选择文件**。对方可以另存为或拒绝。 |

两种剪贴板同步默认关闭。开启后，新复制的内容会自动发送，包括密码、验证码或私人文件。只想偶尔发一个文件时，直接用 **文件传输** 即可。

## 帮助与贡献

- [使用指南](docs/usage.md) · 自定义穿屏边缘、调整快捷键、管理配对密钥
- [常见问题](docs/usage.md#常见问题) · 连接失败、鼠标无法穿屏、macOS 权限问题
- [开发指南](docs/development.md) · 从源码构建、运行测试、参与贡献
- [反馈问题](https://github.com/tusik/MouseAnywhere/issues) · 请注明两端的系统和应用版本、哪台是主控机，以及如何复现问题

## 开源协议

MouseAnywhere 采用 [MIT 许可证](LICENSE)。
