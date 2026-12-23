//! `rsh`: a tiny interactive shell plus essential file/system tools in one static binary. It is the /bin/sh of the
//! initramfs and of the base system, so a broken shared library can never lock you out.
//! Deliberately NOT POSIX: no if/for/functions. Pipes, redirects, && || ; &, quotes, $VAR and globs are supported.
mod applets;
use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};

#[derive(Debug, PartialEq, Clone)]
pub enum Tok { Word(String, bool /* contained quotes: don't glob */), Op(&'static str) }

pub fn lex(s: &str, var: &dyn Fn(&str) -> String) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = s.chars().collect(); let (mut i, mut out) = (0, vec![]);
    let (mut w, mut have, mut quoted) = (String::new(), false, false);
    macro_rules! flush { () => { if have { out.push(Tok::Word(std::mem::take(&mut w), quoted)); have = false; quoted = false; } } }
    let expand = |i: &mut usize, w: &mut String| {
        let st = *i + 1;
        if c.get(st) == Some(&'?') { w.push_str(&var("?")); *i = st + 1; return }
        let brace = c.get(st) == Some(&'{'); let st = st + brace as usize; let mut e = st;
        while e < c.len() && (c[e].is_alphanumeric() || c[e] == '_') { e += 1 }
        if e == st { w.push('$'); *i += 1; return }
        w.push_str(&var(&c[st..e].iter().collect::<String>())); *i = e + (brace && c.get(e) == Some(&'}')) as usize;
    };
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '\n' => { flush!(); i += 1 }
            '#' if !have => break,
            '\'' => { have = true; quoted = true; i += 1; loop { match c.get(i) { None => return Err("unterminated '".into()), Some('\'') => { i += 1; break } Some(x) => { w.push(*x); i += 1 } } } }
            '"' => { have = true; quoted = true; i += 1; loop { match c.get(i) { None => return Err("unterminated \"".into()), Some('"') => { i += 1; break } Some('$') => expand(&mut i, &mut w),
                Some('\\') if matches!(c.get(i + 1), Some('"' | '\\' | '$')) => { w.push(c[i + 1]); i += 2 } Some(x) => { w.push(*x); i += 1 } } } }
            '\\' => { have = true; if let Some(x) = c.get(i + 1) { w.push(*x) } i += 2 }
            '$' => { have = true; expand(&mut i, &mut w) }
            '~' if !have && matches!(c.get(i + 1), None | Some('/' | ' ')) => { have = true; w.push_str(&var("HOME")); i += 1 }
            x => {
                let two: String = c[i..(i + 2).min(c.len())].iter().collect();
                let op = ["&&", "||", ">>"].into_iter().find(|o| *o == two).or_else(|| ["|", ";", "&", ">", "<"].into_iter().find(|o| o.starts_with(x)));
                match op { Some(o) => { flush!(); out.push(Tok::Op(o)); i += o.len() } None => { have = true; w.push(x); i += 1 } }
            }
        }
    }
    flush!(); let _ = (have, quoted);
    Ok(out)
}

pub fn glob_match(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) { (None, None) => true, (Some(b'*'), _) => glob_match(&p[1..], s) || (!s.is_empty() && glob_match(p, &s[1..])), (Some(b'?'), Some(_)) => glob_match(&p[1..], &s[1..]), (Some(a), Some(b)) if a == b => glob_match(&p[1..], &s[1..]), _ => false }
}
fn glob(w: &str) -> Vec<String> {
    if !w.contains(['*', '?']) { return vec![w.into()] }
    let (abs, rest) = if let Some(r) = w.strip_prefix('/') { ("/", r) } else { ("", w) };
    let mut cur = vec![abs.to_string()];
    for part in rest.split('/') {
        let mut next = vec![];
        for base in cur {
            if !part.contains(['*', '?']) { next.push(format!("{base}{part}/")); continue }
            for e in fs::read_dir(if base.is_empty() { "." } else { &base }).into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if (!n.starts_with('.') || part.starts_with('.')) && glob_match(part.as_bytes(), n.as_bytes()) { next.push(format!("{base}{n}/")) } }
        }
        cur = next;
    }
    let mut v: Vec<String> = cur.into_iter().map(|s| s.trim_end_matches('/').to_string()).filter(|p| fs::symlink_metadata(p).is_ok()).collect(); v.sort();
    if v.is_empty() { vec![w.into()] } else { v }
}

