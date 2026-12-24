<p align="center">
  <img src="assets/logo.png" alt="DualAudio Sync 双声波图标" width="96" height="96">
</p>

<h1 align="center">DualAudio Sync</h1>

<p align="center"><strong>让耳机和音箱同时播放电脑里的声音。</strong></p>
<p align="center">
  Windows 10 / 11 · x64 · Rust + WASAPI · <a href="LICENSE">MIT</a>
</p>
<p align="center">
  <a href="https://github.com/chasssswen/DualAudioSync/releases/download/v0.1.0/DualAudioSync-v0.1.0-windows-x64.msi"><strong>下载安装版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/chasssswen/DualAudioSync/releases/download/v0.1.0/DualAudioSync-v0.1.0-windows-x64.zip"><strong>下载便携版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/chasssswen/DualAudioSync/releases/latest">最新版本与校验文件</a>
  &nbsp; · &nbsp;
  <a href="README.en.md">English</a>
</p>

两个人用不同的耳机看同一部电影，或想让桌面音箱和显示器一起出声时，可以保留 Windows 当前的播放设备，再把同一份声音送到其他设备。每一路都能单独调节音量、静音和延迟，无需安装虚拟声卡。

<p align="center">
  <img src="assets/home.png" width="880" alt="DualAudio Sync 主页，主设备为 USB 扬声器，耳机音量为 78%，同步输出已开启">
  <br>
  <sub>主页示例 · 设备名和延迟为演示数据，实际表现取决于声卡、驱动和连接方式。</sub>
</p>

## 第一次使用

1. **选择一个版本。** MSI 安装到当前用户的电脑账户，可从开始菜单启动。ZIP 解压到固定目录后，运行 `dual-audio-sync.exe`。
2. **先让主设备发声。** 在 Windows 中选好扬声器或耳机并播放声音。把应用的「声音来源」设为同一台设备。
3. **选择另一台设备。** 在「同时输出到」里选择第二台耳机或音箱，先把音量调低，再打开「同步输出」。
4. **按需要增加输出。** 点击「添加输出设备」，最多可在主设备之外增加 4 路。切换设备时会重启音频链路，声音可能短暂停顿。

点窗口右上角的 × 默认会隐藏到系统托盘。左键点击托盘图标可以恢复窗口，右键可以开关同步或退出。更新程序前请先从托盘退出旧版。

## 如何调到听起来同步

从「高级调校」里的 **平衡** 开始。播放一段鼓点清晰或有人说话的声音，每次只改一个参数，听几秒再继续。

| 听到的情况 | 建议操作 |
| --- | --- |
| 两路之间有轻微回声 | 如果附加设备出声更早，把该路的「延迟对齐」每次增加 0.5 ms。如果主设备更早，可以交换主、从设备，并一起更改 Windows 默认输出。 |
| 偶尔爆音或断续 | 切换到「稳定」预设，观察「实时诊断」中的断续次数是否继续增加。必要时再提高缓冲余量。 |
| 想减少延迟 | 保持「低延迟加速」开启，尝试「极低延迟」预设。如果尝试独占模式，请先关闭占用目标设备的其他程序。 |
| 听得越久，两路越不同步 | 检查「时钟漂移校正」是否开启。它会根据缓冲变化微调重采样速率。 |
| 只有主设备出声 | 检查播放器实际使用的输出设备、目标音量和静音状态。独占模式不可用时，切回共享模式。 |
| 下拉列表中找不到设备 | 点击主页右上角的刷新按钮。虚拟设备默认隐藏，可到「设置」中开启显示。 |

绿色延迟数字每秒更新一次，电平条实时刷新。显示值是软件对额外延迟的估算，无法测量蓝牙编解码、耳机内部处理或声音在房间里的传播时间。「延迟对齐」只能给附加设备增加 0–50 ms 延迟。

## 音频路径与本地数据

Windows 继续向主设备播放声音。应用通过 WASAPI Loopback 读取该设备的混音，转成立体声后写入每路独立的环形缓冲区。每个输出线程分别处理重采样、时钟校正、延迟和增益，再以共享或独占模式播放。

- 处理范围是所选主设备的混音。只想复制某个应用的声音时，需要先在 Windows 中安排好该应用的输出设备。
- 音频在本机处理，程序不保存录音，也不上传音频。
- 设备选择和调校参数保存在 `%APPDATA%\DualAudioSync\DualAudioSync\config\config.toml`。便携版和安装版共用设置。
- 「开机时自动启动」和「启动后自动开启同步输出」可分别设置。移动便携版或卸载前，建议先关闭开机启动。

## 命令行诊断

在程序所在目录打开 PowerShell，先列出设备，再用实际序号替换示例里的 `0` 和 `1`。路由测试会实际播放声音，请先调低目标设备音量，并退出正在使用该设备的同步任务。

```powershell
.\dual-audio-cli.exe --list
.\dual-audio-cli.exe --route 0 1 10
.\dual-audio-cli.exe --route 0 1 10 --exclusive
```

第二条命令把设备 0 的声音送到设备 1，运行 10 秒。第三条用独占模式执行同样的测试。终端每秒打印采样率、缓冲余量、估计延迟、时钟偏差和断续计数。

## 从源码构建

在 Windows x64 上安装稳定版 Rust 和对应的 C++ 构建工具。MSVC 环境需要 Windows SDK，LLVM-MinGW 环境需要让 `dlltool`、`windres` 和 `ar` 在 PATH 中可用。

```powershell
git clone https://github.com/chasssswen/DualAudioSync.git
cd DualAudioSync
cargo test --workspace --locked
cargo run --locked --bin dual-audio-sync
```

用 PowerShell 7 运行 `.\build-release.ps1` 可生成两个 EXE、多尺寸 ICO、便携 ZIP 和 SHA-256 校验文件。若还需要 MSI，安装 WiX Toolset 3.14，再指定包含 `candle.exe` 和 `light.exe` 的目录。

```powershell
.\build-release.ps1 -WixBin 'C:\Tools\wix314'
```

发布文件位于 `dist\`。要校验下载的文件，在下载目录运行 `Get-FileHash .\DualAudioSync-*.zip, .\DualAudioSync-*.msi -Algorithm SHA256`，将结果与同一版本的 `SHA256SUMS.txt` 对照。

| 目录 | 内容 |
| --- | --- |
| [app-client](crates/app-client) | 桌面界面、系统托盘、设置、命令行和图标构建 |
| [audio-wasapi](crates/audio-wasapi) | 设备枚举、回环采集、输出线程和运行指标 |
| [audio-dsp](crates/audio-dsp) | 重采样、时钟校正、延迟线、增益和电平表 |

欢迎在 [Issues](https://github.com/chasssswen/DualAudioSync/issues) 反馈问题。请附上 Windows 版本、连接方式、共享或独占模式、复现步骤和断续计数。粘贴诊断信息前，请隐去不想公开的设备名。

项目采用 [MIT 许可证](LICENSE)。发布包内的 `THIRD-PARTY-NOTICES.txt` 列出了第三方组件及其许可证。
