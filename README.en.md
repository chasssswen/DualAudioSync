<p align="center">
  <img src="assets/logo.png" alt="DualAudio Sync" width="96" height="96">
</p>

<h1 align="center">DualAudio Sync</h1>
<p align="center"><strong>Play the same Windows audio through your speakers and headphones at once.</strong></p>
<p align="center">
  <a href="https://github.com/chasssswen/DualAudioSync/releases/latest">Download for Windows x64</a> ·
  <a href="README.md">简体中文</a> ·
  <a href="LICENSE">MIT license</a>
</p>

Keep your usual Windows playback device and mirror its audio to up to four more outputs. Set volume, mute and delay separately for each one. The app uses WASAPI loopback and needs no virtual sound card. The desktop interface is currently in Simplified Chinese.

<img src="assets/home.png" width="880" alt="The home screen mirroring USB speaker audio to headphones at 78 percent volume">

*Illustrative device names and latency values.*

## Quick start

1. Download the **MSI** for a per-user installation or extract the **ZIP** and run `dual-audio-sync.exe`.
2. Play audio on your usual Windows device. Select that same device under **声音来源** (source).
3. Select another pair of headphones or speakers under **同时输出到** (outputs). Lower the volume before turning on **同步输出** (sync).
4. Use **添加输出设备** to add another destination. Switching devices briefly restarts the audio stream.

Closing the window normally sends the app to the notification area. Right-click the icon and choose **退出** to exit before updating. If you enabled launch at sign-in, turn it off before moving the portable folder or uninstalling.

## Tuning and troubleshooting

- Start with **平衡** (balanced) under **高级调校** (advanced). For dropouts, try **稳定** (stable) or raise the buffer. For less delay, try **极低延迟** (lowest latency).
- If a secondary output plays early, add delay in 0.5 ms steps under **延迟对齐**. The adjustment range is 0–50 ms. If the primary device plays early, try swapping the two devices and changing the Windows playback device to match.
- Leave clock drift correction enabled for long sessions. The green latency estimates update once per second. Bluetooth codecs and hardware processing can add delay the app cannot measure.
- If an output is silent, check routing, volume and mute, then try shared mode. Exclusive mode may prevent other apps from using the device.
- Refresh the device list after reconnecting hardware. Virtual devices can be shown under **设置** (settings).

The app processes the selected device's stereo mix locally. It does not record audio to disk or upload it. Both distributions store settings at `%APPDATA%\DualAudioSync\DualAudioSync\config\config.toml`.

## Command line and build

From the program directory, list devices before starting a 10-second playback test. Replace 0 and 1 with different source and destination indices.

```powershell
.\dual-audio-cli.exe --list
.\dual-audio-cli.exe --route 0 1 10
```

Append `--exclusive` to test exclusive output. The CLI prints buffer fill, estimated latency, clock drift and glitch counters once per second.

Build on Windows x64 with stable Rust, the matching native build tools and the Windows SDK for MSVC. LLVM-MinGW users need `dlltool`, `windres` and `ar` on PATH.

```powershell
cargo test --workspace --locked
cargo run --locked --bin dual-audio-sync
.\build-release.ps1
```

Run the release script with PowerShell 7. For an MSI, add `-WixBin 'C:\Tools\wix314'` pointing to the WiX 3.14 binaries. See `dist\` for outputs and SHA-256 checksums.

[Report issues](https://github.com/chasssswen/DualAudioSync/issues) with your Windows version, connection types, playback mode and steps to reproduce. Remove personal device names before sharing logs.

Source code is available under the [MIT license](LICENSE). Binary packages include third-party license notices.
