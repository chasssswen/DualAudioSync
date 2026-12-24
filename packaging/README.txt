DualAudio Sync  |  Windows x64
https://github.com/chasssswen/DualAudioSync

让两台或更多播放设备同时播放电脑声音。

1. 在 Windows 中选择正常播放的主设备，然后打开 dual-audio-sync.exe。
2. 在「声音来源」里选择同一台主设备，在「同时输出到」里选另一台设备。
3. 把音量调低，打开「同步输出」，再分别调整各路音量。

如果听到断续，先试「高级调校」里的「稳定」预设。只有一台设备出声时，请检查播放器
是否正在向主设备输出，并确认第二台设备没有被静音或被其他程序独占。

点关闭按钮默认会缩到托盘。升级前请右键托盘图标并选择「退出」。
启用了开机启动时，建议先到设置中关闭，再移动程序或卸载。

dual-audio-cli.exe 是可选的命令行诊断工具。运行 dual-audio-cli.exe --list 可查看设备。
项目采用 MIT 许可证。第三方组件的许可信息见 THIRD-PARTY-NOTICES.txt。
