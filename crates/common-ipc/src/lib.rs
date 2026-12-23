//! Typed IPC shared by every Ferrite component.
//!
//! Wire format: one JSON value per line over a Unix stream socket. A client writes one request and reads one
//! response; after a `Subscribe` request the server keeps writing events until either side closes.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod shadow;

/// Branding lives in /etc/os-release (rootfs-overlay); nothing else hardcodes the name.
pub fn os_release(key: &str) -> Option<String> {
    let s = std::fs::read_to_string("/etc/os-release").ok()?;
    s.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=').map(|v| v.trim_matches('"').to_string()))
}

pub mod paths {
    use super::*;
    pub const RUN: &str = "/run/os";
    pub const INIT: &str = "/run/os/init.sock";
    pub const HW: &str = "/run/os/hw.sock";
    pub const NET: &str = "/run/os/net.sock";
    /// State partition mount point on installed systems (absent on the live image).
    pub const STATE: &str = "/run/state";
    pub fn session_dir() -> PathBuf {
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| "/run/user/1000".into())
    }
    pub fn compositor() -> PathBuf { session_dir().join("compositor.sock") }
    pub fn theme() -> PathBuf { session_dir().join("theme.sock") }
    pub fn shell() -> PathBuf { session_dir().join("shell.sock") }
}

// ---------------------------------------------------------------- init
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum InitReq { Status, Start { name: String }, Stop { name: String }, Restart { name: String }, Ready { name: String }, Poweroff, Reboot, Suspend }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum InitResp { Ok, Err { msg: String }, Status { services: Vec<ServiceStatus>, boot: Vec<BootMark> } }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ServiceStatus { pub name: String, pub state: String, pub pid: Option<i32>, pub restarts: u32, pub ready: bool }
/// Milliseconds since the kernel started, per boot milestone.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BootMark { pub name: String, pub ms: u64 }

// ---------------------------------------------------------------- hardware
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerProfile { Performance, Balanced, PowerSaver }
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction { Poweroff, Reboot, Suspend }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum HwReq {
    Snapshot, Subscribe, SetBrightness { pct: u8 }, SetVolume { pct: u8 }, SetMute { mute: bool },
    SetProfile { profile: PowerProfile }, Power { action: PowerAction }, Auth { user: String, password: String },
    /** Live session only. */ Disks, Install { disk: String, password: String }, InstallStatus,
}
/// A disk the live system could be installed on. `blocked` says why not.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct InstallTarget { pub dev: String, pub model: String, pub bytes: u64, pub removable: bool, pub blocked: Option<String>, /** This system is already installed on it. */ #[serde(default)] pub installed: bool }
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct InstallState { pub running: bool, pub done: bool, pub pct: u32, pub step: String, pub error: Option<String> }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum HwResp { Ok, Err { msg: String }, Snapshot(Box<HwSnapshot>), Auth { ok: bool }, Lid { closed: bool }, Disks(Vec<InstallTarget>), Install(InstallState) }
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct HwSnapshot {
    pub cpu_model: String, pub cpu_cores: u32, pub cpu_pct: f32, pub cpu_mhz: u32, pub load1: f32,
    pub mem_total_kb: u64, pub mem_used_kb: u64, pub swap_total_kb: u64, pub swap_used_kb: u64, pub zram_ratio: f32,
    pub temp_c: Option<f32>, pub battery: Option<Battery>, pub ac_online: bool,
    pub brightness: Option<u8>, pub volume: Option<u8>, pub muted: bool,
    pub profile: Option<PowerProfile>, pub profiles_supported: bool,
    pub disks: Vec<Disk>, pub gpu: String, pub board: String, pub firmware: String, pub kernel: String, pub uptime_s: u64,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Battery { pub pct: u8, pub charging: bool, pub watts: f32, pub health_pct: Option<u8> }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Disk { pub name: String, pub mount: String, pub total_kb: u64, pub used_kb: u64 }

// ---------------------------------------------------------------- network
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum NetReq { Status, Renew, SetEnabled { enabled: bool } }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum NetResp { Ok, Err { msg: String }, Status(NetStatus) }
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct NetStatus { pub enabled: bool, pub ifaces: Vec<Iface>, pub dns: Vec<String> }
impl NetStatus { pub fn online(&self) -> Option<&Iface> { self.ifaces.iter().find(|i| i.addr.is_some()) } }
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Iface { pub name: String, pub mac: String, pub wireless: bool, pub carrier: bool, pub addr: Option<String>, pub gateway: Option<String>, pub lease_s: u32, pub driver: String }

// ---------------------------------------------------------------- theme
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode { Dark, Light, Auto }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ThemeReq { Get, Subscribe, SetWallpaper { path: String }, SetMode { mode: Mode } }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ThemeResp { Theme(Box<Theme>), Err { msg: String } }
/// Semantic colour tokens, 0xRRGGBB.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Theme {
    pub wallpaper: String, pub mode: Mode, pub dark: bool, pub generated_us: u64,
    pub surface: u32, pub surface_container: u32, pub surface_high: u32, pub outline: u32,
    pub on_surface: u32, pub on_surface_dim: u32,
    pub primary: u32, pub on_primary: u32, pub primary_container: u32, pub on_primary_container: u32,
    pub secondary: u32, pub secondary_container: u32, pub on_secondary_container: u32,
    pub accent: u32, pub error: u32, pub on_error: u32,
    /// Terminal colours 0-15, tuned to the palette.
    pub ansi: [u32; 16],
}

