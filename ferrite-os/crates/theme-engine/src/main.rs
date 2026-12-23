//! Theme token server for one user session.
use common_ipc::*;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

fn conf() -> std::path::PathBuf { std::path::PathBuf::from(std::env::var("HOME").unwrap_or("/root".into())).join(".config/os/theme.json") }
fn main() -> std::io::Result<()> {
    if let Some(p) = std::env::args().nth(1) { match theme_engine::generate(&p, Mode::Auto) { Ok(t) => println!("{}", serde_json::to_string_pretty(&t)?), Err(e) => { eprintln!("{e}"); std::process::exit(1) } } return Ok(()) }
    let saved = std::fs::read(conf()).ok().and_then(|b| serde_json::from_slice::<Theme>(&b).ok()).filter(|t| std::path::Path::new(&t.wallpaper).exists());
    let default = std::fs::read_link("/usr/share/wallpapers/default").map(|p| format!("/usr/share/wallpapers/{}", p.display())).unwrap_or_default();
    // The saved theme already holds every token, so a warm boot does not even decode the wallpaper.
    let first = saved.or_else(|| theme_engine::generate(&default, Mode::Auto).map_err(|e| eprintln!("{e}")).ok()).unwrap_or_else(theme_engine::fallback);
    let cur = Arc::new(Mutex::new(first)); let subs: Arc<Mutex<Vec<UnixStream>>> = Default::default();
    let l = listen(paths::theme(), 0o600)?; notify_ready("theme-engine");
    serve(l, move |q: ThemeReq, _, s| {
        let get = || cur.lock().map(|t| t.clone()).unwrap_or_else(|_| theme_engine::fallback());
        let next = match q {
            ThemeReq::Get => return send(s, &ThemeResp::Theme(Box::new(get()))),
            ThemeReq::Subscribe => { send(s, &ThemeResp::Theme(Box::new(get())))?; if let Ok(mut v) = subs.lock() { v.push(s.try_clone()?) } return Ok(()) }
            ThemeReq::SetWallpaper { path } => theme_engine::generate(&path, get().mode),
            ThemeReq::SetMode { mode } => { let t = get(); theme_engine::generate(&t.wallpaper, mode) }
        };
        match next {
            Ok(t) => {
                if let Ok(mut c) = cur.lock() { *c = t.clone() }
                let _ = std::fs::create_dir_all(conf().parent().unwrap_or("/".as_ref())); let tmp = conf().with_extension("tmp"); if std::fs::write(&tmp, serde_json::to_vec(&t)?).is_ok() { let _ = std::fs::rename(tmp, conf()); }
                let m = ThemeResp::Theme(Box::new(t)); if let Ok(mut v) = subs.lock() { v.retain_mut(|x| send(x, &m).is_ok()) } send(s, &m)
            }
            Err(msg) => send(s, &ThemeResp::Err { msg }),
        }
    });
    Ok(())
}
