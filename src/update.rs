use crate::{
    package::{self, stable_version, CURRENT},
    settings,
};
use anyhow::{bail, ensure, Context, Result};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, process::Command, sync::mpsc, thread, time::Duration};

pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
const API: &str = "https://api.github.com/repos/fanweiya/EarLink/releases/latest";
const ASSET: &str = "EarLink-Setup.exe";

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
        .user_agent(concat!("EarLink/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(Duration::from_secs(seconds)))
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

fn latest() -> Result<Version> {
    parse_release(&get(API, 1024 * 1024, 18)?)
}

fn download(version: &Version) -> Result<Vec<u8>> {
    let url = format!(
        "{}/releases/download/v{version}/{ASSET}",
        env!("CARGO_PKG_REPOSITORY")
    );
    get(&url, package::MAX_SIZE, 120)
}

fn stage_path() -> Result<PathBuf> {
    Ok(settings::dir()?.join("EarLink-Update.exe"))
}

fn stage(version: &Version) -> Result<()> {
    let bytes = download(version)?;
    package::verify_update(&bytes, version)?;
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

    pub fn check(&mut self, visible: bool) {
        self.visible = visible;
        if self.pending.is_some() || self.phase == "ready" {
            return;
        }
        self.version.clear();
        self.spawn("checking", "正在查询 GitHub 最新正式版…", || {
            latest().map(Event::Latest)
        });
    }

    pub fn fetch(&mut self) -> Result<()> {
        ensure!(self.phase == "available", "请先检查更新");
        let v = stable_version(&self.version)?;
        self.spawn(
            "downloading",
            "正在下载并验证安装包签名…",
            move || {
                stage(&v)?;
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
        assert!(up.fetch().is_err());
        up.finish(Ok(Event::Latest(Version::new(999, 0, 0))));
        assert_eq!(up.phase, "available");
        assert!(up.install().is_err());
        up.finish(Err(anyhow::anyhow!("offline")));
        assert_eq!(up.phase, "error");
    }

    #[test]
    #[ignore = "Requires a published GitHub release"]
    fn live_release_is_authentic() -> Result<()> {
        let latest = latest()?;
        ensure!(package::verify(&download(&latest)?)? == latest);
        Ok(())
    }
}
