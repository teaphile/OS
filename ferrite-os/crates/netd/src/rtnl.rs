//! Just enough rtnetlink: link flags, IPv4 addresses, default route.
use crate::{cvt, sock};
use std::ffi::CString;
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::AsRawFd;

pub fn index(n: &str) -> io::Result<u32> { let c = CString::new(n)?; match unsafe { libc::if_nametoindex(c.as_ptr()) } { 0 => Err(io::Error::last_os_error()), i => Ok(i) } }
fn msg(ty: u16, flags: u16, body: &[u8], attrs: &[(u16, &[u8])]) -> Vec<u8> {
    let mut b = vec![0u8; 16]; b.extend_from_slice(body);
    for (t, v) in attrs { b.extend_from_slice(&(v.len() as u16 + 4).to_ne_bytes()); b.extend_from_slice(&t.to_ne_bytes()); b.extend_from_slice(v); while b.len() % 4 != 0 { b.push(0) } }
    let n = b.len() as u32; b[0..4].copy_from_slice(&n.to_ne_bytes()); b[4..6].copy_from_slice(&ty.to_ne_bytes()); b[6..8].copy_from_slice(&(flags | (libc::NLM_F_REQUEST | libc::NLM_F_ACK) as u16).to_ne_bytes()); b[8] = 1; b
}
fn talk(m: &[u8]) -> io::Result<()> {
    let s = sock(libc::AF_NETLINK, libc::SOCK_RAW, libc::NETLINK_ROUTE)?; let mut r = [0u8; 4096];
    cvt(unsafe { libc::send(s.as_raw_fd(), m.as_ptr() as *const _, m.len(), 0) })?;
    let n = cvt(unsafe { libc::recv(s.as_raw_fd(), r.as_mut_ptr() as *mut _, r.len(), 0) })?;
    if n >= 20 && u16::from_ne_bytes([r[4], r[5]]) == libc::NLMSG_ERROR as u16 { let e = i32::from_ne_bytes([r[16], r[17], r[18], r[19]]); if e != 0 { return Err(io::Error::from_raw_os_error(-e)) } }
    Ok(())
}
pub fn up(n: &str, up: bool) -> io::Result<()> {
    let f = if up { libc::IFF_UP as u32 } else { 0 }; let mut b = [0u8; 16]; b[4..8].copy_from_slice(&index(n)?.to_ne_bytes()); b[8..12].copy_from_slice(&f.to_ne_bytes()); b[12..16].copy_from_slice(&(libc::IFF_UP as u32).to_ne_bytes());
    talk(&msg(libc::RTM_NEWLINK, 0, &b, &[]))
}
fn addrs(idx: u32) -> Vec<(Ipv4Addr, u8)> {
    let mut o = vec![]; unsafe { let mut p = std::ptr::null_mut(); if libc::getifaddrs(&mut p) != 0 { return o } let mut c = p;
        while !c.is_null() { let a = &*c; if !a.ifa_addr.is_null() && (*a.ifa_addr).sa_family as i32 == libc::AF_INET && !a.ifa_netmask.is_null() && libc::if_nametoindex(a.ifa_name) == idx { let g = |s: *mut libc::sockaddr| Ipv4Addr::from(u32::from_be((*(s as *const libc::sockaddr_in)).sin_addr.s_addr)); o.push((g(a.ifa_addr), u32::from(g(a.ifa_netmask)).count_ones() as u8)) } c = a.ifa_next } libc::freeifaddrs(p) } o
}
fn addr_msg(ty: u16, fl: i32, idx: u32, a: Ipv4Addr, p: u8) -> Vec<u8> { let mut b = [0u8; 8]; b[0] = libc::AF_INET as u8; b[1] = p; b[4..8].copy_from_slice(&idx.to_ne_bytes()); let o = a.octets(); let bc = Ipv4Addr::from(u32::from(a) | (!0u32).checked_shr(p as u32).unwrap_or(0)).octets(); msg(ty, fl as u16, &b, &[(libc::IFA_LOCAL, &o), (libc::IFA_ADDRESS, &o), (libc::IFA_BROADCAST, &bc)]) }
/// Dropping the address also removes every route that depends on it.
pub fn flush(idx: u32) -> io::Result<()> { for (a, p) in addrs(idx) { talk(&addr_msg(libc::RTM_DELADDR, 0, idx, a, p))? } Ok(()) }
pub fn addr(idx: u32, a: Ipv4Addr, p: u8) -> io::Result<()> { talk(&addr_msg(libc::RTM_NEWADDR, libc::NLM_F_CREATE | libc::NLM_F_REPLACE, idx, a, p)) }
pub fn default_route(idx: u32, g: Ipv4Addr) -> io::Result<()> { let b = [libc::AF_INET as u8, 0, 0, 0, libc::RT_TABLE_MAIN, 16, libc::RT_SCOPE_UNIVERSE, libc::RTN_UNICAST, 0, 0, 0, 0]; talk(&msg(libc::RTM_NEWROUTE, (libc::NLM_F_CREATE | libc::NLM_F_REPLACE) as u16, &b, &[(libc::RTA_GATEWAY, &g.octets()), (libc::RTA_OIF, &idx.to_ne_bytes())])) }
