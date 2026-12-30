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

1. 在 Cargo.toml 更新版本号，更新 Cargo.lock 和 CHANGELOG.md。使用不带预发布标记的正式版本号。
2. 在持有项目签名私钥的 Windows 用户下，运行 `./build-release.ps1`。脚本检查原版 VB-CABLE 压缩包的摘要、运行单元测试，生成签名程序并再次验签。发布包在 dist 目录。
3. 提交源码和文档，在对应提交上创建同版本标签，例如 `v0.2.0`。在 GitHub 发布正式 Release，上传 `EarLink-Setup.exe` 与 `SHA256SUMS.txt`。更新程序只识别这个固定的安装包文件名。
4. 在未登录环境检查最新版本链接，运行上面的在线验签测试，并在两台电脑中分别验证「检查更新」。

## 签名与密钥

更新包由 Windows PE 程序、产品与平台标记、定长版本字段和 Ed25519 签名组成。客户端限定 HTTPS、目标仓库和安装包大小，下载后及安装前分别验签，拒绝降级和版本不匹配。

`publisher.pub` 只有公钥。私钥由发布者保存在本机 `%LOCALAPPDATA%\EarLink-Publisher\signing.dpapi`，受当前 Windows 用户的 DPAPI 保护。不要提交该文件。单独复制密文到其他账号不能直接恢复私钥。请保留可恢复的 Windows 用户备份。

维护者可以运行 `cargo run --release --locked --example publisher -- verify dist/EarLink-Setup.exe` 离线验签。

派生项目若要建立独立发布渠道，先修改 Cargo.toml 中的仓库地址和 src/update.rs 的 API 地址，再在独立的发布者 Windows 用户下执行 `cargo run --release --locked --example publisher -- init`，将输出的公钥写入 publisher.pub。改换公钥会影响旧客户端信任关系，需要计划迁移。现有项目日常发布不要重新生成密钥。

## 第三方软件

VB-CABLE 基础版由 [VB-Audio](https://www.vb-cable.com/) 发布，为捐赠软件，欢迎支持作者。脚本只使用原始 ZIP 并保留全部文件和协议。更新 ZIP 时需要核对发布方来源，并同步更新 build-release.ps1 和 src/cable.ps1 的固定摘要。
