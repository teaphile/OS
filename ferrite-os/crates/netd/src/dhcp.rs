//! DHCPv4 client (RFC 2131) over an AF_PACKET datagram socket, so it works before the interface has an address.
use crate::{cvt, sock};
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Lease { pub addr: Ipv4Addr, pub prefix: u8, pub router: Option<Ipv4Addr>, pub dns: Vec<Ipv4Addr>, pub secs: u32, pub server: Ipv4Addr }

fn sum(b: &[u8], init: u32) -> u32 { b.chunks(2).fold(init, |a, c| a + ((c[0] as u32) << 8 | *c.get(1).unwrap_or(&0) as u32)) }
fn fold(mut s: u32) -> u16 { while s >> 16 != 0 { s = (s & 0xFFFF) + (s >> 16) } !(s as u16) }

fn packet(kind: u8, xid: u32, mac: [u8; 6], req: Option<(Ipv4Addr, Ipv4Addr)>) -> Vec<u8> {
    let mut d = vec![0u8; 240]; d[0] = 1; d[1] = 1; d[2] = 6; d[4..8].copy_from_slice(&xid.to_be_bytes()); d[10] = 0x80; d[28..34].copy_from_slice(&mac); d[236..240].copy_from_slice(&[99, 130, 83, 99]);
    d.extend([53, 1, kind, 61, 7, 1]); d.extend(mac);
    if let Some((ip, srv)) = req { d.extend([50, 4]); d.extend(ip.octets()); d.extend([54, 4]); d.extend(srv.octets()) }
    d.extend([55, 6, 1, 3, 6, 15, 51, 58, 12, 7]); d.extend(b"ferrite"); d.push(255); d.resize(d.len().max(300), 0);
    let ul = (d.len() + 8) as u16; let mut u = vec![0, 68, 0, 67]; u.extend(ul.to_be_bytes()); u.extend([0, 0]); u.extend(&d);
    let mut ph = vec![0u8; 4]; ph.extend([255; 4]); ph.extend([0, 17]); ph.extend(ul.to_be_bytes()); let c = fold(sum(&u, sum(&ph, 0))); u[6..8].copy_from_slice(&if c == 0 { 0xFFFF } else { c }.to_be_bytes());
    let mut ip = vec![0x45, 0x10]; ip.extend((20 + ul).to_be_bytes()); ip.extend([0, 0, 0, 0, 64, 17, 0, 0]); ip.extend([0; 4]); ip.extend([255; 4]); let c = fold(sum(&ip, 0)); ip[10..12].copy_from_slice(&c.to_be_bytes()); ip.extend(u); ip
}
/// Returns (message type, lease) for a well-formed reply to `xid`.
fn parse(b: &[u8], xid: u32, mac: [u8; 6]) -> Option<(u8, Lease)> {
    if b.len() < 28 || b[0] >> 4 != 4 || b[9] != 17 { return None }
    let ih = (b[0] & 15) as usize * 4; let u = b.get(ih..)?; if u.len() < 248 || u[2..4] != [0, 68] { return None }
    let d = &u[8..]; if d[0] != 2 || d[4..8] != xid.to_be_bytes() || d[28..34] != mac || d[236..240] != [99, 130, 83, 99] { return None }
    let ip = |v: &[u8]| Some(Ipv4Addr::new(*v.first()?, *v.get(1)?, *v.get(2)?, *v.get(3)?));
    let mut l = Lease { addr: ip(&d[16..20])?, prefix: 24, router: None, dns: vec![], secs: 3600, server: Ipv4Addr::UNSPECIFIED }; let (mut k, mut i) = (0, 240);
    while i + 1 < d.len() && d[i] != 255 { if d[i] == 0 { i += 1; continue } let v = d.get(i + 2..i + 2 + d[i + 1] as usize)?;
        match d[i] { 53 => k = *v.first()?, 1 => l.prefix = u32::from(ip(v)?).count_ones() as u8, 3 => l.router = ip(v), 6 => l.dns = v.chunks_exact(4).filter_map(ip).collect(), 51 => l.secs = u32::from_be_bytes(v.try_into().ok()?).max(60), 54 => l.server = ip(v)?, _ => {} } i += 2 + v.len() }
    Some((k, l))
}

