use crate::{
    discovery,
    link::{Link, Status},
    settings::{Devices, Settings},
    update::{Updater, RELEASES},
    windows,
};
use anyhow::{ensure, Result};
use serde::Deserialize;
use serde_json::json;
use std::{
    net::Ipv4Addr,
    sync::{atomic::Ordering::Relaxed, mpsc},
    thread,
};

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Command {
    pub action: String,
    pub value: String,
}

pub struct App {
    pub cfg: Settings,
    pub state: Status,
    pub name: String,
    pub startup: bool,
    pub alert: String,
    pub show: bool,
    pub updater: Updater,
    devices: Devices,
    ips: Vec<Ipv4Addr>,
    link: Link,
    searching: Option<(u64, mpsc::Receiver<Result<Vec<(String, Ipv4Addr)>, String>>)>,
    search_gen: u64,
    search_error: String,
    peers: Vec<(String, Ipv4Addr)>,
    installing: Option<mpsc::Receiver<bool>>,
}

impl App {
    pub fn new(source: bool) -> Result<Self> {
        let devices = Devices::read().unwrap_or_default();
        let name = windows::machine_name();
        let cfg = Settings::load(&devices, source)?;
        let mut app = Self {
            cfg,
            devices,
            name,
            ips: discovery::local_ips(),
            startup: windows::autostart(),
            state: Status::default(),
            alert: String::new(),
            show: false,
            updater: Updater::default(),
            link: Link::default(),
            searching: None,
            search_gen: 0,
            search_error: String::new(),
            peers: Vec::new(),
            installing: None,
        };
        app.restart();
        if app.cfg.check_on_start {
            app.updater.check(false, app.cfg.route);
        }
        Ok(app)
    }

    fn restart(&mut self) {
        self.link.close();
        self.link = if self.cfg.active {
            Link::start(
                self.cfg.clone(),
                self.name.clone(),
                self.devices.output_for_call(&self.cfg),
            )
        } else {
            Link::default()
        };
        self.state = Status::default();
    }

    fn search(&mut self) {
        if self.cfg.source || self.cfg.active || self.searching.is_some() {
            return;
        }
        self.search_gen += 1;
        let gen = self.search_gen;
        let (tx, rx) = mpsc::channel();
        self.searching = Some((gen, rx));
        thread::spawn(move || {
            // 发现错误与查无设备分开传递，不折成空列表。
            let _ = tx.send(discovery::search().map_err(|e| format!("{e:#}")));
        });
    }

    // 换角色或开始/停止连接时，旧搜索会话失效，晚到结果不得覆盖新状态。
    fn invalidate_search(&mut self) {
        self.search_gen += 1;
        self.searching = None;
        self.search_error.clear();
        self.peers.clear();
    }

    pub fn update(&mut self) -> Result<()> {
        self.updater.poll();
        if let Some(rx) = &self.installing {
            if let Ok(ok) = rx.try_recv() {
                self.installing = None;
                self.alert = if ok {
                    "请在 VB-CABLE 窗口中完成安装，重启后再连接。"
                } else {
                    "安装程序未启动。可打开官网手动安装，或检查网络后重试。"
                }
                .into();
            }
        }
        if let Some((gen, rx)) = &self.searching {
            if *gen == self.search_gen && !self.cfg.source && !self.cfg.active {
                if let Ok(result) = rx.try_recv() {
                    self.searching = None;
                    match result {
                        Ok(peers) => {
                            self.search_error.clear();
                            self.peers = peers;
                            if self.cfg.peer_key.is_empty() && self.peers.len() == 1 {
                                self.cfg.host = self.peers[0].1.to_string();
                            }
                        }
                        Err(e) => self.search_error = e,
                    }
                }
            } else {
                self.searching = None;
            }
        }
        let next = self.link.status.lock().unwrap().clone();
        if !next.code.is_empty() && self.state.code != next.code {
            self.show = true
        }
        self.state = next;
        let st = &self.state;
        if !st.trusted.is_empty() && !st.peer.is_empty() && st.phase != "pair" {
            if self.cfg.peer_key != st.trusted
                || self.cfg.peer_name != st.peer
                || (!self.cfg.source && st.address != self.cfg.host)
            {
                self.cfg.peer_key = st.trusted.clone();
                self.cfg.peer_name = st.peer.clone();
                if !self.cfg.source {
                    self.cfg.host = st.address.clone()
                }
                self.cfg.save()?;
            }
        }
        Ok(())
    }

