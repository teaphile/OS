//! PID 1: mounts, zram, devices, service supervision, orderly shutdown.
//! Single-threaded poll loop; services are described by JSON files in /usr/lib/os/services and /etc/os/services.
use common_ipc::{boot_ms, listen, paths, peer_uid, BootMark, InitReq, InitResp, Lines, ServiceStatus};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

mod setup;

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "kebab-case")]
enum Restart { Always, OnFailure, Never }

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Unit {
    name: String,
    exec: Vec<String>,
    #[serde(default)] user: Option<String>,
    /// Start only once these units are ready.
    #[serde(default)] after: Vec<String>,
    #[serde(default = "always")] restart: Restart,
    /// "notify": ready when it says so; "exec" (default): ready once spawned; "exit": oneshot.
    #[serde(default)] ready: Option<String>,
    /// Kernel command line word that must be present for this unit to exist.
    #[serde(default)] condition: Option<String>,
    /// Started when this unit gives up (crash loop).
    #[serde(default)] on_failure: Option<String>,
    /// Not started at boot; only via `osctl start` or on_failure.
    #[serde(default)] manual: bool,
    #[serde(default)] tty: Option<String>,
    #[serde(default)] env: BTreeMap<String, String>,
    #[serde(default)] memory_high_mb: Option<u64>,
    #[serde(default)] cpu_weight: Option<u32>,
    #[serde(default)] oom_score_adj: Option<i32>,
}
fn always() -> Restart { Restart::Always }

#[derive(Debug, PartialEq, Clone, Copy)]
enum State { Waiting, Running, Backoff { until: u64 }, Stopped, Done, Failed }

struct Service { unit: Unit, state: State, pid: Option<i32>, ready: bool, restarts: u32, started: u64, crashes: Vec<u64>, stopping: bool }

const CRASH_WINDOW_MS: u64 = 30_000;
const CRASH_LIMIT: usize = 5;

pub fn klog(m: &str) {
    if let Ok(mut k) = fs::OpenOptions::new().write(true).open("/dev/kmsg") { let _ = k.write_all(format!("<5>os-init: {m}\n").as_bytes()); /* one write is one log record */ }
}

struct Init { services: Vec<Service>, marks: Vec<BootMark>, shutdown: Option<(libc::c_int, u64, bool)>, cgroups: bool }

impl Init {
    fn mark(&mut self, name: &str) { let ms = boot_ms(); klog(&format!("boot-mark {name} {ms} ms")); self.marks.push(BootMark { name: name.into(), ms }) }

    fn is_ready(&self, name: &str) -> bool { self.services.iter().find(|s| s.unit.name == name).is_none_or(|s| s.ready || s.state == State::Done) }

    fn schedule(&mut self) {
        let now = boot_ms();
        for i in 0..self.services.len() {
            let go = match self.services[i].state {
                State::Waiting => self.services[i].unit.after.iter().all(|a| self.is_ready(a)),
                State::Backoff { until } => now >= until,
                _ => false,
            };
            if go && self.shutdown.is_none() { self.spawn(i) }
        }
    }