pub fn acquire(_name: &str, idx: u32, mac: [u8; 6], have: Option<&Lease>) -> io::Result<Lease> {
    let s = sock(libc::AF_PACKET, libc::SOCK_DGRAM, (libc::ETH_P_IP as u16).to_be() as i32)?; let fd = s.as_raw_fd();
    let mut a: libc::sockaddr_ll = unsafe { std::mem::zeroed() }; a.sll_family = libc::AF_PACKET as u16; a.sll_protocol = (libc::ETH_P_IP as u16).to_be(); a.sll_ifindex = idx as i32; let al = std::mem::size_of_val(&a) as u32;
    cvt(unsafe { libc::bind(fd, &a as *const _ as *const _, al) } as isize)?; a.sll_halen = 6; a.sll_addr[..6].fill(0xFF);
    let mut x = [0u8; 4]; cvt(unsafe { libc::getrandom(x.as_mut_ptr() as *mut _, 4, 0) })?; let xid = u32::from_ne_bytes(x);
    let mut state = have.map(|l| (l.addr, l.server)); let mut buf = [0u8; 1600];
    for n in 0..5 {
        let p = packet(if state.is_some() { 3 } else { 1 }, xid, mac, state); cvt(unsafe { libc::sendto(fd, p.as_ptr() as *const _, p.len(), 0, &a as *const _ as *const _, al) })?;
        let end = Instant::now() + Duration::from_millis(1000 << n.min(3));
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let mut pf = libc::pollfd { fd, events: libc::POLLIN, revents: 0 }; if unsafe { libc::poll(&mut pf, 1, left.as_millis() as i32 + 1) } <= 0 { break }
            let k = cvt(unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut _, buf.len(), 0) })?;
            match parse(&buf[..k], xid, mac) {
                Some((2, l)) if state.is_none() => { state = Some((l.addr, l.server)); let p = packet(3, xid, mac, state); cvt(unsafe { libc::sendto(fd, p.as_ptr() as *const _, p.len(), 0, &a as *const _ as *const _, al) })?; }
                Some((5, l)) => return Ok(l), Some((6, _)) => { state = None; break } _ => {}
            }
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAC: [u8; 6] = [2, 0, 0, 1, 2, 3];
    #[test] fn checksums_verify() { let p = packet(1, 7, MAC, None); assert_eq!(fold(sum(&p[..20], 0)), 0); let ul = p.len() - 20; let mut ph = p[12..20].to_vec(); ph.extend([0, 17]); ph.extend((ul as u16).to_be_bytes()); assert_eq!(fold(sum(&p[20..], sum(&ph, 0))), 0) }
    #[test] fn parses_offer_and_survives_garbage() {
        let mut d = vec![0u8; 240]; d[0] = 2; d[4..8].copy_from_slice(&9u32.to_be_bytes()); d[16..20].copy_from_slice(&[10, 0, 2, 15]); d[28..34].copy_from_slice(&MAC); d[236..240].copy_from_slice(&[99, 130, 83, 99]);
        d.extend([53, 1, 2, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2, 6, 4, 10, 0, 2, 3, 51, 4, 0, 1, 81, 128, 54, 4, 10, 0, 2, 2, 255]);
        let mut p = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, 17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 67, 0, 68, 0, 0, 0, 0]; p.extend(d);
        let (k, l) = parse(&p, 9, MAC).unwrap(); assert_eq!((k, l.addr, l.prefix, l.router, l.secs), (2, Ipv4Addr::new(10, 0, 2, 15), 24, Some(Ipv4Addr::new(10, 0, 2, 2)), 86400));
        assert!(parse(&p, 8, MAC).is_none()); for n in 0..p.len() { let _ = parse(&p[..n], 9, MAC); }
    }
}