const STATUS: char = '\u{1}';
struct Shell { status: i32, interactive: bool, history: Vec<String> }
impl Shell {
    fn run_line(&mut self, line: &str) {
        // $? must reflect the previous command on the same line, so it is substituted late (see STATUS).
        let toks = match lex(line, &|k| if k == "?" { STATUS.to_string() } else { std::env::var(k).unwrap_or_default() }) { Ok(t) => t, Err(e) => { eprintln!("sh: {e}"); self.status = 2; return } };
        let mut pipeline: Vec<Vec<Tok>> = vec![vec![]]; let mut skip = false;
        let mut it = toks.into_iter().chain([Tok::Op(";")]);
        while let Some(t) = it.next() {
            match t {
                Tok::Op("|") => pipeline.push(vec![]),
                Tok::Op(o @ (";" | "&&" | "||" | "&")) => {
                    let p = std::mem::replace(&mut pipeline, vec![vec![]]);
                    if !skip && !(p.len() == 1 && p[0].is_empty()) { self.pipeline(p, o == "&") }
                    skip = match o { "&&" => self.status != 0, "||" => self.status == 0, _ => false };
                }
                t => if let Some(l) = pipeline.last_mut() { l.push(t) },
            }
        }
    }
    fn pipeline(&mut self, stages: Vec<Vec<Tok>>, bg: bool) {
        let n = stages.len(); let mut prev: Option<Stdio> = None; let mut kids: Vec<Child> = vec![]; let mut pgid = 0;
        for (k, st) in stages.into_iter().enumerate() {
            let (mut args, mut rin, mut rout): (Vec<String>, Option<Stdio>, Option<Stdio>) = (vec![], None, None);
            let last = self.status.to_string();
            let mut it = st.into_iter().map(|t| match t { Tok::Word(w, q) if w.contains(STATUS) => Tok::Word(w.replace(STATUS, &last), q), t => t });
            while let Some(t) = it.next() {
                match t {
                    Tok::Word(w, q) => if q { args.push(w) } else { args.extend(glob(&w)) },
                    Tok::Op(o) => {
                        let Some(Tok::Word(f, _)) = it.next() else { eprintln!("sh: syntax error near {o}"); self.status = 2; return };
                        let r = match o { "<" => fs::File::open(&f), ">" => fs::File::create(&f), _ => fs::OpenOptions::new().create(true).append(true).open(&f) };
                        match r { Ok(h) => if o == "<" { rin = Some(h.into()) } else { rout = Some(h.into()) }, Err(e) => { eprintln!("sh: {f}: {e}"); self.status = 1; return } }
                    }
                }
            }
            if args.is_empty() { self.status = 0; return }
            if n == 1 { if let Some(s) = self.builtin(&args) { self.status = s; return } }
            let mut c = if applets::NAMES.contains(&args[0].as_str()) { let mut c = Command::new("/proc/self/exe"); c.arg0(&args[0]); c } else { Command::new(&args[0]) };
            c.args(&args[1..]);
            if let Some(i) = rin.or(prev.take()) { c.stdin(i); } else if bg { c.stdin(Stdio::null()); }
            if let Some(o) = rout { c.stdout(o); } else if k + 1 < n { c.stdout(Stdio::piped()); }
            let g = pgid; unsafe { c.pre_exec(move || { libc::setpgid(0, g); for s in [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP, libc::SIGTTOU, libc::SIGPIPE] { libc::signal(s, libc::SIG_DFL); } Ok(()) }) };
            match c.spawn() {
                Ok(mut ch) => { if pgid == 0 { pgid = ch.id() as i32; if self.interactive && !bg { unsafe { libc::tcsetpgrp(0, pgid); } } } prev = ch.stdout.take().map(|o| unsafe { <Stdio as std::os::fd::FromRawFd>::from_raw_fd(o.into_raw_fd()) }); kids.push(ch) }
                Err(e) => { eprintln!("sh: {}: {}", args[0], if e.kind() == std::io::ErrorKind::NotFound { "command not found".into() } else { e.to_string() }); self.status = 127; break }
            }
        }
        if bg { if let Some(c) = kids.last() { println!("[{}]", c.id()) } self.status = 0; return }
        for (i, k) in kids.iter_mut().enumerate() { if let Ok(s) = k.wait() { if i + 1 == n { self.status = s.code().unwrap_or(128 + s.signal().unwrap_or(0)) } } }
        if self.interactive { unsafe { libc::tcsetpgrp(0, libc::getpgrp()); } }
    }
    fn builtin(&mut self, a: &[String]) -> Option<i32> {
        Some(match a[0].as_str() {
            "cd" => { let d = a.get(1).cloned().unwrap_or_else(|| std::env::var("HOME").unwrap_or("/".into())); match std::env::set_current_dir(&d) { Ok(_) => 0, Err(e) => { eprintln!("cd: {d}: {e}"); 1 } } }
            "exit" => std::process::exit(a.get(1).and_then(|s| s.parse().ok()).unwrap_or(self.status)),
            "export" => { for kv in &a[1..] { if let Some((k, v)) = kv.split_once('=') { std::env::set_var(k, v) } } 0 }
            "exec" if a.len() > 1 => { let e = Command::new(&a[1]).args(&a[2..]).exec(); eprintln!("exec: {e}"); 126 }
            "history" => { for (i, h) in self.history.iter().enumerate() { println!("{:4}  {h}", i + 1) } 0 }
            "help" => { println!("Built in: cd exit export exec history help\nTools:    {}\nAlso try: osctl, pkg", applets::NAMES.join(" ")); 0 }
            x if x.contains('=') && a.len() == 1 && !x.starts_with('=') => { let (k, v) = x.split_once('=')?; std::env::set_var(k, v); 0 }
            _ => return None,
        })
    }
    fn prompt(&self) -> String {
        let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or("?".into());
        let home = std::env::var("HOME").unwrap_or_default();
        let cwd = if home.len() > 1 { cwd.strip_prefix(&home).map(|r| format!("~{r}")).unwrap_or(cwd) } else { cwd };
        let root = unsafe { libc::getuid() } == 0;
        format!("\x1b[1;34m{cwd}\x1b[0m {}{}\x1b[0m ", if self.status == 0 { "\x1b[32m" } else { "\x1b[31m" }, if root { "#" } else { "›" })
    }
    /// Raw-mode line editor: history, cursor keys, ^A ^E ^U ^W ^L ^C ^D, tab completion of paths and tools.
    fn read_line(&mut self) -> Option<String> {
        let mut old: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut old) } != 0 { let mut s = String::new(); return (std::io::stdin().read_line(&mut s).ok()? > 0).then_some(s) }
        let mut raw = old; raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG); raw.c_iflag &= !libc::IXON;
        unsafe { libc::tcsetattr(0, libc::TCSADRAIN, &raw) };
        let (mut b, mut cur, mut hist): (Vec<char>, usize, usize) = (vec![], 0, self.history.len()); let mut out = std::io::stdout();
        let prompt = self.prompt();
        let rd = || { let mut x = [0u8]; (unsafe { libc::read(0, x.as_mut_ptr() as *mut _, 1) } == 1).then_some(x[0]) };
        let r = loop {
            let _ = write!(out, "\r{prompt}{}\x1b[K{}", b.iter().collect::<String>(), if b.len() > cur { format!("\x1b[{}D", b.len() - cur) } else { String::new() }); let _ = out.flush();
            let Some(k) = rd() else { break None };
            match k {
                b'\r' | b'\n' => { let _ = writeln!(out); break Some(b.iter().collect::<String>()) }
                3 => { let _ = writeln!(out, "^C"); break Some(String::new()) }
                4 if b.is_empty() => { let _ = writeln!(out); break None }
                1 => cur = 0, 5 => cur = b.len(), 21 => { b.drain(..cur); cur = 0 }
                23 => { let e = cur; while cur > 0 && b[cur - 1] == ' ' { cur -= 1 } while cur > 0 && b[cur - 1] != ' ' { cur -= 1 } b.drain(cur..e); }
                12 => { let _ = write!(out, "\x1b[2J\x1b[H"); }
                127 | 8 => if cur > 0 { cur -= 1; b.remove(cur); },
                9 => { let s = b[..cur].iter().rposition(|c| *c == ' ').map_or(0, |i| i + 1); let w: String = b[s..cur].iter().collect(); let c = complete(&w, s == 0);
                    if let Some(p) = common_prefix(&c) { if p.len() > w.len() { b.splice(s..cur, p.chars()); cur = s + p.chars().count(); } else if c.len() > 1 { let _ = writeln!(out, "\r\n{}", c.join("  ")); } } }
                27 => { if rd() == Some(b'[') { match rd() { Some(b'C') => cur = (cur + 1).min(b.len()), Some(b'D') => cur = cur.saturating_sub(1), Some(b'H') => cur = 0, Some(b'F') => cur = b.len(),
                    Some(d @ (b'A' | b'B')) => { hist = if d == b'A' { hist.saturating_sub(1) } else { (hist + 1).min(self.history.len()) }; b = self.history.get(hist).map(|h| h.chars().collect()).unwrap_or_default(); cur = b.len() }
                    Some(b'3') => { rd(); if cur < b.len() { b.remove(cur); } } _ => {} } } }
                x if x >= 32 => { let n = if x < 0x80 { 0 } else if x < 0xE0 { 1 } else if x < 0xF0 { 2 } else { 3 }; let mut u = vec![x]; for _ in 0..n { u.extend(rd()) } for ch in String::from_utf8_lossy(&u).chars() { b.insert(cur, ch); cur += 1 } }
                _ => {}
            }
        };
        unsafe { libc::tcsetattr(0, libc::TCSADRAIN, &old) };
        if let Some(l) = &r { if !l.trim().is_empty() && self.history.last() != Some(l) { self.history.push(l.clone()) } }
        r
    }
}
fn complete(w: &str, cmd: bool) -> Vec<String> {
    let (dir, pre) = w.rfind('/').map_or(("", w), |i| w.split_at(i + 1));
    let mut v: Vec<String> = fs::read_dir(if dir.is_empty() { "." } else { dir }).into_iter().flatten().flatten().filter_map(|e| { let n = e.file_name().to_string_lossy().into_owned(); n.starts_with(pre).then(|| format!("{dir}{n}{}", if e.path().is_dir() { "/" } else { "" })) }).collect();
    if cmd && dir.is_empty() { v.retain(|p| p.ends_with('/')); v.extend(std::env::var("PATH").unwrap_or_default().split(':').flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(w))) }
    v.sort(); v.dedup(); v
}
fn common_prefix(v: &[String]) -> Option<String> { let f = v.first()?; let n = (0..=f.len()).rev().find(|&n| f.is_char_boundary(n) && v.iter().all(|s| s.starts_with(&f[..n])))?; Some(f[..n].into()) }