    pub fn can_talk(&self) -> bool {
        !self.cfg.source
            && self.state.phase == "online"
            && !self.state.cable.is_empty()
            && self.devices.mic_ready(&self.cfg.mic)
    }
    pub fn handle(&mut self, cmd: Command) -> Result<()> {
        self.alert.clear();
        let value = cmd.value;
        let mut next = self.cfg.clone();
        match cmd.action.as_str() {
            "search" => self.search(),
            "checkUpdate" => {
                if self.updater.phase == "available" || self.updater.phase == "ready" {
                    self.updater.visible = true
                } else {
                    self.updater.check(true, self.cfg.route)
                }
            }
            "dismissUpdate" => self.updater.visible = false,
            "downloadUpdate" => self.updater.fetch(self.cfg.route)?,
            "route" => {
                self.cfg.route = serde_json::from_value(serde_json::Value::String(value))?;
                return self.cfg.save();
            }
            "autoCheck" => {
                self.cfg.check_on_start = !self.cfg.check_on_start;
                return self.cfg.save();
            }
            "releasePage" => {
                std::process::Command::new("explorer.exe")
                    .arg(RELEASES)
                    .spawn()?;
            }
            "ready" | "refresh" => {
                if cmd.action == "ready" && !next.source && !next.active {
                    self.search()
                }
                if self.state.phase == "pair" || self.state.mic {
                    return Ok(());
                }
                let call = self.devices.output_for_call(&next);
                self.devices = Devices::read()?;
                self.ips = discovery::local_ips();
                self.devices.apply_new_devices(&mut next);
                if self.cfg == next
                    && next.active
                    && (cmd.action == "refresh" || call != self.devices.output_for_call(&next))
                {
                    self.restart();
                }
            }
            "source" | "headset" => {
                next.source = cmd.action == "source";
                if next.source != self.cfg.source {
                    next.active = false;
                }
            }
            "start" => {
                if !next.source {
                    if !value.is_empty() {
                        next.host = value.trim().to_owned()
                    }
                    let ip: Ipv4Addr = next
                        .host
                        .parse()
                        .map_err(|_| anyhow::anyhow!("请输入有效的 IPv4 地址"))?;
                    ensure!(
                        ip.is_private() || ip.is_link_local(),
                        "请填写局域网内的 IPv4 地址"
                    );
                    ensure!(!self.ips.contains(&ip), "请输入另一台电脑的地址");
                }
                next.active = true;
            }
            "stop" => next.active = false,
            "forget" => {
                next.active = false;
                next.peer_name.clear();
                next.peer_key.clear();
            }
            "confirm" => {
                let st = self.link.status.lock().unwrap();
                if !st.code.is_empty() && st.code == value {
                    self.link.approved.store(true, Relaxed)
                }
            }
            "talk" => {
                if self.can_talk() {
                    self.link.mic.fetch_xor(true, Relaxed);
                }
            }
            "startup" => {
                windows::set_autostart(!self.startup)?;
                self.startup = windows::autostart();
            }
            "headphones" | "system"
                if value.is_empty() || self.devices.outputs.contains(&value) =>
            {
                if cmd.action == "headphones" {
                    next.headphones = value
                } else {
                    next.system = value
                }
            }
            "mic" if value.is_empty() || self.devices.inputs.contains(&value) => next.mic = value,
            "cable" if value.is_empty() || self.devices.cables.contains(&value) => {
                next.cable_off = value.is_empty();
                next.cable = value
            }
            "bluetooth" => {
                std::process::Command::new("explorer.exe")
                    .arg("ms-settings:bluetooth")
                    .spawn()?;
            }
            "driver" => {
                std::process::Command::new("explorer.exe")
                    .arg("https://vb-audio.com/Cable/")
                    .spawn()?;
            }
            "installCable"
                if self.cfg.source
                    && self.devices.cables.is_empty()
                    && self.installing.is_none() =>
            {
                let (tx, rx) = mpsc::channel();
                self.installing = Some(rx);
                thread::spawn(move || {
                    use std::os::windows::process::CommandExt;
                    let system =
                        std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
                    let ps = std::path::PathBuf::from(system)
                        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
                    let mut installer = std::process::Command::new(ps);
                    #[cfg(bundled_cable)]
                    {
                        let Ok(base) = crate::settings::dir() else {
                            let _ = tx.send(false);
                            return;
                        };
                        let file = base.join("VBCABLE_Driver_Pack46.zip");
                        if std::fs::write(
                            &file,
                            include_bytes!("../vendor/VBCABLE_Driver_Pack46.zip"),
                        )
                        .is_err()
                        {
                            let _ = tx.send(false);
                            return;
                        }
                        installer.env("EARLINK_VB_ZIP", &file);
                    }
                    let ok = installer
                        .args([
                            "-NoProfile",
                            "-NonInteractive",
                            "-Command",
                            include_str!("cable.ps1"),
                        ])
                        .creation_flags(0x08000000)
                        .status()
                        .is_ok_and(|s| s.success());
                    let _ = tx.send(ok);
                });
            }
            "sound" => {
                std::process::Command::new("explorer.exe")
                    .arg("ms-settings:sound")
                    .spawn()?;
            }
            _ => (),
        }
        if self.cfg != next {
            let resume_search = self.cfg.source != next.source || self.cfg.active != next.active;
            self.cfg = next;
            self.restart();
            if resume_search {
                self.invalidate_search();
                self.search();
            }
            self.cfg.save()?;
        }
        Ok(())
    }

    pub fn dispatch(&mut self, command: Command) {
        if let Err(e) = self.handle(command) {
            self.alert = format!("{e:#}")
        }
    }

    pub fn view(&self) -> String {
        let c = &self.cfg;
        json!({
            "source":c.source,"active":c.active,"host":c.host,"headphones":c.headphones,
            "mic":c.mic,"system":c.system,"cable":c.cable,"peer":c.peer_name,"name":self.name,
            "devices":self.devices,"state":self.state,"startup":self.startup,"alert":self.alert,
            "ips":self.ips,"peers":self.peers,"searching":self.searching.is_some(),"searchError":self.search_error,
            "micReady":self.devices.mic_ready(&c.mic),"confirmed":self.link.approved.load(Relaxed),
            "installing":self.installing.is_some(),
            "version":crate::package::CURRENT,"update":self.updater,"autoCheck":c.check_on_start,
            "bundledCable":cfg!(bundled_cable),"route":c.route,
            "seconds":self.state.since.map_or(0,|s|s.elapsed().as_secs())
        })
        .to_string()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.link.close()
    }
}
