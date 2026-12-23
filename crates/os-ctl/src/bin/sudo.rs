//! Minimal setuid helper: members of `wheel` run one command as root after giving their own password.
use std::io::Write; use std::os::unix::process::CommandExt;
fn die(m: &str) -> ! { eprintln!("sudo: {m}"); std::process::exit(1) }
fn main() {
    let a: Vec<_> = std::env::args_os().skip(1).collect(); if a.is_empty() { die("usage: sudo COMMAND [ARGS]") }
    let uid = unsafe { libc::getuid() }; if unsafe { libc::geteuid() } != 0 { die("must be installed setuid root") }
    let pw = std::fs::read_to_string("/etc/passwd").unwrap_or_default(); let Some(user) = pw.lines().find_map(|l| { let f: Vec<&str> = l.split(':').collect(); (f.len() > 3 && f[2].parse() == Ok(uid)).then(|| f[0].to_string()) }) else { die("unknown user") };
    if uid != 0 {
        let g = std::fs::read_to_string("/etc/group").unwrap_or_default(); if !g.lines().any(|l| { let f: Vec<&str> = l.split(':').collect(); f.len() == 4 && f[0] == "wheel" && f[3].split(',').any(|m| m == user) }) { die("you are not in the wheel group") }
        let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty"); let Ok(mut tty) = tty else { die("no terminal to ask for the password on") }; use std::os::fd::AsRawFd; let fd = tty.as_raw_fd();
        let _ = write!(tty, "Password for {user}: "); let mut t: libc::termios = unsafe { std::mem::zeroed() }; unsafe { libc::tcgetattr(fd, &mut t) }; let old = t; t.c_lflag &= !libc::ECHO; t.c_lflag |= libc::ICANON; unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &t) };
        let mut l = String::new(); let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(&tty), &mut l); unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &old) }; let _ = writeln!(tty);
        if !common_ipc::shadow::verify_user(&user, l.trim_end_matches('\n')) { std::thread::sleep(std::time::Duration::from_secs(2)); die("wrong password") }
    }
    unsafe { if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(0) != 0 || libc::setuid(0) != 0 { die("cannot become root") } }
    // The caller's environment is not trusted.
    let term = std::env::var_os("TERM").unwrap_or("dumb".into()); let e = std::process::Command::new(&a[0]).args(&a[1..]).env_clear().env("PATH", "/usr/bin:/var/lib/pkg/current/bin").env("HOME", "/root").env("USER", "root").env("TERM", term).env("SUDO_USER", user).exec();
    die(&format!("{}: {e}", a[0].to_string_lossy()))
}