// ---------------------------------------------------------------- compositor
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout { Bsp, Master, Scroll }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum CompReq {
    State, Subscribe, Workspace { index: usize }, MoveToWorkspace { index: usize }, Focus { id: u32 }, Close { id: Option<u32> },
    ToggleFloating, ToggleFullscreen, ToggleGroup, CycleGroup, SetLayout { layout: Layout }, SetMode { width: u32, height: u32, refresh: u32 },
    Reduced { reduced: bool }, SetScale { scale: f32 }, /** Start a program in the session, detached from the caller. */ Spawn { argv: Vec<String> }, Screenshot { path: String }, Metrics, KeyboardLayout { layout: String }, Action { action: ShellAction }, Quit,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction { Launcher, ControlCenter, Lock, VolumeUp, VolumeDown, Mute, BrightnessUp, BrightnessDown, Dismiss }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum CompMsg { Ok, Err { msg: String }, State(CompState), Metrics(Metrics), Action { action: ShellAction } }
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct CompState {
    pub workspace: usize, pub workspaces: Vec<usize>, pub windows: Vec<WindowInfo>, pub layout: Option<Layout>,
    pub output: String, pub width: u32, pub height: u32, pub refresh: u32, pub modes: Vec<(u32, u32, u32)>, pub tier: u8, pub tier_reason: String, pub reduced: bool, pub locked: bool, #[serde(default)] pub scale: f32, #[serde(default)] pub keyboard: String,
}
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct WindowInfo { pub id: u32, pub app_id: String, pub title: String, pub workspace: usize, pub focused: bool, pub floating: bool, pub fullscreen: bool, pub group: Option<u32> }
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Metrics { pub frames: u64, pub last_frame_us: u64, pub avg_frame_us: u64, pub max_frame_us: u64, pub damage_pct: f32 }

// ---------------------------------------------------------------- shell
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ShellReq { Notify { app: String, title: String, body: String, urgent: bool }, Action { action: ShellAction }, Type { text: String } }
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ShellResp { Ok, Err { msg: String } }

// ---------------------------------------------------------------- transport
pub fn send<T: Serialize>(s: &mut impl Write, v: &T) -> io::Result<()> {
    let mut b = serde_json::to_vec(v)?;
    b.push(b'\n');
    s.write_all(&b)
}

/// One request, one response, bounded by a timeout so a wedged peer can't hang the caller.
pub fn request<Q: Serialize, R: DeserializeOwned>(path: impl AsRef<Path>, q: &Q) -> io::Result<R> {
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    send(&mut s, q)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    if line.is_empty() { return Err(io::ErrorKind::UnexpectedEof.into()) }
    Ok(serde_json::from_str(&line)?)
}

/// Non-blocking line reader for event loops. Feed it readiness, get complete messages.
pub struct Lines { pub stream: UnixStream, buf: Vec<u8>, pub closed: bool }
impl Lines {
    pub const MAX: usize = 1 << 20;
    pub fn new(stream: UnixStream) -> io::Result<Self> { stream.set_nonblocking(true)?; Ok(Lines { stream, buf: Vec::new(), closed: false }) }
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> { Self::new(UnixStream::connect(path)?) }
    pub fn read<T: DeserializeOwned>(&mut self) -> Vec<T> {
        let mut tmp = [0u8; 8192];
        loop {
            match self.stream.read(&mut tmp) {
                Ok(0) => { self.closed = true; break }
                Ok(n) => { self.buf.extend_from_slice(&tmp[..n]); if self.buf.len() > Self::MAX { self.closed = true; break } }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => { self.closed = true; break }
            }
        }
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            match serde_json::from_slice(&line) { Ok(v) => out.push(v), Err(_) => self.closed = true }
        }
        out
    }
    pub fn send<T: Serialize>(&mut self, v: &T) {
        // Local peers read promptly; one whose socket buffer is full is wedged, so drop it instead of blocking.
        if send(&mut self.stream, v).is_err() { self.closed = true }
    }
}
impl AsRawFd for Lines { fn as_raw_fd(&self) -> RawFd { self.stream.as_raw_fd() } }