    fn spawn(&mut self, i: usize) {
        let cg = self.cgroups;
        let s = &mut self.services[i]; let u = s.unit.clone();
        let acct = match &u.user { Some(n) => match setup::lookup_user(n) { Some(a) => Some(a), None => { klog(&format!("{}: unknown user {n}", u.name)); s.state = State::Failed; return } }, None => None };
        let mut c = Command::new(&u.exec[0]);
        c.args(&u.exec[1..]).env_clear().env("PATH", "/usr/bin:/var/lib/pkg/current/bin").env("LANG", "C.UTF-8").current_dir("/");
        if let Some(a) = &acct {
            c.env("HOME", &a.home).env("USER", &a.name).env("SHELL", "/usr/bin/sh").env("XDG_RUNTIME_DIR", format!("/run/user/{}", a.uid)).env("XDG_SESSION_TYPE", "wayland").current_dir(&a.home);
        } else { c.env("HOME", "/root").env("USER", "root"); }
        c.envs(&u.env);
        let tty = u.tty.clone().map(|t| CString::new(format!("/dev/{t}")).unwrap_or_default());
        if tty.is_none() {
            let _ = fs::create_dir_all("/run/log");
            let p = format!("/run/log/{}.log", u.name);
            if fs::metadata(&p).is_ok_and(|m| m.len() > 1 << 20) { let _ = fs::rename(&p, format!("{p}.old")); }
            c.stdin(Stdio::null());
            if let Ok(f) = fs::OpenOptions::new().create(true).append(true).open(&p) { if let Ok(g) = f.try_clone() { c.stdout(f).stderr(g); } }
        }
        let cgdir = cg.then(|| format!("/sys/fs/cgroup/{}", u.name));
        if let Some(d) = &cgdir {
            let _ = fs::create_dir(d);
            if let Some(m) = u.memory_high_mb { let _ = fs::write(format!("{d}/memory.high"), (m << 20).to_string()); }
            if let Some(w) = u.cpu_weight { let _ = fs::write(format!("{d}/cpu.weight"), w.to_string()); }
        }
        let procs = cgdir.and_then(|d| CString::new(format!("{d}/cgroup.procs")).ok());
        let oom = u.oom_score_adj.map(|v| v.to_string());
        unsafe {
            c.pre_exec(move || {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set); libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
                libc::setsid();
                if let Some(p) = &procs { let fd = libc::open(p.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC); if fd >= 0 { libc::write(fd, b"0".as_ptr() as *const _, 1); libc::close(fd); } }
                if let Some(o) = &oom { let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC); if fd >= 0 { libc::write(fd, o.as_ptr() as *const _, o.len()); libc::close(fd); } }
                if let Some(t) = &tty {
                    let fd = libc::open(t.as_ptr(), libc::O_RDWR);
                    if fd < 0 { return Err(std::io::Error::last_os_error()) }
                    libc::ioctl(fd, libc::TIOCSCTTY, 1); for n in 0..3 { libc::dup2(fd, n); } if fd > 2 { libc::close(fd); }
                }
                if let Some(a) = &acct {
                    if libc::setgroups(a.groups.len(), a.groups.as_ptr()) != 0 || libc::setgid(a.gid) != 0 || libc::setuid(a.uid) != 0 { return Err(std::io::Error::last_os_error()) }
                }
                Ok(())
            });
        }
        s.started = boot_ms(); s.stopping = false;
        match c.spawn() {
            Ok(ch) => {
                s.pid = Some(ch.id() as i32); s.state = State::Running; s.ready = u.ready.is_none();
                klog(&format!("started {} (pid {})", u.name, ch.id()));
            }
            Err(e) => { klog(&format!("{}: {}: {e}", u.name, u.exec[0])); self.crashed(i) }
        }
    }

    fn crashed(&mut self, i: usize) {
        let now = boot_ms(); let s = &mut self.services[i];
        s.crashes.retain(|t| now - t < CRASH_WINDOW_MS); s.crashes.push(now); s.restarts += 1; s.ready = false;
        if s.crashes.len() >= CRASH_LIMIT {
            s.state = State::Failed; let n = s.unit.name.clone(); let f = s.unit.on_failure.clone();
            klog(&format!("{n} is crash-looping, giving up"));
            if let Some(f) = f { self.start(&f); }
        } else { s.state = State::Backoff { until: now + (100 << (s.crashes.len() - 1)) } }
    }

    fn reap(&mut self) {
        loop {
            let mut st = 0; let pid = unsafe { libc::waitpid(-1, &mut st, libc::WNOHANG) };
            if pid <= 0 { return }
            let Some(i) = self.services.iter().position(|s| s.pid == Some(pid)) else { continue };
            let ok = libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0;
            let s = &mut self.services[i]; s.pid = None; s.ready = false;
            let how = if libc::WIFSIGNALED(st) { format!("signal {}", libc::WTERMSIG(st)) } else { format!("status {}", libc::WEXITSTATUS(st)) };
            klog(&format!("{} exited ({how})", s.unit.name));
            if s.stopping || self.shutdown.is_some() { s.state = State::Stopped; continue }
            match (s.unit.restart, ok) {
                (Restart::Never, _) | (Restart::OnFailure, true) => s.state = if ok { State::Done } else { State::Failed },
                _ => self.crashed(i),
            }
        }
    }

    fn start(&mut self, name: &str) -> bool {
        let Some(s) = self.services.iter_mut().find(|s| s.unit.name == name) else { return false };
        if s.pid.is_none() { s.state = State::Waiting; s.crashes.clear(); }
        true
    }
    fn stop(&mut self, name: &str) -> bool {
        let Some(s) = self.services.iter_mut().find(|s| s.unit.name == name) else { return false };
        s.stopping = true;
        match s.pid { Some(p) => unsafe { libc::kill(-p, libc::SIGTERM); }, None => s.state = State::Stopped }
        true
    }

    fn begin_shutdown(&mut self, how: libc::c_int) {
        if self.shutdown.is_some() { return }
        klog("shutting down");
        self.shutdown = Some((how, boot_ms() + 3000, false));
        for s in &mut self.services { s.stopping = true; if let Some(p) = s.pid { unsafe { libc::kill(-p, libc::SIGTERM); } } }
    }

    fn handle(&mut self, q: InitReq, uid: u32) -> InitResp {
        let admin = uid == 0;
        let deny = || InitResp::Err { msg: "permission denied".into() };
        let found = |b| if b { InitResp::Ok } else { InitResp::Err { msg: "no such service".into() } };
        match q {
            InitReq::Status => InitResp::Status { boot: self.marks.clone(), services: self.services.iter().map(|s| ServiceStatus {
                name: s.unit.name.clone(), pid: s.pid, restarts: s.restarts, ready: s.ready,
                state: match s.state { State::Backoff { .. } => "backoff".into(), o => format!("{o:?}").to_lowercase() } }).collect() },
            InitReq::Ready { name } => {
                let Some(s) = self.services.iter_mut().find(|s| s.unit.name == name) else { return found(false) };
                if uid != 0 && s.unit.user.as_deref().and_then(setup::lookup_user).map(|a| a.uid) != Some(uid) { return deny() }
                if !s.ready { s.ready = true; let first = s.restarts == 0; if first { self.mark(&format!("{name}-ready")) } if name == "shell" { setup::boot_succeeded() } }
                InitResp::Ok
            }
            // A session user may restart services that run as them (Super+Ctrl+Alt+R), nothing else.
            InitReq::Restart { ref name } if !admin && !self.services.iter().any(|s| s.unit.name == *name && s.unit.user.as_deref().and_then(setup::lookup_user).is_some_and(|a| a.uid == uid)) => deny(),
            InitReq::Restart { .. } if self.shutdown.is_some() => deny(),
            _ if !admin && !matches!(q, InitReq::Restart { .. }) => deny(),
            InitReq::Start { name } => found(self.start(&name)),
            InitReq::Stop { name } => found(self.stop(&name)),
            InitReq::Restart { name } => { let r = self.services.iter().position(|s| s.unit.name == name);
                if let Some(i) = r { let s = &mut self.services[i]; s.crashes.clear(); match s.pid { Some(p) => { s.state = State::Running; s.stopping = false; unsafe { libc::kill(-p, libc::SIGTERM); } }, None => s.state = State::Waiting } } found(r.is_some()) }
            InitReq::Poweroff => { self.begin_shutdown(libc::RB_POWER_OFF); InitResp::Ok }
            InitReq::Reboot => { self.begin_shutdown(libc::RB_AUTOBOOT); InitResp::Ok }
            InitReq::Suspend => match fs::write("/sys/power/state", "mem") { Ok(_) => InitResp::Ok, Err(e) => InitResp::Err { msg: format!("suspend: {e}") } },
        }
    }
}

