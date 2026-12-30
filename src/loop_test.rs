use crate::{audio, link::Link, settings::Settings, transport};
use anyhow::{ensure, Result};
use std::{
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{atomic::Ordering::Relaxed, mpsc},
    thread,
    time::{Duration, Instant},
};

const SPEAKERS: &str = "Virtual Speakers (Virtual Speakers for AudioRelay)";

#[test]
#[ignore = "Requires idle AudioRelay virtual endpoints"]
fn microphone_stays_off_until_requested() -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let client = TcpStream::connect(listener.local_addr()?)?;
    let headset = Link::default();
    let worker = headset.clone();
    let mut cfg = Settings {
        headphones: SPEAKERS.into(),
        mic: "Virtual Mic (Virtual Mic for AudioRelay)".into(),
        ..Settings::default()
    };
    let task = thread::spawn(move || {
        worker.test_session(
            &client,
            &mut cfg,
            "headset",
            &transport::generate_key()?,
            SPEAKERS,
        )
    });
    let mut source =
        transport::handshake(listener.accept()?.0, false, &transport::generate_key()?)?;
    source.writer.send(b"source")?;
    ensure!(source.reader.recv()? == b"headset");
    ensure!(source.reader.recv()? == [0]);
    source.writer.send(&[0])?;
    headset.approved.store(true, Relaxed);
    loop {
        let answer = source.reader.recv()?;
        source.writer.send(&[1])?;
        if answer == [1] {
            break;
        }
        ensure!(answer == [0]);
    }
    source.writer.send(b"CABLE Output")?;
    ensure!(source.reader.recv()?.is_empty());
    ensure!(source.reader.recv()? == [0]);
    source.writer.send(&[0; audio::FRAME_LEN * 2])?;
    ensure!(source.reader.recv()? == [0], "麦克风默认应关闭");
    headset.mic.store(true, Relaxed);
    ensure!(source.reader.recv()? == [1]);
    for _ in 0..4 {
        ensure!(source.reader.recv()?.len() == audio::FRAME_LEN * 2);
    }
    headset.mic.store(false, Relaxed);
    let end = Instant::now() + Duration::from_secs(2);
    while source.reader.recv()? != [0] {
        ensure!(Instant::now() < end)
    }
    ensure!(source.reader.recv()? == [0], "关闭后不应继续发送麦克风帧");
    headset.close();
    task.join().unwrap()
}

#[test]
#[ignore = "Requires idle AudioRelay virtual speakers"]
fn pairing_gates_loopback_audio() -> Result<()> {
    // Use an explicit local socket so no discovery or LAN listener is started.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let client = TcpStream::connect(listener.local_addr()?)?;
    let server = listener.accept()?.0;
    drop(listener);
    let source = Link::default();
    let worker = source.clone();
    let mut settings = Settings {
        source: true,
        system: SPEAKERS.into(),
        ..Settings::default()
    };
    let task = thread::spawn(move || {
        let key = transport::generate_key()?;
        worker.test_session(&server, &mut settings, "source", &key, SPEAKERS)
    });

    let result = verify_stream(&client, &source);
    source.close();
    let stopped = task.join().unwrap();
    stopped.and(result)
}

fn verify_stream(socket: &TcpStream, source: &Link) -> Result<()> {
    let mut peer = transport::handshake(socket.try_clone()?, true, &transport::generate_key()?)?;
    peer.writer.send(b"headset")?;
    ensure!(peer.reader.recv()? == b"source");
    ensure!(peer.reader.recv()? == [0]);
    peer.writer.send(&[1])?;

    // Activate WASAPI loopback with synthetic silence on the virtual endpoint only.
    let (tx, rx) = mpsc::sync_channel(6);
    let (errors, failures) = mpsc::channel();
    let _render = audio::playback(SPEAKERS, rx, errors)?;
    for _ in 0..6 {
        tx.send(vec![0; audio::FRAME_LEN])?;
    }

    // Neither side's approval alone may release the audio route or PCM.
    ensure!(peer.reader.recv()? == [0]);
    ensure!(source.status.lock().unwrap().code == peer.code);
    peer.writer.send(&[1])?;
    ensure!(peer.reader.recv()? == [0]);
    source.approved.store(true, Relaxed);
    peer.writer.send(&[0])?;
    for _ in 0..2 {
        ensure!(peer.reader.recv()? == [1]);
        ensure!(source.status.lock().unwrap().phase == "pair");
        peer.writer.send(&[0])?;
    }
    ensure!(peer.reader.recv()? == [1]);
    peer.writer.send(&[1])?;
    peer.writer.send(b"")?;
    ensure!(peer.reader.recv()?.is_empty());
    peer.writer.send(&[0])?;

    let until = Instant::now() + Duration::from_secs(3);
    let mut received = 0;
    while received < 5 && Instant::now() < until {
        let data = peer.reader.recv()?;
        if data != [0] {
            ensure!(data == [0; audio::FRAME_LEN * 2], "未收到完整的静音帧");
            received += 1;
        }
    }
    ensure!(failures.try_recv().is_err());
    ensure!(received == 5, "未收到足够的虚拟设备回环帧");
    let status = source.status.lock().unwrap();
    ensure!(status.phase == "online" && !status.mic && status.code.is_empty());
    Ok(())
}