/// Bind a listening socket, replacing a stale one.
pub fn listen(path: impl AsRef<Path>, mode: u32) -> io::Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    let p = path.as_ref();
    if let Some(d) = p.parent() { std::fs::create_dir_all(d)? }
    let _ = std::fs::remove_file(p);
    let l = UnixListener::bind(p)?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))?;
    Ok(l)
}

pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    let mut c = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
    let mut n = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut c as *mut _ as *mut _, &mut n) };
    (r == 0).then_some(c.uid)
}

/// Thread-per-connection server for low-traffic daemons. `f` gets each request plus the stream (for subscriptions).
pub fn serve<Q: DeserializeOwned + 'static>(l: UnixListener, f: impl Fn(Q, u32, &mut UnixStream) -> io::Result<()> + Send + Sync + 'static) {
    let f = std::sync::Arc::new(f);
    for s in l.incoming().flatten() {
        let f = f.clone();
        let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            let Some(uid) = peer_uid(&s) else { return };
            let Ok(r) = s.try_clone() else { return };
            let mut s = s;
            let mut r = BufReader::new(r.take(Lines::MAX as u64));
            let mut line = String::new();
            while { line.clear(); matches!(r.read_line(&mut line), Ok(n) if n > 0) } {
                let Ok(q) = serde_json::from_str::<Q>(&line) else { let _ = s.write_all(b"{\"Err\":{\"msg\":\"bad request\"}}\n"); return };
                if f(q, uid, &mut s).is_err() { return }
            }
        });
    }
}

/// Tell PID 1 this service finished starting.
pub fn notify_ready(name: &str) {
    let _ = request::<_, InitResp>(paths::INIT, &InitReq::Ready { name: name.into() });
}

pub fn boot_ms() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) };
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_reassemble_split_messages() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut l = Lines::new(a).unwrap();
        let mut full = serde_json::to_vec(&CompReq::Workspace { index: 3 }).unwrap(); full.push(b'\n');
        b.write_all(&full[..5]).unwrap();
        assert!(l.read::<CompReq>().is_empty());
        b.write_all(&full[5..]).unwrap(); b.write_all(&full).unwrap();
        assert_eq!(l.read::<CompReq>().len(), 2);
        assert!(!l.closed);
        b.write_all(b"garbage\n").unwrap();
        assert!(l.read::<CompReq>().is_empty()); assert!(l.closed);
    }
    #[test]
    fn request_roundtrip() {
        let p = std::env::temp_dir().join(format!("ipc-{}.sock", std::process::id()));
        let l = listen(&p, 0o600).unwrap();
        std::thread::spawn(move || serve(l, |q: HwReq, uid, s| {
            assert_eq!(uid, unsafe { libc::getuid() });
            send(s, &match q { HwReq::Auth { password, .. } => HwResp::Auth { ok: password == "x" }, _ => HwResp::Ok })
        }));
        let r: HwResp = request(&p, &HwReq::Auth { user: "u".into(), password: "x".into() }).unwrap();
        assert!(matches!(r, HwResp::Auth { ok: true }));
    }
}
