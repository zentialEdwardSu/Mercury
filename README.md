# Mercury

Mercury 在 Windows、Android 与 Kindle Scribe 之间发送文件。发行包和 SHA-256 清单位于 [dist](dist)，测试结果见[验收记录](验收记录.md)和 [Windows 与 Android 直连排查](docs/direct-diagnosis.md)。

[Windows 1.1.8](dist/Mercury-Windows-x64-1.1.8.zip) · [Kindle 1.1.9](dist/mercury_1.1.9_kindlehf.kpkg) · [Android ARM64 1.1.8](dist/Mercury-Android-arm64-1.1.8-local.apk)

## 使用

1. 启动两端 Mercury，点本机名可以重命名。默认沿用系统名。打开「设备」选择新设备，在发起端输入对端显示的六位配对码。只需配对一次。
2. 任何时候都能先放入文件。Windows 支持拖放，Android 可从其他应用的系统分享入口导入。点击文件数展开或逐项移除，移除不影响原件。待发清单退出后保留，不会自行发送。
3. 回到「传输」点击已配对且在线的设备即发送。对方整批接受或拒绝。仅在逐件确认保存后移除待发项，拒收或中断后检查剩余清单再重发。
4. 设备详情可以单独开启自动接收，默认询问。没有对端备注选项。「记录」永久保存在本机，可手动清空。Android 在收件记录旁提供系统分享入口。

在「记录」里可单独删除接收的文件，操作前需要确认。清空历史只移除记录。Windows 早期记录缺少文件定位信息时无法据此删除同名文件。Kindle 还可以打开「已收文件」，选中文档后在顶部点击「删除文件」并确认。此操作不依赖历史记录。Windows 可从接收记录打开原保存文件夹，也可以在设置中打开「接收后打开文件夹」。默认关闭，每批只打开一次。

Android 在导入待发文件时计算校验值，发送时直接读取待发副本。通过分享导入的文件和旧版待发文件在后台补算校验值，首次发送可能需要等待。三端传输时显示当前文件、字节数与阶段，暂停推进时显示等待时间或最新进度。

Windows 和 Android 界面宽度不超过 600 CSS 像素时，设备名和编辑图标移至 Mercury 下方，点击其中任意一处都能改名。点击右上角的滑杆图标打开应用设置。可查看实际版本、手动更新方法、系统权限和诊断日志。日志默认关闭，开启后仅在本机保存最近 200 条带时间的操作和状态事件。日志和传输记录可分别清空。普通提示用浅灰，成功用浅绿，错误用红色。三端都直接显示六位配对码。

Windows 点击关闭按钮后驻留在系统托盘。单击托盘图标或再次运行 Mercury 恢复窗口。需要确认收件时，窗口会重新显示。完全退出或升级前，请右键托盘图标选择「退出 Mercury」。

Windows 默认保存到系统下载目录下的 `Mercury`。点击「应用设置 → 保存位置」选择文件夹，点「恢复默认」可切回。新位置只用于之后接收的文件，原有文件留在原处。

Kindle 采用固定侧栏，右侧列表上方提供操作，左右滑动翻页。配对页自动弹出原厂数字键盘。侧栏的待命与导出开关见 [Kindle 操作说明](kindle/README.md)。

三端自动选择可用连接方式。需要暂时改变 Wi-Fi 连接时会要求确认。设备名只用于显示，配对权与自动接收权限绑定认证身份。未配对的发现限于应用前台。应用级短消息及旧「近传」协议均已移除。

[手机预览](docs/390x844.png) · [小窗口预览](docs/340x380.png) · [横屏预览](docs/950x692.png) · [展开待发列表](docs/expanded.png) · [批量收件](docs/receive.png)

[应用设置](docs/panel-phone.png) · [Windows 设置](docs/panel-windows.png) · [Scribe 传输页](docs/kindle-transfer.png) · [文件翻页](docs/kindle-files.png) · [系统数字键盘](docs/kindle-keyboard.png)

## 平台

| 平台 | 应用 | 接收文件 |
| --- | --- | --- |
| Windows x64 | [Tauri 2、React 与 Rust](client) | 系统下载目录的 Mercury 子目录，已配置的收件目录优先 |
| Android | 同一套 React，Tauri Android 插件、原生后台服务及 tauri-plugin-sharehub | Download/Mercury，系统负责同名文件处理 |
| Scribe 2024，5.20.3 | [GTK 2、Rust 常驻服务、按需转换器和悬浮按钮](kindle) | /mnt/us/documents/Mercury |

Windows 与 Android 之间按可用空间和系统限制收发通用文件。凡涉及 Kindle，每个文件须为 1 字节到 1 GiB 的受支持阅读文档。首版不向 Kindle 发送 EPUB。文件类型和格式检查见 [core/src/book.rs](core/src/book.rs)，批次和逐件回执见 [协议说明](protocol/README.md)。

## 源码和构建

Cargo 从 GitHub 拉取固定版本的 [peer-connection](https://github.com/zentialEdwardSu/peer-connection)。各平台的原生构建脚本共用 Cargo 检出的 SDK 源码。首次构建需要联网。Android 和 Windows 保留原有应用身份以便升级，Kindle 已使用独立的 KPM 包标识 `mercury`。构建不依赖 SDK 的 demo 目录。

- Windows 使用 Visual Studio x64 C++ 工具链、CMake、Rust nightly、Node.js 与 WebView2。在此目录运行 `./client/Build-Windows.ps1 -RefreshPeerSdk`。脚本运行原生测试并生成 ZIP。安装及回退见 [Windows 说明](client/README.md)。
- Android 使用 cargo-ndk、JDK、SDK 37、NDK 30.0.16248370、Rust nightly 的 aarch64-linux-android 与 x86_64-linux-android 目标。运行 `./client/Build-Android.ps1 -AndroidSdk <SDK目录>`。首次构建会生成 AAR，更新 SDK 后用 `-RefreshPeerSdk` 重新生成 AAR。默认构建双 ABI 调试包。附加 `-LocalArm64` 为 ARM64 手机编译优化版，压缩原生库并沿用本机调试签名。该签名仅供本机测试与覆盖升级。不要为处理签名冲突直接卸载含有个人数据的旧应用。
- Kindle 的 Windows 交叉构建命令见 [Kindle 说明](kindle/README.md)。首次从旧版 Kindle 包迁移时，先按说明卸载旧包。
- 核心测试用 `cargo +nightly test --locked -p demo-core`。1 GiB 边界用 `cargo +nightly test -p demo-core --test loopback kindle_size_boundaries -- --ignored`。Windows 后端用 `cargo +nightly test --manifest-path client/src-tauri/Cargo.toml --lib --release --features custom-protocol`。界面测试在 client 中运行 `npm ci` 和 `npm test`，使用 Chrome 和模拟后端。

## 许可证与致谢

Mercury 使用 [GNU GPL v3.0](LICENSE)（GPL-3.0-only）。第三方组件保留各自的许可证。

[Kindle 导出工具](kindle/export) 的 Rust 实现参考了 Jenyk/scribe-local-export 中的 [kfxlib](https://github.com/Jenyk/scribe-local-export/tree/28bc8d6c47522738e776b62db9cc51e57355d9bc/kfxlib)，用于理解 KDF/KFX 格式与笔记渲染。运行时无需安装该 Python 库。
