use anyhow::{ensure, Context, Result};
use if_addrs::{IfAddr, Ifv4Addr};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

pub const PORT: u16 = 43867;
pub fn lan(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}
const REQUEST: &[u8] = b"EarLink/1 find";
const REPLY: &str = "EarLink/1 here ";
const MAX_NAME: usize = 96;
const MAX_PACKET: usize = REPLY.len() + MAX_NAME;
const MAX_PEERS: usize = 64;

fn interfaces() -> Vec<Ifv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| match iface.addr {
            IfAddr::V4(v4) if lan(v4.ip) => Some(v4),
            _ => None,
        })
        .collect()
}

pub fn local_ips() -> Vec<Ipv4Addr> {
    let mut ips: Vec<_> = interfaces().iter().map(|v4| v4.ip).collect();
    ips.sort_by_key(|ip| (!ip.is_private(), ip.is_link_local(), *ip));
    ips.dedup();
    ips
}

fn bind(port: u16) -> Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))
        .context("无法打开局域网发现端口，仍可手动输入 IP")?;
    socket.set_ttl(1)?;
    socket.set_read_timeout(Some(Duration::from_millis(120)))?;
    Ok(socket)
}

fn receive(socket: &UdpSocket, buf: &mut [u8]) -> io::Result<Option<(usize, SocketAddrV4)>> {
    match socket.recv_from(buf) {
        Ok((n, SocketAddr::V4(src))) if n <= MAX_PACKET => Ok(Some((n, src))),
        Ok(_) => Ok(None),
        Err(e) => match e.kind() {
            io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionReset => Ok(None),
            // Winsock returns WSAEMSGSIZE for a truncated datagram.
            _ if e.raw_os_error() == Some(10040) => Ok(None),
            _ => Err(e),
        },
    }
}

fn parse_name(data: &[u8]) -> Option<&str> {
    let name = std::str::from_utf8(data).ok()?.strip_prefix(REPLY)?;
    if name.len() > MAX_NAME || name.trim().is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.trim())
}

pub fn advertise(name: String, stop: Arc<AtomicBool>) -> Result<()> {
    let socket = bind(PORT)?;
    let mut reply = format!("{REPLY}{name}");
    if parse_name(reply.as_bytes()).is_none() {
        reply = format!("{REPLY}Windows PC");
    }
    let mut buf = [0; MAX_PACKET + 1];
    while !stop.load(Ordering::Relaxed) {
        if let Some((n, src)) = receive(&socket, &mut buf)? {
            if lan(*src.ip()) && &buf[..n] == REQUEST {
                let _ = socket.send_to(reply.as_bytes(), src);
            }
        }
    }
    Ok(())
}

pub fn search() -> Result<Vec<(String, Ipv4Addr)>> {
    let socket = bind(0)?;
    socket.set_broadcast(true)?;
    let adapters = interfaces();
    let mut targets = BTreeSet::from([Ipv4Addr::BROADCAST]);
    for addr in &adapters {
        if addr.prefixlen > 0 && addr.prefixlen <= 30 {
            targets.insert(Ipv4Addr::from(
                u32::from(addr.ip) | !u32::from(addr.netmask),
            ));
        }
    }
    let mut sent = false;
    for addr in targets {
        sent |= socket.send_to(REQUEST, (addr, PORT)).is_ok();
    }
    ensure!(sent, "无法发送局域网广播，请手动输入对方 IP");

    let mut peers = BTreeMap::new();
    let mut buf = [0; MAX_PACKET + 1];
    let deadline = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < deadline && peers.len() < MAX_PEERS {
        let Some((n, src)) = receive(&socket, &mut buf)? else {
            continue;
        };
        let ip = *src.ip();
        if src.port() != PORT || !lan(ip) || adapters.iter().any(|addr| addr.ip == ip) {
            continue;
        }
        if let Some(name) = parse_name(&buf[..n]) {
            peers.entry(ip).or_insert_with(|| name.to_owned());
        }
    }
    Ok(peers.into_iter().map(|(ip, name)| (name, ip)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_discovery_replies() {
        assert_eq!(
            parse_name("EarLink/1 here 书房电脑".as_bytes()),
            Some("书房电脑")
        );
        assert_eq!(parse_name(REQUEST), None);
        assert_eq!(parse_name(b"EarLink/2 here PC"), None);
        assert_eq!(parse_name(b"EarLink/1 here \xff"), None);
        assert_eq!(parse_name(b"EarLink/1 here \nPC"), None);
        assert_eq!(parse_name(b"EarLink/1 here  "), None);
        let oversized = format!("{REPLY}{}", "x".repeat(MAX_NAME + 1));
        assert_eq!(parse_name(oversized.as_bytes()), None);
    }

    #[test]
    #[ignore = "Requires another EarLink PC sharing on the same LAN"]
    fn live_discovery() -> Result<()> {
        let peers = search()?;
        ensure!(!peers.is_empty(), "未收到其他 EarLink 发声电脑的响应");
        println!("发现 {} 台发声电脑", peers.len());
        Ok(())
    }

    #[test]
    fn receives_actual_sender_address() -> Result<()> {
        let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_read_timeout(Some(Duration::from_secs(1)))?;
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        client.send_to(REQUEST, listener.local_addr()?)?;
        let mut buf = [0; MAX_PACKET + 1];
        let (n, src) = receive(&listener, &mut buf)?.unwrap();
        assert_eq!(&buf[..n], REQUEST);
        assert_eq!(SocketAddr::V4(src), client.local_addr()?);
        Ok(())
    }
}
