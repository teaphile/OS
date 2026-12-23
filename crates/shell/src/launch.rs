//! Launcher search: applications, commands, files, arithmetic, power and packages behind one text field.
use common_ipc::*;
use ui::icons as i;

#[derive(Clone, Debug)]
pub enum Act { Run(Vec<String>), Power(PowerAction), Comp(CompReq), Theme(ThemeReq), Shell(ShellAction), Copy(String), Restart }
#[derive(Clone, Debug)]
pub struct Item { pub icon: char, pub title: String, pub sub: String, pub act: Act, pub hint: &'static str }
#[derive(Clone, Default)]
pub struct Index { pub apps: Vec<(Item, String)>, pub files: Vec<String>, pub packages: Vec<(String, String, bool)> }

fn item(icon: char, title: impl Into<String>, sub: impl Into<String>, act: Act, hint: &'static str) -> Item { Item { icon, title: title.into(), sub: sub.into(), act, hint } }

/// Split an Exec line: quotes are honoured, %-codes dropped.
fn argv(s: &str) -> Vec<String> {
    let (mut o, mut cur, mut q, mut any) = (vec![], String::new(), false, false);
    for c in s.chars() { match c { '"' => { q = !q; any = true } ' ' if !q => { if any || !cur.is_empty() { o.push(std::mem::take(&mut cur)) } any = false } c => cur.push(c) } }
    if any || !cur.is_empty() { o.push(cur) }
    o.retain(|a| !(a.len() == 2 && a.starts_with('%')));
    o
}
pub fn desktop(s: &str) -> Option<(Item, String)> {
    // Only the main group counts; actions repeat the same keys further down.
    let body = s.split("[Desktop Entry]").nth(1)?.split("\n[").next()?;
    let get = |k: &str| body.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(str::trim);
    if get("NoDisplay") == Some("true") || get("Hidden") == Some("true") { return None }
    if get("X-Live-Only") == Some("true") && std::path::Path::new("/run/deployment").exists() { return None }
    let mut run = argv(get("Exec")?);
    if run.is_empty() { return None }
    if get("Terminal") == Some("true") { run.splice(0..0, ["terminal".to_string(), "-e".into()]); }
    let icon = match get("Icon") { Some("terminal") => i::TERMINAL, Some("settings") => i::SETTINGS, Some("install") => i::HARD_DRIVE, _ => i::APPS };
    Some((item(icon, get("Name")?, get("Comment").unwrap_or("Application"), Act::Run(run), "Open"), get("Keywords").unwrap_or("").to_lowercase()))
}
/// Everything that needs the disk, gathered once each time the launcher opens.
pub fn index() -> Index {
    let mut x = Index::default();
    let mut names = vec![];
    for d in ["/usr/share/applications", "/var/lib/pkg/current/share/applications"] {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if !e.file_name().to_string_lossy().ends_with(".desktop") || names.contains(&e.file_name()) { continue }
            if let Some(a) = std::fs::read_to_string(e.path()).ok().and_then(|s| desktop(&s)) { x.apps.push(a); names.push(e.file_name()) }
        }
    }
    x.apps.sort_by(|a, b| a.0.title.cmp(&b.0.title));
    let home = std::env::var("HOME").unwrap_or("/".into());
    let mut todo = vec![(std::path::PathBuf::from(&home), 0)];
    while let Some((d, n)) = todo.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let (p, name) = (e.path(), e.file_name());
            if name.to_string_lossy().starts_with('.') || x.files.len() >= 5000 { continue }
            if e.file_type().is_ok_and(|t| t.is_dir()) { if n < 5 { todo.push((p, n + 1)) } } else { x.files.push(p.to_string_lossy().into()) }
        }
    }
    let db = pkg::Db::system();
    let have = db.current().packages;
    x.packages = db.available().into_iter().map(|(_, e)| { let h = have.contains_key(&e.name); (e.name, e.summary, h) }).collect();
    x
}
fn commands() -> Vec<(Item, &'static str)> {
    use Act::*;
    let mut v = vec![
        (item(i::POWER_SETTINGS_NEW, "Power off", "Shut the computer down", Power(PowerAction::Poweroff), "Run"), "shutdown halt"),
        (item(i::RESTART_ALT, "Restart", "Reboot the computer", Power(PowerAction::Reboot), "Run"), "reboot power"),
        (item(i::BEDTIME, "Suspend", "Sleep until a key is pressed", Power(PowerAction::Suspend), "Run"), "sleep power"),
        (item(i::LOCK, "Lock", "Lock the screen", Shell(ShellAction::Lock), "Run"), "screen power"),
        (item(i::NIGHTLIGHT, "Dark theme", "Use dark colours", Theme(ThemeReq::SetMode { mode: Mode::Dark }), "Apply"), "mode night"),
        (item(i::BRIGHTNESS_6, "Light theme", "Use light colours", Theme(ThemeReq::SetMode { mode: Mode::Light }), "Apply"), "mode day"),
        (item(i::PALETTE, "Automatic theme", "Follow the wallpaper", Theme(ThemeReq::SetMode { mode: Mode::Auto }), "Apply"), "mode"),
        (item(i::DASHBOARD, "Split layout", "Halve the focused tile", Comp(CompReq::SetLayout { layout: Layout::Bsp }), "Apply"), "bsp tiling"),
        (item(i::DASHBOARD, "Master layout", "One large window, a stack beside it", Comp(CompReq::SetLayout { layout: Layout::Master }), "Apply"), "tiling"),
        (item(i::DASHBOARD, "Scrolling layout", "Full-height columns", Comp(CompReq::SetLayout { layout: Layout::Scroll }), "Apply"), "tiling columns"),
        (item(i::SELECT_WINDOW, "Toggle floating", "Focused window", Comp(CompReq::ToggleFloating), "Run"), "window"),
        (item(i::WIDGETS, "Toggle tab group", "Focused window", Comp(CompReq::ToggleGroup), "Run"), "window tabs"),
        (item(i::REFRESH, "Restart shell", "Bar, launcher and panel; windows stay", Restart, "Run"), "reload"),
    ];
    for p in ["Hardware", "Display", "Theme", "Keybinds", "System"] { v.push((item(i::SETTINGS, format!("{p} settings"), "Settings", Run(vec!["settings-app".into(), p.to_lowercase()]), "Open"), "preferences snapshot rollback update")) }
    for e in std::fs::read_dir("/usr/share/wallpapers").into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(b) = n.strip_suffix(".jpg").or(n.strip_suffix(".png")) else { continue };
        let mut t = b.to_string(); if let Some(c) = t.get_mut(0..1) { c.make_ascii_uppercase() }
        v.push((item(i::WALLPAPER, format!("{t} wallpaper"), "Set wallpaper and theme", Theme(ThemeReq::SetWallpaper { path: e.path().to_string_lossy().into() }), "Apply"), "background theme"))
    }
    v
}
/// Higher is better; None when `q` is not even a subsequence.
pub fn score(q: &str, t: &str) -> Option<i32> {
    let t = t.to_lowercase();
    if let Some(p) = t.find(q) { let start = p == 0 || !t[..p].ends_with(|c: char| c.is_alphanumeric()); return Some(1000 - p as i32 * 2 - t.len() as i32 + if start { 300 } else { 0 } + if p == 0 { 200 } else { 0 }) }
    let (mut it, mut last, mut s) = (t.chars().enumerate(), None, 0);
    for c in q.chars() { let (n, _) = it.by_ref().find(|x| x.1 == c)?; if last.is_some_and(|l| l + 1 == n) { s += 12 } last = Some(n) }
    (q.len() > 1).then_some(s - t.len() as i32)
}
pub fn search(q: &str, x: &Index) -> Vec<Item> {
    let q = q.trim();
    if q.is_empty() { return x.apps.iter().map(|a| a.0.clone()).collect() }
    if let Some(c) = q.strip_prefix('>') { let c = c.trim(); return if c.is_empty() { vec![] } else { vec![item(i::TERMINAL, c, "Run in a terminal", Act::Run(vec!["terminal".into(), "-e".into(), "/usr/bin/sh".into(), "-c".into(), format!("{c}; echo; echo 'Finished. Press Enter to close.'; head -n 1 > /dev/null")]), "Run"), item(i::CODE, c, "Run in the background", Act::Run(vec!["/usr/bin/sh".into(), "-c".into(), c.into()]), "Run")] } }
    let mut v: Vec<(i32, Item)> = vec![];
    let l = q.to_lowercase();
    if let Some(r) = math(q.strip_prefix('=').unwrap_or(q)) { if q.starts_with('=') || q.chars().any(|c| "+-*/^%(".contains(c)) { let t = number(r); v.push((5000, item(i::CALCULATE, t.clone(), q.trim_start_matches('='), Act::Copy(t), "Copy"))) } }
    for (a, k) in &x.apps { if let Some(s) = score(&l, &a.title).or_else(|| k.split(';').any(|k| !k.is_empty() && k.starts_with(&l)).then_some(700)) { v.push((s + 400, a.clone())) } }
    for (c, k) in commands() { if let Some(s) = score(&l, &c.title).or_else(|| k.split(' ').any(|k| k.starts_with(&l)).then_some(500)) { v.push((s, c)) } }
    if l.len() > 1 {
        for (n, d, have) in &x.packages { if let Some(s) = score(&l, n) { let (w, h, s2) = if *have { ("remove", "Remove", "installed") } else { ("install", "Install", "package") }; v.push((s - 100, item(i::PACKAGE_2, n.clone(), format!("{d} · {s2}"), Act::Run(vec!["terminal".into(), "-e".into(), "sudo".into(), "pkg".into(), w.into(), n.clone()]), h))) } }
        let mut f: Vec<_> = x.files.iter().filter_map(|p| { let n = p.rsplit('/').next()?; Some((score(&l, n)? - 200, p, n)) }).collect();
        f.sort_by_key(|x| -x.0);
        for (s, p, n) in f.into_iter().take(6) {
            let pic = [".jpg", ".jpeg", ".png"].iter().any(|e| n.to_lowercase().ends_with(e));
            v.push((s, if pic { item(i::IMAGE, n, p.as_str(), Act::Theme(ThemeReq::SetWallpaper { path: p.clone() }), "Set as wallpaper") } else { item(i::DESCRIPTION, n, p.as_str(), Act::Run(vec!["terminal".into(), "-e".into(), "/usr/bin/sh".into(), "-c".into(), format!("cat '{}'; head -n 1 > /dev/null", p.replace('\'', "'\\''"))]), "View") }))
        }
    }
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|x| x.1).take(30).collect()
}

