# Windows 与 Android 直连失败排查

旧版失败集中在手机加入 Windows 创建的 Wi-Fi Direct 组。1.1.8 在建组前协商角色。本次实测已覆盖手机和电脑分别发起的直连传输。

## Mercury 1.1.8 实测

SDK 根据无线能力选择建组方。Mercury 只需发起或接受连接、提供系统授权，文件名、批次和传输方向都留在应用层。手机端启用建组偏好，Windows 通过 `with_wifi_direct_role_authorizer` 确认实际无线操作。角色选择见 [SDK 协议说明](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/docs/multi-medium.md#caller-hosted-wi-fi-direct)。

在同一台电脑的隔离测试配置上禁用 LAN 发现，手机通过 USB 调试。两端均使用 Mercury 的实际配对与传输逻辑，Windows 通过测试入口操作。以下为手机本地时间。系统日志与 Mercury 日志的起点不同，不能把建组耗时当作端到端耗时。

| 时间 | 操作 | Android 建组 | 手机 connect 耗时 | 结果 |
| --- | --- | --- | --- | --- |
| 17:10:55 | 手机发起配对 | 189 ms | 27.284 s | 含双端确认和配对码输入 |
| 17:14:19 | 电脑发起传输 | 132 ms | 5.415 s | 两份文件校验通过 |
| 17:18:37 | 手机发起传输 | 95 ms | 10.434 s | 电脑接收确认超时，手机保留待发列表 |
| 17:20:33 | 手机重试 | 57 ms | 10.262 s | 两份文件校验通过 |
| 17:23:40 | 电脑再次传输 | 104 ms | 8.665 s | 两份文件校验通过 |
| 17:27:35 | 手机再次传输 | 82 ms | 9.433 s | 两份文件校验通过，电脑确认网络已恢复 |

六次系统记录均为手机 OWNER、5220 MHz，与原 WLAN 同频。每批 192 字节和 5 MiB，四批共八份接收副本逐份比对 SHA-256。读秒包含人工授权和测试工具轮询。接收超时发生在直连建立之后。没有在这一轮重测 Kindle 的文件传输。

Windows 的无线租约可在组主先离开时收到 GroupLost。SDK 继续通知会话链路丢失，但在原生释放成功、原网络恢复证据一致时，独立确认清理成功。最后一轮观测到 uplink_changed=true、recovery=Restored 和 cleanup=true。测试结束后两端均已回原 Wi-Fi，手机蓝牙开启，临时配对、样本和隔离配置已清除。手机保留应用传输历史。

### 仍需区分的故障

- 表格之前的一次 GATT 连接出现两次约 6 秒的等待，未进入建组。手机重新注册 GATT 服务后约 5 秒清理服务，重启手机蓝牙后才恢复。这一现象与 SDK 广播启动超时相符，缺少系统回调证据，原因待查。
- 本轮通过手机系统文件选择器选中了两份样本。通过 ADB 构造的分享 Intent 遇到读取授权问题，不能据此判定普通来源应用的分享行为。
- 在电脑只提供 BLE 的测试模式下，手机端一度显示为“附近设备”。本次验证不覆盖所有机型的广播名称可见性。
- 此方案在建组前选择一次角色。遇到拒绝、撤销信任、身份校验失败或超时不会强制换角色。旧版严格校验 D2 保留位的扫描器可能看不到新版 Windows 的直连广播，需同步更新。旧广播仍使用原有流程。

## 1.1.5 排查与后续实验

### 旧版系统记录

将手机 `dumpsys wifip2p` 中的应用 UID 与 Mercury 的安装 UID 核对，再按测试顺序比对 Windows WLAN-AutoConfig/Operational 事件。下表为手机本地时间。两个时钟未做精确同步，耗时取各自平台记录，未用跨设备时间戳相减。

| 手机时间 | 手机角色 | 直连组 / 手机原 WLAN | Android 系统耗时 | 结果 |
| --- | --- | --- | --- | --- |
| 15:19:53 | 加入 Windows 组 | 5745 / 5220 MHz | 9,998 ms | GROUP_REMOVED |
| 15:40:45 | 创建组 | 5220 / 5220 MHz | 193 ms | 组建立，电脑加入，两个文件校验通过 |
| 15:43:18 | 创建组 | 5220 / 5220 MHz | 62 ms | 组建立，电脑加入，两个文件校验通过 |
| 15:52:30 | 加入 Windows 组 | 5745 / 5220 MHz | 9,992 ms | GROUP_REMOVED |

- 两次失败时，Windows 均有托管网络启动完成事件 8006，之后约 68 秒、74 秒才出现停止事件 8008。手机已收到参数并进入系统连接流程。没有证据表明 Windows 在手机的约 10 秒尝试期间主动关闭了组。手机建组的 62 和 193 毫秒也不包含电脑切网、获得地址、身份验证及文件传输。
- 手机加入时使用原生 P2P 客户端，电脑加入手机时使用临时普通 Wi-Fi 客户端。角色、接入方式、信道同时变化。不能据此断定异频就是唯一原因。[Android 系统源码](https://android.googlesource.com/platform/packages/modules/Wifi/+/refs/heads/main/service/java/com/android/server/wifi/p2p/WifiP2pServiceImpl.java) 中有多个分支记录 GROUP_REMOVED，需结合底层关联事件判断。
- [此前的实机测试](../TEST-1.1.5.md)还有一次电脑发起后在连接阶段超时。没有匹配的手机建组成功记录，不能将所有超时都归入上表的两次入组失败。发现轮换时的 pollNearby 超时也应与一次实际 connectNearby 失败分开统计。

### 旧版应用和 SDK 的分工

1. [Android 控制器](../client/android-support/src/main/java/io/peerconnection/transferdemo/MercuryController.kt) 在权限和系统功能可用时同时向 SDK 注册 GROUP_OWNER 和 GROUP_CLIENT。通过这些检查不能证明本机可作为客户端加入 Windows 组。[SDK 的硬件验收](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/README.md)覆盖的是 Android 建组、Windows 临时加入。
2. [Windows 连接逻辑](../client/src-tauri/src/desktop/worker.rs)按 BLE 角色决定 Wi-Fi 角色。接收 BLE 请求时建组，发起时使用[临时工作站](../client/src-tauri/src/desktop/network.rs)。应将谁想发送文件与谁主持无线连接分开。
3. [SDK 自动选路](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/crates/peer-runtime/src/nearby.rs)已有局域网优先策略。在选定 BLE 直连后停止本轮 LAN 发现，建组失败时没有再交换组主的流程。[D3 信道规划](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/crates/peer-runtime/src/nearby/channel.rs)只支持静态且可保留原网络的路由，与 Windows 当前延后授权切网的用法不兼容。[Android 自动发现入口](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/platform/android/src/jni_api/nearby.rs)也没有启用这项规划。现有三项信道单元测试均通过，不能证明手机硬件兼容性。
4. [Android 原生适配器](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/bindings/android/src/main/java/io/peerconnection/android/WifiDirectController.kt)建组时尝试跟随本机 WLAN，入组时则按组主实际频率连接。[客户端等待逻辑](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/bindings/android/src/main/java/io/peerconnection/android/UpgradeGc.kt)在总预算内轮询组和地址。若系统已经放弃但没有把明确的失败及时交给连接层，用户仍可能继续等待。

## Google Nearby Connections 的做法

[官方概览](https://developers.google.com/nearby/connections/overview)介绍了蓝牙、BLE 和 Wi-Fi 等多种传输方式。以下是公开 C++ 源码的行为，不代表每一版 Android Google Play 服务都开启了这些路径。

- [连接建立与升级](https://github.com/google/nearby/blob/main/connections/implementation/base_pcp_handler.cc#L2606-L2628)先通知上层连接已接受，再根据配置发起带宽升级。
- [角色协商](https://github.com/google/nearby/blob/main/connections/implementation/bwu_manager.cc#L2194-L2226)在动态角色切换开启且条件满足时，允许本地只能做客户端、对端能建组的组合换角色。两端都宣称可以建组时，这条规则本身并不会自动选中手机。
- [升级失败处理](https://github.com/google/nearby/blob/main/connections/implementation/bwu_manager.cc#L1865-L1963)会检查其他共同可用的方式，在允许时尝试下一个或延时重试。[新旧通道交接](https://github.com/google/nearby/blob/main/connections/implementation/bwu_manager.cc#L1140-L1190)有明确的切换步骤。它降低了单条高速链路失败的影响，不能保证所有硬件组合都能直连。

## 后续对照实验

下一轮控制变量试验应固定 Windows 建组和 Android 客户端，分别测同频、异频和手机无原 WLAN 三种情形。记录 BLE 参数送达、系统开始关联、关联失败原因、取得地址、传输和恢复网络的时间。再固定手机建组，用两个发起方向分别复测。没有完成这些对照前，不建议把问题定性为某一端的驱动故障。