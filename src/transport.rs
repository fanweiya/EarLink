use anyhow::{anyhow, ensure, Context, Result};
use snow::{Builder, TransportState};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
    time::Duration,
};

const NOISE: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"EarLink/audio/v1";
const MAX_FRAME: usize = 4096;
const TAG: usize = 16;
const HEADER: usize = 2;

pub struct Connection {
    pub peer_key: String,
    pub code: String,
    pub reader: Reader,
    pub writer: Writer,
}

pub struct Reader {
    socket: TcpStream,
    state: Arc<Mutex<TransportState>>,
}

pub struct Writer {
    socket: TcpStream,
    state: Arc<Mutex<TransportState>>,
}

pub fn generate_key() -> Result<String> {
    let pair = Builder::new(NOISE.parse()?).generate_keypair()?;
    Ok(hex::encode(pair.private))
}

// The caller must verify the peer key or confirm the code before sharing audio.
pub fn handshake(mut socket: TcpStream, initiator: bool, private_key: &str) -> Result<Connection> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;

    let mut key = [0u8; 32];
    hex::decode_to_slice(private_key, &mut key).context("本机配对密钥格式错误")?;
    let builder = Builder::new(NOISE.parse()?)
        .prologue(PROLOGUE)
        .local_private_key(&key);
    let mut session = if initiator {
        builder.build_initiator()?
    } else {
        builder.build_responder()?
    };

    let mut packet = [0u8; HEADER + 128];
    while !session.is_handshake_finished() {
        if session.is_my_turn() {
            let n = session.write_message(&[], &mut packet[HEADER..])?;
            write_packet(&mut socket, &mut packet[..HEADER + n])?;
        } else {
            let n = read_packet(&mut socket, &mut packet[HEADER..])?;
            let size = session.read_message(&packet[HEADER..HEADER + n], &mut [0u8; 128])?;
            ensure!(size == 0, "不支持的配对消息");
        }
    }

    let peer_key = hex::encode(session.get_remote_static().context("未收到对方设备密钥")?);
    let prefix = u32::from_be_bytes(session.get_handshake_hash()[..4].try_into()?);
    let code = format!("{:06}", prefix % 1_000_000);
    let state = Arc::new(Mutex::new(session.into_transport_mode()?));
    Ok(Connection {
        peer_key,
        code,
        reader: Reader {
            socket: socket.try_clone()?,
            state: Arc::clone(&state),
        },
        writer: Writer { socket, state },
    })
}

// A two-byte big-endian length precedes each Noise message on the TCP stream.
fn read_packet(socket: &mut TcpStream, buffer: &mut [u8]) -> Result<usize> {
    let mut header = [0u8; HEADER];
    socket.read_exact(&mut header)?;
    let n = u16::from_be_bytes(header) as usize;
    ensure!((1..=buffer.len()).contains(&n), "收到无效的数据帧长度");
    socket.read_exact(&mut buffer[..n])?;
    Ok(n)
}

fn write_packet(socket: &mut TcpStream, packet: &mut [u8]) -> Result<()> {
    let n = u16::try_from(packet.len() - HEADER)?;
    packet[..HEADER].copy_from_slice(&n.to_be_bytes());
    socket.write_all(packet)?;
    Ok(())
}

impl Reader {
    pub fn recv(&mut self) -> Result<Vec<u8>> {
        let mut packet = [0u8; MAX_FRAME + TAG];
        let n = read_packet(&mut self.socket, &mut packet)?;
        ensure!(n >= TAG, "收到不完整的加密帧");
        let mut data = vec![0; n - TAG];
        let size = self
            .state
            .lock()
            .map_err(|_| anyhow!("连接状态异常"))?
            .read_message(&packet[..n], &mut data)?;
        data.truncate(size);
        Ok(data)
    }
}

impl Writer {
    pub fn send(&mut self, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= MAX_FRAME, "发送数据帧过大");
        let mut packet = [0u8; HEADER + MAX_FRAME + TAG];
        let n = self
            .state
            .lock()
            .map_err(|_| anyhow!("连接状态异常"))?
            .write_message(data, &mut packet[HEADER..])?;
        write_packet(&mut self.socket, &mut packet[..HEADER + n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    fn pair(client_key: &str, server_key: &str) -> Result<(Connection, Connection)> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let socket = TcpStream::connect(listener.local_addr()?)?;
        thread::scope(|scope| {
            let responder = scope.spawn(|| handshake(listener.accept()?.0, false, server_key));
            let client = handshake(socket, true, client_key)?;
            Ok((client, responder.join().unwrap()?))
        })
    }

    #[test]
    fn pairing_and_reconnect() -> Result<()> {
        let a = generate_key()?;
        let b = generate_key()?;
        let (first, second) = pair(&a, &b)?;
        assert_eq!(first.code, second.code);
        assert_eq!(first.code.len(), 6);
        assert!(first.code.bytes().all(|b| b.is_ascii_digit()));
        assert_ne!(first.peer_key, second.peer_key);
        let (third, fourth) = pair(&a, &b)?;
        assert_eq!(first.peer_key, third.peer_key);
        assert_eq!(second.peer_key, fourth.peer_key);
        Ok(())
    }

    #[test]
    fn bidirectional_audio_and_control() -> Result<()> {
        let (mut a, mut b) = pair(&generate_key()?, &generate_key()?)?;
        assert!(a.writer.send(&[0; MAX_FRAME + 1]).is_err());
        let receiver = thread::spawn(move || a.reader.recv());
        a.writer.send(&[42; MAX_FRAME])?;
        assert_eq!(b.reader.recv()?, [42; MAX_FRAME]);
        b.writer.send(b"ready")?;
        assert_eq!(receiver.join().unwrap()?, b"ready");
        a.writer.send(&[9; 1921])?;
        assert_eq!(b.reader.recv()?, [9; 1921]);
        Ok(())
    }

    #[test]
    fn oversized_header_is_rejected_before_reading_payload() -> Result<()> {
        let (mut a, mut b) = pair(&generate_key()?, &generate_key()?)?;
        a.writer.socket.write_all(&u16::MAX.to_be_bytes())?;
        assert!(b.reader.recv().is_err());
        Ok(())
    }
}