fn main() {
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let mut a: Vec<String> = std::env::args().collect();
    let name = a.first().map(|s| s.trim_start_matches('-').rsplit('/').next().unwrap_or("").to_string()).unwrap_or_default();
    if applets::NAMES.contains(&name.as_str()) { a.remove(0); std::process::exit(applets::run(&name, &a)) }
    let mut sh = Shell { status: 0, interactive: false, history: vec![] };
    if std::env::var_os("PATH").is_none() { std::env::set_var("PATH", "/usr/bin:/bin") }
    match a.get(1).map(String::as_str) {
        Some("-c") => { sh.run_line(a.get(2).map_or("", |s| s)); std::process::exit(sh.status) }
        Some(f) if !f.starts_with('-') => { match fs::read_to_string(f) { Ok(s) => for l in s.lines() { sh.run_line(l) }, Err(e) => { eprintln!("sh: {f}: {e}"); sh.status = 127 } } std::process::exit(sh.status) }
        _ => {}
    }
    if !std::io::stdin().is_terminal() { for l in std::io::stdin().lock().lines().map_while(Result::ok) { sh.run_line(&l) } std::process::exit(sh.status) }
    sh.interactive = true;
    for s in [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP, libc::SIGTTOU, libc::SIGTTIN] { unsafe { libc::signal(s, libc::SIG_IGN); } }
    unsafe { libc::setpgid(0, 0); libc::tcsetpgrp(std::io::stdin().as_raw_fd(), libc::getpid()); }
    while let Some(l) = sh.read_line() { sh.run_line(&l); unsafe { while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {} } }
}


#[cfg(test)]
mod tests {
    use super::*;
    fn l(s: &str) -> Vec<Tok> { lex(s, &|k| match k { "A" => "x y".into(), "?" => "7".into(), _ => String::new() }).unwrap() }
    #[test] fn quoting_and_ops() {
        assert_eq!(l("echo 'a b'\"$A\"|wc>f"), vec![Tok::Word("echo".into(), false), Tok::Word("a bx y".into(), true), Tok::Op("|"), Tok::Word("wc".into(), false), Tok::Op(">"), Tok::Word("f".into(), false)]);
        assert_eq!(l("a&&b||c ${A}z $?")[5], Tok::Word("x yz".into(), false));
        assert_eq!(l("a # c"), vec![Tok::Word("a".into(), false)]);
        assert!(lex("'x", &|_| String::new()).is_err());
    }
    #[test] fn globs() { assert!(glob_match(b"*.rs", b"main.rs")); assert!(!glob_match(b"*.rs", b"main.rc")); assert!(glob_match(b"a?c*", b"abc")); }
}
