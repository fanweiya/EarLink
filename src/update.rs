use crate::{
    package::{self, stable_version, CURRENT},
    settings,
};
use anyhow::{bail, ensure, Context, Result};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, process::Command, sync::mpsc, thread, time::Duration};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
const API: &str = "https://api.github.com/repos/fanweiya/EarLink/releases/latest";
const ASSET: &str = "EarLink-Setup.exe";
const COM: &str = "https://gh-proxy.com/";
const ORG: &str = "https://gh-proxy.org/";
const DIRECT: &str = "";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    #[default]
    Com,
    Org,
    Direct,
}

impl Route {
    // Ask GitHub for fresh metadata first. Mirror only public, fixed release URLs.
    fn sources(self, metadata: bool) -> &'static [&'static str] {
        match (self, metadata) {
            (Self::Direct, _) => &[DIRECT],
            (Self::Com, true) => &[DIRECT, COM, ORG],
            (Self::Org, true) => &[DIRECT, ORG, COM],
            (Self::Com, false) => &[COM, ORG, DIRECT],
            (Self::Org, false) => &[ORG, COM, DIRECT],
        }
    }
    fn attempt<T>(
        self,
        origin: &str,
        metadata: bool,
        mut request: impl FnMut(&str) -> Result<T>,
    ) -> Result<T> {
        let mut last = None;
        for base in self.sources(metadata) {
            match request(&format!("{base}{origin}")) {
                Ok(data) => return Ok(data),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap()).context("可用的更新线路均未成功")
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: usize,
}

fn parse_release(bytes: &[u8]) -> Result<Version> {
    let release: Release = serde_json::from_slice(bytes).context("版本信息格式不正确")?;
    ensure!(!release.draft && !release.prerelease, "暂时没有正式版");
    let version = stable_version(
        release
            .tag_name
            .strip_prefix('v')
            .context("版本号缺少 v 前缀")?,
    )?;
    ensure!(
        release
            .assets
            .iter()
            .any(|a| a.name == ASSET && (1..=package::MAX_SIZE).contains(&a.size)),
        "正式版缺少适用的 Windows 安装包"
    );
    Ok(version)
}

fn get(url: &str, limit: usize, seconds: u64) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent(concat!("EarLink/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .https_only(true)
        .max_redirects(5)
        .build()
        .into();
    let mut response = match agent.get(url).call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) => bail!("未找到公开的正式版或安装包，请稍后再试"),
        Err(ureq::Error::StatusCode(403 | 429)) => bail!("GitHub 暂时限制了请求，请稍后再试"),
        Err(e) => return Err(e).context("连接 GitHub 失败，请检查网络"),
    };
    ensure!(response.status().as_u16() == 200, "GitHub 未返回完整内容");
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit as u64)
        .read_to_vec()?)
}

fn latest(route: Route) -> Result<Version> {
    route.attempt(API, true, |url| parse_release(&get(url, 1024 * 1024, 12)?))
}

fn asset_url(version: &Version) -> String {
    format!(
        "{}/releases/download/v{version}/{ASSET}",
        env!("CARGO_PKG_REPOSITORY")
    )
}

fn fetch_verified(
    version: &Version,
    route: Route,
    mut request: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    route.attempt(&asset_url(version), false, |url| {
        let bytes = request(url)?;
        package::verify_update(&bytes, version)?;
        Ok(bytes)
    })
}

fn stage_path() -> Result<PathBuf> {
    Ok(settings::dir()?.join("EarLink-Update.exe"))
}

fn stage(version: &Version, route: Route) -> Result<()> {
    let bytes = fetch_verified(version, route, |url| get(url, package::MAX_SIZE, 75))?;
    let path = stage_path()?;
    let temp = path.with_extension("part");
    fs::write(&temp, bytes)?;
    fs::rename(temp, path)?;
    Ok(())
}

enum Event {
    Latest(Version),
    Ready,
}

#[derive(Serialize)]
pub struct Updater {
    pub phase: &'static str,
    message: String,
    version: String,
    pub visible: bool,
    #[serde(skip)]
    pending: Option<mpsc::Receiver<Result<Event>>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            phase: "idle",
            message: String::new(),
            version: String::new(),
            visible: false,
            pending: None,
        }
    }
}

