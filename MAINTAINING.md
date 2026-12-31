# 维护与发布

## 验证

```powershell
cargo fmt --check
cargo test --release --locked
```

以下测试依赖真实设备或网络，默认不运行。音频集成测试会打开本机设备，运行前应确认相关虚拟设备处于空闲状态。网络测试会分别访问 GitHub、gh-proxy.com 和 gh-proxy.org，先对比同一份公开文件，再验证已上线的 EarLink 正式版签名。

```powershell
cargo test --release --locked wasapi_loopback -- --ignored
cargo test --release --locked loop_test -- --ignored --test-threads=1
cargo test --release --locked live_discovery -- --ignored --nocapture
cargo test --release --locked live_mirrors_match_direct_downloads -- --ignored
cargo test --release --locked live_release_is_authentic -- --ignored
```

`live_discovery` 需要同一局域网内至少有一台其他电脑已开启 EarLink 共享。独立的 `virtual_path` 用于诊断 AudioRelay 虚拟扬声器和虚拟麦克风之间是否直接互通。它会向指定的虚拟端点发送低电平测试信号。即使该诊断不通过，EarLink 的 VB-CABLE 路由也可以正常使用。

## 发布步骤

本地试包显式运行 `./build-release.ps1 -Unsigned`，产物为 `dist/EarLink-local.exe`。省略模式、同时指定两种模式或在 CI 中要求本地签名都会在下载和编译前停止。请从仓库当前 `main` 读取工作流与维护指南，源码压缩包仅代表归档时的提交。

1. 在 Cargo.toml 更新版本号，更新 Cargo.lock 和 CHANGELOG.md。使用不带预发布标记的正式版本号。
2. 把源码和文档提交到 main，等待 CI 通过。在 Actions 手动运行 Signed EarLink release 可验证完整打包，手动运行不会签名或发布。常规检查及打包优先使用 GitHub 托管 Windows，任务分配前明确耗尽额度时才允许 240 构建。拉取请求只使用托管 Runner。测试失败、付款问题或原因不明确会阻止后续发布。
3. 确认签名环境已配置。给 main 当前提交推送与源码版本一致的正式标签，例如 `v0.2.0`。Windows 构建校验 VB-CABLE 官方压缩包并执行测试。GitHub 托管的独立 Ubuntu 任务签名和验签。通过后，发布任务仅上传 `EarLink-Setup.exe` 与 `SHA256SUMS.txt`。重试时重新运行所有任务，确保使用同一次构建。
4. 在未登录环境检查最新版本链接，运行上面的在线验签测试，并在两台电脑中分别验证「检查更新」。

## 签名与密钥

首次配置时，在原发布者 Windows 账户登录 GitHub CLI，确认有管理 `fanweiya/EarLink` 环境密钥的权限。仓库环境 `update-signing` 只允许 `v*` 标签部署。执行以下命令一次即可。

```powershell
cargo run --release --locked --example publisher -- configure-ci
gh secret list --repo fanweiya/EarLink --env update-signing
```

工具用当前用户的 DPAPI 读取原有密钥，核对 `publisher.pub`，通过标准输入交给 GitHub CLI 加密设置环境密钥 `EARLINK_SIGNING_SEED_HEX`。保留 Windows 原件。密钥缺失、与公钥不符或验签失败都会阻止发布。请勿在命令行、日志或聊天中粘贴私钥。已配置的项目日常发布无需重新配置密钥。仅在明确需要离线签名时，由原发布账户执行 `./build-release.ps1 -SignLocally`。该命令不会发布到 GitHub。

更新包由 Windows PE 程序、产品与平台标记、定长版本字段和 Ed25519 签名组成。客户端限定 HTTPS、目标仓库和安装包大小，下载后及安装前分别验签，拒绝降级和版本不匹配。

`publisher.pub` 只有公钥。私钥由发布者保存在本机 `%LOCALAPPDATA%\EarLink-Publisher\signing.dpapi`，受当前 Windows 用户的 DPAPI 保护。不要提交该文件。单独复制密文到其他账号不能直接恢复私钥。请保留可恢复的 Windows 用户备份。

维护者可以运行 `cargo run --release --locked --example publisher -- verify dist/EarLink-Setup.exe` 离线验签。

派生项目若要建立独立发布渠道，先修改 Cargo.toml 中的仓库地址和 src/update.rs 的 API 地址，再在独立的发布者 Windows 用户下执行 `cargo run --release --locked --example publisher -- init`，将输出的公钥写入 publisher.pub。改换公钥会影响旧客户端信任关系，需要计划迁移。现有项目日常发布不要重新生成密钥。

## 第三方软件

VB-CABLE 基础版由 [VB-Audio](https://www.vb-cable.com/) 发布，为捐赠软件，欢迎支持作者。脚本只使用原始 ZIP 并保留全部文件和协议。更新 ZIP 时需要核对发布方来源，并同步更新 build-release.ps1 和 src/cable.ps1 的固定摘要。
