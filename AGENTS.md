# AGENTS.md — EarLink 决策原则

Rust Windows 局域网音频转发：WASAPI 回环采集、Noise XX 加密会话、六位码人工配对、Ed25519 签名更新、VB-CABLE 麦克风回传。冲突时按序号裁决，数字小者优先。

## 原则（带优先级）

1. **配对安全优先于连接便利**：首次连接必须人工核对六位码，之后校验已保存的对端公钥；配对私钥由 Windows DPAPI 保护。任何绕过人工核对、静默信任新对端的改动不接受。
2. **更新签名校验不可降级**：安装前核对 Ed25519 签名、目标平台和版本，校验失败不安装；保留上一版可回滚。本地未签名构建不得冒充官方更新。
3. **音频不出局域网、不落盘**：音频不写入文件、不经第三方服务中转；联网只用于检查更新和另行下载驱动。
4. **不替用户做系统级决定**：不在后台安装驱动、不替用户确认管理员权限、不擅自改系统默认播放设备；手动断开同时暂停自动重连，用户意图优先于自动恢复。
5. **回声与双路声音是缺陷**：同一虚拟音频线不得兼作系统声音来源和麦克风接收；采集端点与应用输出不一致时要能定位，不靠用户猜。

## 构建与验证

Windows x64，Rust stable x86_64-pc-windows-msvc 工具链加 Visual Studio C++ 生成工具和 Windows SDK：

```powershell
cargo test --locked --release
cargo build --locked --release
```

普通构建不预下载驱动；离线驱动包走 `./build-release.ps1 -Unsigned`（下载并校验官方压缩包，产物仅本地测试）。发布者操作和设备测试见 MAINTAINING.md。

## 成功标准

已定参数：48 kHz、16 位双声道 PCM、每帧 10 毫秒、每方向约 1.54 Mbit/s；发现 UDP 43867、连接 TCP 43867。

待测（无实测依据，不编造目标值）：端到端延迟、断线重连时限、音质指标。补测时记录设备、网络和采样条件后再定护栏线。

## CI 状态（无 CI，明示理由）

本仓无 .github/workflows：GitHub Actions 为 $0 budget，托管 runner 不可用；
自托管 runner 惯例是每仓专用 label（ci240-linux-<仓名> / ci240-winpub-<短名>），
本仓未在 240 注册专用 runner，不猜 label 硬加。且本仓是 Windows WASAPI 音频工具，
构建需 MSVC 工具链与 Windows SDK、验收需真实音频设备与 VB-CABLE，
Linux runner 覆盖不了。验证以本地 `cargo test --locked --release` 与
MAINTAINING.md 的设备测试为准。将来注册 Windows 专用 runner 后再加 CI。