impl Updater {
    fn spawn(
        &mut self,
        phase: &'static str,
        message: &str,
        run: impl FnOnce() -> Result<Event> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.phase = phase;
        self.message = message.into();
        self.pending = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(run());
        });
    }

    pub fn check(&mut self, visible: bool, route: Route) {
        self.visible = visible;
        if self.pending.is_some() || self.phase == "ready" {
            return;
        }
        self.version.clear();
        self.spawn(
            "checking",
            "正在查询 GitHub 最新正式版…",
            move || latest(route).map(Event::Latest),
        );
    }

    pub fn fetch(&mut self, route: Route) -> Result<()> {
        ensure!(self.phase == "available", "请先检查更新");
        let v = stable_version(&self.version)?;
        self.spawn(
            "downloading",
            "正在下载并验证安装包签名…",
            move || {
                stage(&v, route)?;
                Ok(Event::Ready)
            },
        );
        Ok(())
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        let event = match rx.try_recv() {
            Ok(event) => event,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("检查中断，请重试")),
        };
        self.pending = None;
        self.finish(event);
    }

    fn finish(&mut self, event: Result<Event>) {
        match event {
            Ok(Event::Latest(v)) if v > stable_version(CURRENT).unwrap() => {
                self.phase = "available";
                self.version = v.to_string();
                self.message = format!("发现新版 v{v}，可下载后再决定何时重启。");
            }
            Ok(Event::Latest(_)) => {
                self.phase = "current";
                self.message = "已经是最新正式版。".into();
            }
            Ok(Event::Ready) => {
                self.phase = "ready";
                self.message = format!(
                    "v{} 已通过签名验证。重启时音频会短暂中断，配对和设置将保留。",
                    self.version
                );
            }
            Err(e) => self.error(&e),
        }
    }

    pub fn error(&mut self, e: &anyhow::Error) {
        self.phase = "error";
        self.message = format!("{e:#}").chars().take(190).collect();
    }

    pub fn install(&self) -> Result<()> {
        ensure!(self.phase == "ready", "请先下载更新");
        let path = stage_path()?;
        let version = stable_version(&self.version)?;
        package::verify_update(&fs::read(&path)?, &version)?;
        Command::new(path)
            .arg("--apply-update")
            .spawn()
            .context("无法启动更新程序")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(tag: &str) -> Vec<u8> {
        serde_json::to_vec(
            &serde_json::json!({"tag_name":tag,"draft":false,"prerelease":false,
            "assets":[{"name":ASSET,"size":3000}]}),
        )
        .unwrap()
    }

    #[test]
    fn github_response_is_treated_as_data() {
        assert_eq!(
            parse_release(&release("v1.10.4")).unwrap(),
            Version::new(1, 10, 4)
        );
        for tag in ["v1.2.3-rc.1", "v1.2.3/other", "invalid", "v1.2.3+untrusted"] {
            assert!(parse_release(&release(tag)).is_err());
        }
        for (field, value) in [
            ("draft", serde_json::json!(true)),
            ("prerelease", serde_json::json!(true)),
            ("assets", serde_json::json!([])),
        ] {
            let mut v: serde_json::Value = serde_json::from_slice(&release("v1.2.3")).unwrap();
            v[field] = value;
            assert!(parse_release(&serde_json::to_vec(&v).unwrap()).is_err());
        }
    }

    #[test]
    fn version_check_and_confirmation_are_separate() {
        let mut up = Updater::default();
        up.finish(Ok(Event::Latest(stable_version(CURRENT).unwrap())));
        assert_eq!(up.phase, "current");
        assert!(up.fetch(Route::Com).is_err());
        up.finish(Ok(Event::Latest(Version::new(999, 0, 0))));
        assert_eq!(up.phase, "available");
        assert!(up.install().is_err());
        up.finish(Err(anyhow::anyhow!("offline")));
        assert_eq!(up.phase, "error");
    }

    #[test]
    fn proxy_order_fallback_and_direct_only() {
        let mut visits = vec![];
        let url = asset_url(&Version::new(1, 2, 3));
        let payload = Route::Com
            .attempt(&url, false, |candidate| {
                visits.push(candidate.to_owned());
                if candidate.starts_with(COM) {
                    bail!("timeout")
                }
                Ok(7)
            })
            .unwrap();
        assert_eq!(payload, 7);
        assert_eq!(visits, [format!("{COM}{url}"), format!("{ORG}{url}")]);
        assert_eq!(Route::Org.sources(false), [ORG, COM, DIRECT]);
        assert_eq!(Route::Com.sources(true), [DIRECT, COM, ORG]);
        assert_eq!(Route::Direct.sources(false), [DIRECT]);
        assert_eq!(Route::Direct.sources(true), [DIRECT]);
    }

    #[test]
    fn unverified_mirror_downloads_never_reach_disk() {
        let mut attempts = 0;
        let result = fetch_verified(&Version::new(999, 0, 0), Route::Org, |_| {
            attempts += 1;
            Ok(b"<html>not an update</html>".to_vec())
        });
        assert!(result.is_err());
        assert_eq!(attempts, 3);
    }

    #[test]
    #[ignore = "Requires network access for a public GitHub release fixture"]
    fn live_mirrors_match_direct_downloads() -> Result<()> {
        let url = "https://github.com/cli/cli/releases/download/v2.108.0/gh_2.108.0_checksums.txt";
        let bytes = get(url, 131072, 20)?;
        ensure!(bytes.len() > 256 && bytes.windows(7).any(|w| w == b"windows"));
        for prefix in [COM, ORG] {
            ensure!(
                bytes == get(&format!("{prefix}{url}"), 131072, 20)?,
                "{prefix} 返回不同文件"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires a published GitHub release"]
    fn live_release_is_authentic() -> Result<()> {
        let latest = latest(Route::Direct)?;
        let url = asset_url(&latest);
        for prefix in [DIRECT, COM, ORG] {
            let bytes = get(&format!("{prefix}{url}"), package::MAX_SIZE, 75)?;
            ensure!(package::verify(&bytes)? == latest);
        }
        Ok(())
    }
}