fn load_units() -> Vec<Unit> {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let mut m = BTreeMap::new();
    for d in ["/usr/lib/os/services", "/etc/os/services"] {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            if e.path().extension().is_none_or(|x| x != "json") { continue }
            match fs::read(e.path()).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Unit>(&b).map_err(|e| e.to_string())) {
                Ok(u) if u.exec.is_empty() => { m.remove(&u.name); } // empty exec in /etc masks a unit
                Ok(u) => { m.insert(u.name.clone(), u); }
                Err(x) => klog(&format!("{}: {x}", e.path().display())),
            }
        }
    }
    m.into_values().filter(|u| u.condition.as_ref().is_none_or(|c| cmdline.split_whitespace().any(|w| w == c))).collect()
}

fn main() {
    if std::process::id() != 1 { eprintln!("os-init must run as PID 1; use osctl to talk to it"); std::process::exit(1) }
    // Ctrl-Alt-Del becomes SIGINT to us instead of an instant reset.
    unsafe { libc::reboot(libc::RB_DISABLE_CAD) };
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    let sfd = unsafe {
        libc::sigemptyset(&mut set);
        for s in [libc::SIGCHLD, libc::SIGINT, libc::SIGTERM, libc::SIGUSR1, libc::SIGUSR2] { libc::sigaddset(&mut set, s); }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        fs::File::from_raw_fd(libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK))
    };
    let mut init = Init { services: vec![], marks: vec![], shutdown: None, cgroups: false };
    init.mark("userspace");
    init.cgroups = setup::early();
    init.services = load_units().into_iter().map(|unit| Service { state: if unit.manual { State::Stopped } else { State::Waiting }, unit, pid: None, ready: false, restarts: 0, started: 0, crashes: vec![], stopping: false }).collect();
    let sock = listen(paths::INIT, 0o666).expect("init socket"); let _ = sock.set_nonblocking(true);
    init.mark("services");
    let mut clients: Vec<(Lines, u32)> = vec![];
    init.schedule();
    loop {
        // Tick fast only while something is time-dependent.
        let busy = init.shutdown.is_some() || init.services.iter().any(|s| matches!(s.state, State::Backoff { .. }));
        let mut p = vec![pfd(sfd.as_raw_fd()), pfd(sock.as_raw_fd())];
        p.extend(clients.iter().map(|c| pfd(c.0.as_raw_fd())));
        unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, if busy { 50 } else { -1 }) };
        if p[0].revents != 0 {
            let mut si: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
            while unsafe { libc::read(sfd.as_raw_fd(), &mut si as *mut _ as *mut _, std::mem::size_of_val(&si)) } > 0 {
                match si.ssi_signo as i32 { libc::SIGINT | libc::SIGTERM => init.begin_shutdown(libc::RB_AUTOBOOT), libc::SIGUSR1 | libc::SIGUSR2 => init.begin_shutdown(libc::RB_POWER_OFF), _ => {} }
            }
        }
        init.reap();
        if p[1].revents != 0 { while let Ok((s, _)) = sock.accept() { if let Some(u) = peer_uid(&s) { if let Ok(l) = Lines::new(s) { if clients.len() < 64 { clients.push((l, u)) } } } } }
        for (c, uid) in &mut clients { for q in c.read::<InitReq>() { let r = init.handle(q, *uid); c.send(&r) } }
        clients.retain(|c| !c.0.closed);
        init.schedule();
        if let Some((how, deadline, killed)) = init.shutdown {
            let alive = init.services.iter().any(|s| s.pid.is_some());
            if !alive || boot_ms() > deadline {
                if alive && !killed { for s in &init.services { if let Some(p) = s.pid { unsafe { libc::kill(-p, libc::SIGKILL); } } } init.shutdown = Some((how, boot_ms() + 500, true)); continue }
                setup::finish(how)
            }
        }
    }
}
fn pfd(fd: i32) -> libc::pollfd { libc::pollfd { fd, events: libc::POLLIN, revents: 0 } }

