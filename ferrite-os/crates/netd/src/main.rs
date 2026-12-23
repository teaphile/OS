//! Wired networking: brings links up, runs a DHCPv4 client per interface, installs routes and DNS.
//! Wi-Fi association (WPA) is not implemented; wireless interfaces are listed but not managed.
use common_ipc::*;
use std::collections::HashMap;
use std::fs;
use std::io;

use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
mod dhcp;
mod rtnl;

#[derive(Default)]
struct St { enabled: bool, links: HashMap<String, Link> }
#[derive(Default, Clone)]
struct Link { lease: Option<dhcp::Lease>, busy: bool, renew: bool }
type Shared = Arc<Mutex<St>>;

fn rd(p: String) -> String { fs::read_to_string(p).unwrap_or_default().trim().to_string() }
fn ifaces() -> Vec<String> { let mut v: Vec<String> = fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| rd(format!("/sys/class/net/{n}/type")) == "1").collect(); v.sort(); v }
fn wireless(n: &str) -> bool { fs::metadata(format!("/sys/class/net/{n}/wireless")).is_ok() || fs::metadata(format!("/sys/class/net/{n}/phy80211")).is_ok() }
fn carrier(n: &str) -> bool { rd(format!("/sys/class/net/{n}/carrier")) == "1" }

fn status(st: &St) -> NetStatus {
    let ifs = ifaces().into_iter().map(|n| { let l = st.links.get(&n).and_then(|l| l.lease.clone());
        Iface { mac: rd(format!("/sys/class/net/{n}/address")), wireless: wireless(&n), carrier: carrier(&n), addr: l.as_ref().map(|l| format!("{}/{}", l.addr, l.prefix)), gateway: l.as_ref().and_then(|l| l.router).map(|r| r.to_string()), lease_s: l.as_ref().map_or(0, |l| l.secs),
            driver: fs::read_link(format!("/sys/class/net/{n}/device/driver")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_default(), name: n } }).collect();
    NetStatus { enabled: st.enabled, ifaces: ifs, dns: st.links.values().filter_map(|l| l.lease.as_ref()).flat_map(|l| l.dns.iter().map(|d| d.to_string())).collect() }
}
fn write_dns(st: &St) {
    let s: String = st.links.values().filter_map(|l| l.lease.as_ref()).flat_map(|l| l.dns.iter()).map(|d| format!("nameserver {d}\n")).collect();
    let _ = fs::write("/etc/.resolv.tmp", s).and_then(|_| fs::rename("/etc/.resolv.tmp", "/etc/resolv.conf"));
}

/// One thread per interface: acquire, renew at T1, rebind by starting over at expiry.
fn manage(n: String, st: Shared) {
    let set = |l: Option<dhcp::Lease>| if let Ok(mut s) = st.lock() { s.links.entry(n.clone()).or_default().lease = l; write_dns(&s) };
    let run = || -> io::Result<()> {
        let idx = rtnl::index(&n)?;
        let mut mac = [0u8; 6]; for (i, h) in rd(format!("/sys/class/net/{n}/address")).split(':').enumerate().take(6) { mac[i] = u8::from_str_radix(h, 16).unwrap_or(0) }
        loop {
            while !carrier(&n) { if !fs::metadata(format!("/sys/class/net/{n}")).is_ok() { return Ok(()) } std::thread::sleep(Duration::from_millis(250)); if !st.lock().is_ok_and(|s| s.enabled) { return Ok(()) } }
            let l = match dhcp::acquire(&n, idx, mac, None) { Ok(l) => l, Err(e) => { eprintln!("{n}: dhcp: {e}"); std::thread::sleep(Duration::from_secs(5)); if !st.lock().is_ok_and(|s| s.enabled) { return Ok(()) } continue } };
            rtnl::flush(idx)?; rtnl::addr(idx, l.addr, l.prefix)?; if let Some(g) = l.router { rtnl::default_route(idx, g)? }
            println!("{n}: {}/{} via {:?} for {} s", l.addr, l.prefix, l.router, l.secs);
            set(Some(l.clone())); let mut cur = l; let mut t = Instant::now();
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let (en, renew) = st.lock().map(|mut s| { let k = s.links.entry(n.clone()).or_default(); let r = std::mem::take(&mut k.renew); (s.enabled, r) }).unwrap_or((true, false));
                if !en || !carrier(&n) { rtnl::flush(idx)?; set(None); if !en { return Ok(()) } break }
                let age = t.elapsed().as_secs() as u32;
                if renew || age >= cur.secs / 2 {
                    match dhcp::acquire(&n, idx, mac, Some(&cur)) { Ok(x) => { if x.addr != cur.addr { set(None); break } cur = x; t = Instant::now(); set(Some(cur.clone())) }
                        Err(e) => { eprintln!("{n}: renew: {e}"); if age >= cur.secs { rtnl::flush(idx)?; set(None); break } std::thread::sleep(Duration::from_secs(10)) } }
                }
            }
        }
    };
    if let Err(e) = run() { eprintln!("{n}: {e}"); std::thread::sleep(Duration::from_secs(5)) }
    if let Ok(mut s) = st.lock() { if let Some(l) = s.links.get_mut(&n) { l.busy = false } }
}

fn main() -> io::Result<()> {
    let st: Shared = Arc::new(Mutex::new(St { enabled: true, ..Default::default() }));
    let l = listen(paths::NET, 0o666)?;
    { let st = st.clone(); std::thread::spawn(move || loop {
        if let Ok(mut s) = st.lock() { if s.enabled { for n in ifaces() {
            if wireless(&n) { continue }
            let e = s.links.entry(n.clone()).or_default(); if e.busy { continue } e.busy = true;
            if let Err(x) = rtnl::up(&n, true) { eprintln!("{n}: up: {x}") }
            let st = st.clone(); let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || manage(n, st));
        } } }
        std::thread::sleep(Duration::from_secs(1));
    }); }
    serve(l, move |q: NetReq, uid, s| {
        let r = match q {
            NetReq::Status => st.lock().map(|s| NetResp::Status(status(&s))).unwrap_or(NetResp::Err { msg: "poisoned".into() }),
            _ if uid != 0 && uid != 1000 => NetResp::Err { msg: "permission denied".into() },
            NetReq::Renew => { if let Ok(mut s) = st.lock() { for l in s.links.values_mut() { l.renew = true } } NetResp::Ok }
            NetReq::SetEnabled { enabled } => { if let Ok(mut s) = st.lock() { s.enabled = enabled } if !enabled { std::thread::sleep(Duration::from_millis(1200)); for n in ifaces() { let _ = rtnl::up(&n, false); } } NetResp::Ok }
        };
        send(s, &r)
    });
    Ok(())
}
pub fn sock(domain: i32, ty: i32, proto: i32) -> io::Result<OwnedFd> { let f = unsafe { libc::socket(domain, ty | libc::SOCK_CLOEXEC, proto) }; if f < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(f) }) } }
pub fn cvt(r: isize) -> io::Result<usize> { if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r as usize) } }
