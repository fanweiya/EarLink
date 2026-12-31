use crate::{
    audio::{self, Frame, FRAME_LEN},
    discovery::{self, PORT},
    settings::{cable_mic, Settings},
    transport, windows,
};
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use std::{
    io::ErrorKind,
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Clone, Serialize)]
pub struct Status {
    pub phase: &'static str,
    pub detail: String,
    pub peer: String,
    pub address: String,
    pub code: String,
    pub cable: String,
    pub warning: String,
    pub mic: bool,
    pub system_peak: u16,
    pub mic_peak: u16,
    #[serde(skip)]
    pub trusted: String,
    #[serde(skip)]
    pub since: Option<Instant>,
}

#[derive(Default, Clone)]
pub struct Link {
    pub status: Arc<Mutex<Status>>,
    pub approved: Arc<AtomicBool>,
    pub mic: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Link {
    pub fn close(&self) {
        self.stop.store(true, Relaxed);
        self.mic.store(false, Relaxed);
    }
    fn set(&self, phase: &'static str, detail: impl Into<String>) {
        let mut status = self.status.lock().unwrap();
        *status = Status {
            phase,
            detail: detail.into(),
            trusted: status.trusted.clone(),
            ..Status::default()
        };
    }
    fn running(&self) -> bool {
        !self.stop.load(Relaxed)
    }
    fn delay(&self, ms: u64) {
        for _ in 0..ms.div_ceil(50) {
            if !self.running() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn start(settings: Settings, name: String, call_output: String) -> Self {
        let link = Link::default();
        let worker = link.clone();
        thread::spawn(move || {
            if let Err(err) = worker.run(settings, name, call_output) {
                worker.set("error", format!("{err:#}"));
            }
        });
        link
    }

    fn run(&self, mut cfg: Settings, name: String, call: String) -> Result<()> {
        let key = windows::unprotect(&cfg.identity)?;
        let listener = if cfg.source {
            let stop = self.stop.clone();
            let label = name.clone();
            thread::spawn(move || {
                while !stop.load(Relaxed)
                    && discovery::advertise(label.clone(), stop.clone()).is_err()
                {
                    thread::sleep(Duration::from_secs(2));
                }
            });
            Some(listen(self)?)
        } else {
            None
        };

        let mut host = cfg.host.parse::<Ipv4Addr>().ok();
        let mut retries = 0;
        while self.running() {
            let stream = if let Some(socket) = &listener {
                self.set("waiting", "等待耳机电脑连接");
                loop {
                    if !self.running() {
                        return Ok(());
                    }
                    match socket.accept() {
                        Ok((client, addr)) => {
                            if matches!(addr.ip(),std::net::IpAddr::V4(v4) if discovery::lan(v4)) {
                                break client;
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => self.delay(100),
                        Err(e) => return Err(e.into()),
                    }
                }
            } else {
                if retries % 3 == 1 && !cfg.peer_key.is_empty() {
                    let target = &cfg.peer_name;
                    match discovery::search() {
                        Ok(peers) => {
                            if let Some((_, ip)) = peers
                                .into_iter()
                                .find(|(n, _)| n.eq_ignore_ascii_case(target))
                            {
                                host = Some(ip);
                            }
                        }
                        Err(e) => {
                            self.set("retry", format!("查找发声电脑失败：{e:#}。正在重试…"));
                            retries += 1;
                            self.delay(2800);
                            continue;
                        }
                    }
                }
                let ip = host.context("请输入发声电脑的 IPv4 地址")?;
                if !self.running() {
                    break;
                }
                self.set("connecting", format!("正在连接 {ip}"));
                match TcpStream::connect_timeout(&(ip, PORT).into(), Duration::from_millis(1800)) {
                    Ok(s) => s,
                    Err(_) => {
                        self.set(
                            "retry",
                            format!("暂时无法连接 {ip}，请确认对方已开启共享。正在重试…"),
                        );
                        retries += 1;
                        self.delay(2800);
                        continue;
                    }
                }
            };
            if !self.running() {
                break;
            }
            self.approved.store(false, Relaxed);
            let result = self.session(&stream, &mut cfg, &name, &key, &call);
            let _ = stream.shutdown(Shutdown::Both);
            self.mic.store(false, Relaxed);
            if let Err(err) = result {
                self.set("retry", format!("{err:#}"));
                retries += 1;
                self.delay(if cfg.source { 1500 } else { 3200 });
            }
        }
        Ok(())
    }

    fn session(
        &self,
        socket: &TcpStream,
        cfg: &mut Settings,
        name: &str,
        key: &str,
        call: &str,
    ) -> Result<()> {
        let mut conn = transport::handshake(socket.try_clone()?, !cfg.source, key)
            .context("建立加密连接失败")?;
        ensure!(
            cfg.peer_key.is_empty() || cfg.peer_key == conn.peer_key,
            "对方身份已变化，已拒绝连接。更换电脑时请先解除配对"
        );
        conn.writer.send(name.as_bytes())?;
        let peer = String::from_utf8(conn.reader.recv()?)?;
        ensure!(
            !peer.is_empty() && peer.len() <= 96 && !peer.chars().any(char::is_control),
            "无效的电脑名称"
        );
        // Both screens must show the code when either side forgot the pairing.
        let saved = !cfg.peer_key.is_empty();
        conn.writer.send(&[saved as u8])?;
        let response = conn.reader.recv()?;
        ensure!(matches!(response.as_slice(), [0] | [1]), "无法读取配对状态");
        let known = saved && response == [1];
        let address = socket.peer_addr()?.ip().to_string();
        {
            let mut status = self.status.lock().unwrap();
            status.phase = "pair";
            status.peer = peer.clone();
            status.address = address;
            if !known {
                status.code = conn.code.clone()
            }
        }
        self.confirm(&mut conn, known)?;
        ensure!(self.running(), "连接已取消");
        cfg.peer_key = conn.peer_key;
        cfg.peer_name = peer;
        {
            let mut status = self.status.lock().unwrap();
            status.code.clear();
            status.trusted = cfg.peer_key.clone();
            status.phase = "opening";
        }
        self.stream(conn.reader, conn.writer, cfg, call)
    }

    fn confirm(&self, conn: &mut transport::Connection, known: bool) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(120);
        while self.running() && Instant::now() < deadline {
            let yes = known || self.approved.load(Relaxed);
            conn.writer.send(&[yes as u8])?;
            let reply = conn.reader.recv()?;
            ensure!(matches!(reply.as_slice(), [0] | [1]), "无法确认配对");
            if yes && reply == [1] {
                return Ok(());
            }
            self.delay(150);
        }
        bail!("配对超时，请重新核对")
    }
}

fn listen(link: &Link) -> Result<TcpListener> {
    loop {
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
            Ok(s) => {
                s.set_nonblocking(true)?;
                return Ok(s);
            }
            Err(e) if link.running() => {
                link.set("error", format!("共享端口 {PORT} 不可用，正在重试。{e}"));
                link.delay(1500)
            }
            Err(e) => return Err(e.into()),
        }
    }
}

// Control packets are shorter than any audio frame.
const QUIET: &[u8] = &[0];
const TALKING: &[u8] = &[1];

fn encode(frame: &[i16]) -> Vec<u8> {
    frame.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn decode(data: &[u8]) -> Result<Frame> {
    ensure!(data.len() == FRAME_LEN * 2, "音频数据长度错误");
    Ok(data
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect())
}

fn peak(frame: &[i16]) -> u16 {
    frame.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

fn microphone_sink(
    cfg: &Settings,
    rx: mpsc::Receiver<Frame>,
    errors: mpsc::Sender<String>,
) -> Result<(cpal::Stream, &'static str)> {
    let label = cable_mic(&cfg.cable).context("未选择虚拟音频线，只传送系统声音")?;
    let source = if cfg.system.is_empty() {
        audio::default_output_name().context("未找到默认播放设备")?
    } else {
        cfg.system.clone()
    };
    ensure!(
        source != cfg.cable,
        "系统播放与麦克风回传不能使用同一设备，请更换系统播放设备"
    );
    Ok((audio::playback(&cfg.cable, rx, errors)?, label))
}

impl Link {
    fn stream(
        &self,
        mut reader: transport::Reader,
        mut writer: transport::Writer,
        cfg: &Settings,
        call: &str,
    ) -> Result<()> {
        let (errors, error_rx) = mpsc::channel();
        let (tx, mut audio_rx) = mpsc::sync_channel(6);
        let mut capture = None;
        let mut output = None;
        let mut playback_tx = None;
        let mut label = "";
        if cfg.source {
            capture = Some(
                audio::capture(&cfg.system, true, tx, errors.clone())
                    .context("系统声音采集失败")?,
            );
            let (sink, rx) = mpsc::sync_channel(6);
            match microphone_sink(cfg, rx, errors.clone()) {
                Ok((stream, name)) => {
                    output = Some(stream);
                    playback_tx = Some(sink);
                    label = name;
                }
                Err(e) => self.status.lock().unwrap().warning = format!("{e:#}"),
            }
        }
        writer.send(label.as_bytes())?;
        let remote = String::from_utf8(reader.recv()?)?;
        ensure!(
            remote.len() <= 96 && !remote.chars().any(char::is_control),
            "无效的音频路由"
        );
        let cable = if cfg.source { label.to_owned() } else { remote };
        let mut talking = false;
        let mut last_flag = None;
        let (inbox, network) = mpsc::sync_channel(8);
        thread::spawn(move || {
            while let Ok(data) = reader.recv() {
                if inbox.send(data).is_err() {
                    break;
                }
            }
        });
        let mut last = Instant::now();
        let mut last_meter = last;
        let (mut incoming, mut outgoing) = (0, 0);
        while self.running() {
            if let Ok(err) = error_rx.try_recv() {
                bail!("{err}")
            }
            if !cfg.source {
                let enabled = !cable.is_empty() && self.mic.load(Relaxed);
                if output.is_none() || enabled != talking {
                    capture.take();
                    output.take();
                    let (tx, rx) = mpsc::sync_channel(6);
                    audio_rx = rx;
                    if enabled {
                        match audio::capture(&cfg.mic, false, tx, errors.clone()) {
                            Ok(mic) => capture = Some(mic),
                            Err(e) => {
                                self.mic.store(false, Relaxed);
                                self.status.lock().unwrap().warning =
                                    format!("麦克风打开失败，{e:#}");
                                continue;
                            }
                        }
                    }
                    talking = enabled;
                    let (sink, rx) = mpsc::sync_channel(6);
                    let name = if talking { call } else { &cfg.headphones };
                    output = Some(
                        audio::playback(name, rx, errors.clone()).context("无法播放对方声音")?,
                    );
                    playback_tx = Some(sink);
                }
            }
            if last_flag != Some(talking) || last.elapsed() >= Duration::from_millis(900) {
                writer.send(if talking { TALKING } else { QUIET })?;
                last = Instant::now();
                last_flag = Some(talking);
                let mut status = self.status.lock().unwrap();
                status.phase = "online";
                status.since.get_or_insert_with(Instant::now);
                status.cable = cable.clone();
                status.mic = talking;
                if talking {
                    status.warning.clear()
                }
            }
            if capture.is_some() {
                for f in audio_rx.try_iter().take(6) {
                    outgoing = outgoing.max(peak(&f));
                    writer.send(&encode(&f))?;
                }
            }
            match network.recv_timeout(Duration::from_millis(4)) {
                Ok(data) if data == QUIET || data == TALKING => {
                    if cfg.source {
                        talking = data == TALKING && !cable.is_empty()
                    }
                }
                Ok(data) => {
                    let frame = decode(&data)?;
                    if !cfg.source || talking {
                        incoming = incoming.max(peak(&frame));
                        if let Some(tx) = &playback_tx {
                            let _ = tx.try_send(frame);
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("对方已断开，将自动重连"),
            }
            if last_meter.elapsed() > Duration::from_millis(200) {
                let mut status = self.status.lock().unwrap();
                (status.system_peak, status.mic_peak) = if cfg.source {
                    (outgoing, incoming)
                } else {
                    (incoming, outgoing)
                };
                (incoming, outgoing) = (0, 0);
                last_meter = Instant::now();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_round_trip() {
        let frame = [i16::MIN, i16::MAX, 0, -11].repeat(FRAME_LEN / 4);
        assert_eq!(peak(&frame), 32768);
        assert_eq!(decode(&encode(&frame)).unwrap(), frame);
        assert!(decode(&[0; 128]).is_err());
    }
}

#[cfg(test)]
impl Link {
    pub(crate) fn test_session(
        &self,
        socket: &TcpStream,
        settings: &mut Settings,
        name: &str,
        key: &str,
        call: &str,
    ) -> Result<()> {
        self.session(socket, settings, name, key, call)
    }
}