fn number(v: f64) -> String { if v == v.trunc() && v.abs() < 1e15 { return format!("{v:.0}") } let s = format!("{v:.10}"); if v.abs() >= 1e15 || v.abs() < 1e-6 { return format!("{v:e}") } s.trim_end_matches('0').trim_end_matches('.').into() }
/// Arithmetic with the usual precedence, right-associative ^, percent, a few functions and constants.
pub fn math(s: &str) -> Option<f64> {
    struct P<'a> { s: &'a [u8], i: usize, depth: u32 }
    impl P<'_> {
        fn peek(&mut self) -> u8 { while self.s.get(self.i) == Some(&b' ') { self.i += 1 } self.s.get(self.i).copied().unwrap_or(0) }
        fn sum(&mut self) -> Option<f64> { let mut v = self.product()?; loop { match self.peek() { b'+' => { self.i += 1; v += self.product()? } b'-' => { self.i += 1; v -= self.product()? } _ => return Some(v) } } }
        fn product(&mut self) -> Option<f64> { let mut v = self.unary()?; loop { match self.peek() { b'*' => { self.i += 1; v *= self.unary()? } b'/' => { self.i += 1; v /= self.unary()? } b'%' => { self.i += 1; match self.peek() { b'0'..=b'9' | b'(' | b'.' => v %= self.unary()?, _ => v /= 100. } } _ => return Some(v) } } }
        fn unary(&mut self) -> Option<f64> { self.depth += 1; if self.depth > 200 { return None } let r = match self.peek() { b'-' => { self.i += 1; self.unary().map(|v| -v) } b'+' => { self.i += 1; self.unary() } _ => self.power() }; self.depth -= 1; r }
        fn power(&mut self) -> Option<f64> { let b = self.atom()?; if self.peek() == b'^' { self.i += 1; return Some(b.powf(self.unary()?)) } Some(b) }
        fn atom(&mut self) -> Option<f64> {
            match self.peek() {
                b'(' => { self.i += 1; let v = self.sum()?; (self.peek() == b')').then(|| self.i += 1)?; Some(v) }
                b'0'..=b'9' | b'.' => { let a = self.i; while matches!(self.s.get(self.i), Some(b'0'..=b'9' | b'.')) { self.i += 1 } std::str::from_utf8(&self.s[a..self.i]).ok()?.parse().ok() }
                c if c.is_ascii_alphabetic() => {
                    let a = self.i;
                    while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphabetic()) { self.i += 1 }
                    let n = &self.s[a..self.i];
                    match n { b"pi" => return Some(std::f64::consts::PI), b"e" => return Some(std::f64::consts::E), _ => {} }
                    if self.peek() != b'(' { return None }
                    let v = self.atom()?;
                    Some(match n { b"sqrt" => v.sqrt(), b"sin" => v.sin(), b"cos" => v.cos(), b"tan" => v.tan(), b"ln" => v.ln(), b"log" => v.log10(), b"abs" => v.abs(), b"round" => v.round(), b"exp" => v.exp(), _ => return None })
                }
                _ => None,
            }
        }
    }
    let mut p = P { s: s.as_bytes(), i: 0, depth: 0 };
    let v = p.sum()?;
    (p.peek() == 0 && v.is_finite()).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn arithmetic() {
        for (s, v) in [("1+2*3", 7.), ("(1+2)*3", 9.), ("-2^2", -4.), ("2^3^2", 512.), ("10%3", 1.), ("50%", 0.5), ("200*15%", 30.), ("sqrt(16)+pi-pi", 4.), (" 7 / 2 ", 3.5)] { assert!((math(s).unwrap() - v).abs() < 1e-9, "{s}") }
        for s in ["", "1+", "(1", "foo", "1/0", "1..2", "2 3", "sqrt 4"] { assert_eq!(math(s), None, "{s}") }
        assert_eq!(math(&"(".repeat(100_000)), None); assert_eq!(number(0.1 + 0.2), "0.3"); assert_eq!(number(7.), "7");
    }
    #[test] fn desktop_files() {
        let (i, _) = desktop("[Desktop Entry]\nName=Ed\nExec=ed \"a b\" %F\nTerminal=true\n[Desktop Action x]\nName=No\n").unwrap();
        assert_eq!(i.title, "Ed"); let Act::Run(r) = i.act else { panic!() }; assert_eq!(r, ["terminal", "-e", "ed", "a b"]);
        assert!(desktop("[Desktop Entry]\nName=X\nExec=x\nNoDisplay=true\n").is_none());
    }
    #[test] fn ranking() {
        let x = Index { apps: ["Terminal", "Settings"].iter().map(|n| (item('x', *n, "", Act::Run(vec![]), ""), "console;".into())).collect(), files: vec!["/home/u/notes.txt".into(), "/home/u/sea.png".into()], packages: vec![("hello".into(), "Greets".into(), false)] };
        let top = |q: &str| search(q, &x).first().map(|i| i.title.clone()).unwrap_or_default();
        assert_eq!(top("term"), "Terminal"); assert_eq!(top("cons"), "Terminal"); assert_eq!(top("reb"), "Restart"); assert_eq!(top("2+2"), "4"); assert_eq!(top("hello"), "hello"); assert_eq!(top("notes"), "notes.txt"); assert_eq!(top("> ls -l"), "ls -l"); assert_eq!(top("lock"), "Lock"); assert!(search("zzzz", &x).is_empty());
        assert!(matches!(search("sea.png", &x)[0].act, Act::Theme(_)));
    }
}
