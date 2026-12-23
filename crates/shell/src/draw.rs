//! Everything the shell paints. Pure functions of `S`, plus the click areas they register.
use crate::*;
pub const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
fn c(v: u32) -> C { C::rgb(v) }

fn bat_icon(b: &Battery) -> char { if b.charging { ic::BATTERY_CHARGING_FULL } else { match b.pct { 0..=20 => ic::BATTERY_1_BAR, 21..=50 => ic::BATTERY_3_BAR, 51..=85 => ic::BATTERY_5_BAR, _ => ic::BATTERY_FULL } } }

pub fn bar(s: &mut S, v: &mut Canvas) {
    let t = s.theme.clone();
    let (w, id) = (v.width(), s.bar);
    let (y, h) = (5., BAR - 8.);
    let pill = |v: &mut Canvas, r: Rect| { v.rrect(r, r.h / 2., c(t.surface).a(0.94)); v.stroke(r, r.h / 2., 1., c(t.outline).a(0.35)) };
    let on = |h: &Hit, s: &S| s.over.as_ref().is_some_and(|o| o.0 == id && o.1 == *h);
    // Workspaces: the active marker is a pill that slides between dots.
    let n = s.comp.workspaces.iter().rposition(|k| *k > 0).map_or(0, |i| i + 1).max(s.comp.workspace + 1).max(5);
    let step = 26.;
    let r = Rect::new(8., y, n as f32 * step + 16., h);
    pill(v, r);
    let mx = r.x + 8. + s.ws_x.x * step;
    v.rrect(Rect::new(mx, r.cy() - 11., step, 22.), 11., c(t.primary));
    for i in 0..n {
        let b = Rect::new(r.x + 8. + i as f32 * step, y, step, h);
        let active = (s.ws_x.x - i as f32).abs() < 0.5;
        let used = s.comp.workspaces.get(i).is_some_and(|k| *k > 0);
        if active || used || on(&Hit::Ws(i), s) { v.text_center(b, &(i + 1).to_string(), Semi, 12.5, c(if active { t.on_primary } else { t.on_surface })) } else { v.circle(b.cx(), b.cy(), 2.5, c(t.on_surface_dim).a(0.7)) }
        s.hits.add(b, (id, Hit::Ws(i)))
    }
    // Focused window
    if let Some(f) = s.comp.windows.iter().find(|w| w.focused) {
        let name = if f.title.is_empty() { &f.app_id } else { &f.title };
        let room = (w / 2. - 110. - r.right() - 8. - 28.).max(0.);
        let tw = text_width(name, Medium, 12.5).min(room).min(320.);
        if tw > 40. { let q = Rect::new(r.right() + 8., y, tw + 28., h); pill(v, q); v.label(Rect::new(q.x + 14., y, tw + 1., h), name, Medium, 12.5, c(t.on_surface_dim)); }
    }
    // Clock: hidden while the launcher has grown out of it.
    if s.launch.is_none() {
        let txt = s.center(); let tw = text_width(&txt, Semi, 13.) + 36.;
        let q = Rect::new((w - tw) / 2., y, tw, h);
        pill(v, q); if on(&Hit::Launcher, s) { v.rrect(q, h / 2., c(t.on_surface).a(0.07)) }
        v.text_center(q, &txt, Semi, 13., c(t.on_surface)); s.hits.add(q, (id, Hit::Launcher))
    }
    // Status
    let mut icons = vec![(if s.net.online().is_some_and(|i| i.wireless) { ic::WIFI } else if s.net.online().is_some() { ic::LAN } else { ic::PUBLIC }, if s.net.online().is_some() { t.on_surface } else { t.on_surface_dim }, String::new())];
    if s.hw.volume.is_some() { icons.push((s.vol_icon(), t.on_surface, String::new())) }
    if s.conf.dnd { icons.push((ic::NOTIFICATIONS_OFF, t.on_surface_dim, String::new())) } else if !s.notes.is_empty() { icons.push((ic::NOTIFICATIONS, t.primary, s.notes.len().to_string())) }
    if let Some(b) = &s.hw.battery { icons.push((bat_icon(b), if b.pct <= 15 && !b.charging { t.error } else { t.on_surface }, format!("{}%", b.pct))) }
    icons.push((ic::TUNE, t.on_surface, String::new()));
    let width = |i: &(char, u32, String)| 28. + if i.2.is_empty() { 0. } else { text_width(&i.2, Medium, 12.) + 4. };
    let tw: f32 = icons.iter().map(width).sum::<f32>() + 14.;
    let q = Rect::new(w - 8. - tw, y, tw, h);
    pill(v, q); if on(&Hit::Panel, s) { v.rrect(q, h / 2., c(t.on_surface).a(0.07)) }
    let mut x = q.x + 7.;
    for i in &icons { v.icon(x + 14., q.cy(), i.0, 17., c(i.1)); if !i.2.is_empty() { v.label(Rect::new(x + 26., y, 60., h), &i.2, Medium, 12., c(i.1)); } x += width(i) }
    s.hits.add(q, (id, Hit::Panel))
}

/// Days in a month and the weekday (Sunday = 0) of its first day.
pub fn month(y: i32, m: i32) -> (i32, i32) {
    let leap = y % 4 == 0 && y % 100 != 0 || y % 400 == 0;
    let n = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m as usize];
    let (yy, k) = (if m < 2 { y - 1 } else { y }, [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m as usize]);
    (n, (yy + yy.div_euclid(4) - yy.div_euclid(100) + yy.div_euclid(400) + k + 1).rem_euclid(7))
}

pub fn launcher(s: &mut S, v: &mut Canvas) -> Rect {
    let t = s.theme.clone();
    let Some(l) = &s.launch else { return Rect::default() };
    let (id, o) = (l.id, l.open.x.clamp(0., 1.));
    // Shape goes from the clock pill to the card; `o` also fades the contents.
    let pw = text_width(&s.center(), Semi, 13.) + 36.;
    let (w, h) = (pw + (l.w.x - pw) * o, 32. + (l.h.x - 32.).max(0.) * o);
    let r = Rect::new(((LW - w) / 2.).round(), 5. + 1. * o, w, h);
    let rad = 16. + 8. * o;
    v.shadow(Rect::new(r.x, r.y + 4., r.w, r.h), rad, 14. * o + 1., 0.35 * o);
    v.rrect(r, rad, c(t.surface).a(0.94 + 0.06 * o)); v.stroke(r, rad, 1., c(t.outline).a(0.4));
    if o < 0.35 { v.alpha = 1. - o * 2.8; v.text_center(Rect::new(r.x, r.y, r.w, 32.), &s.center(), Semi, 13., c(t.on_surface)) }
    v.alpha = ((o - 0.35) / 0.65).clamp(0., 1.);
    if v.alpha <= 0. { v.alpha = 1.; return r }
    let mut hits = vec![];
    v.clipped(r, |v| {
        let field = Rect::new(r.x + 14., r.y + 14., r.w - 28., 44.);
        v.rrect(field, 22., c(t.surface_high));
        v.icon(field.x + 22., field.cy(), ic::SEARCH, 20., c(t.primary));
        let ir = Rect::new(field.x + 44., field.y, field.w - 60., field.h);
        if l.q.is_empty() { v.label(ir, "Search apps, files, packages, 2+2, > command", Regular, 14.5, c(t.on_surface_dim)); v.rrect(Rect::new(ir.x - 3., ir.cy() - 9., 2., 18.), 1., c(t.primary)) }
        else { let tw = text_width(&l.q, Medium, 15.); let off = (tw - ir.w + 6.).max(0.); v.clipped(ir, |v| { v.label(Rect::new(ir.x - off, ir.y, tw + 40., ir.h), &l.q, Medium, 15., c(t.on_surface)); }); v.rrect(Rect::new(ir.x + tw - off + 2., ir.cy() - 9., 2., 18.), 1., c(t.primary)) }
        if l.q.is_empty() {
            let n = now();
            let left = Rect::new(r.x + 28., r.y + 78., 210., 200.);
            v.text(left.x - 2., left.y, &s.clock(), Bold, if s.conf.clock12 { 42. } else { 58. }, c(t.on_surface));
            v.text(left.x, left.y + 76., &format!("{}, {} {}", ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][n.tm_wday as usize % 7], n.tm_mday, MONTHS[n.tm_mon as usize % 12]), Medium, 14., c(t.primary));
            let up = s.hw.uptime_s; let g = |k: u64| k as f32 / 1048576.;
            for (i, (ico, x)) in [(ic::SCHEDULE, format!("Up {}", if up >= 3600 { format!("{} h {} min", up / 3600, up / 60 % 60) } else { format!("{} min", up / 60) })), (ic::MEMORY, format!("{:.1} of {:.1} GiB used", g(s.hw.mem_used_kb), g(s.hw.mem_total_kb))), (ic::LAN, s.net.online().and_then(|i| i.addr.clone()).unwrap_or("Offline".into()))].into_iter().enumerate() { let y = left.y + 118. + i as f32 * 25.; v.icon(left.x + 8., y + 9., ico, 16., c(t.on_surface_dim)); v.label(Rect::new(left.x + 26., y, 190., 18.), &x, Regular, 12.5, c(t.on_surface_dim)); }
            // Calendar
            let m = n.tm_year * 12 + n.tm_mon + l.month; let (yy, mm) = (1900 + m.div_euclid(12), m.rem_euclid(12)); let (days, first) = month(yy, mm);
            let cal = Rect::new(r.right() - 28. - 224., r.y + 76., 224., 200.); let first = (first + 6) % 7;
            v.label(Rect::new(cal.x + 6., cal.y, 160., 24.), &format!("{} {yy}", MONTHS[mm as usize]), Semi, 13., c(t.on_surface));
            for (i, (ico, d)) in [(ic::CHEVRON_LEFT, -1), (ic::CHEVRON_RIGHT, 1)].into_iter().enumerate() { let q = Rect::new(cal.right() - 56. + i as f32 * 28., cal.y - 2., 28., 28.); v.icon(q.cx(), q.cy(), ico, 18., c(t.on_surface)); hits.push((q, Hit::Month(d))) }
            for (i, d) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() { v.text_center(Rect::new(cal.x + i as f32 * 32., cal.y + 28., 32., 20.), d, Medium, 11., c(t.on_surface_dim)) }
            for d in 1..=days { let k = d - 1 + first; let q = Rect::new(cal.x + (k % 7) as f32 * 32., cal.y + 50. + (k / 7) as f32 * 25., 32., 25.); let today = l.month == 0 && d == n.tm_mday; if today { v.circle(q.cx(), q.cy(), 12.5, c(t.primary)) } v.text_center(q, &d.to_string(), if today { Bold } else { Regular }, 12., c(if today { t.on_primary } else if k % 7 > 4 { t.on_surface_dim } else { t.on_surface })) }
            // Applications
            let y = r.y + 288.;
            for (i, it) in l.items.iter().enumerate().skip(l.top).take(5) { let q = Rect::new(r.x + 20. + (i - l.top) as f32 * 96., y, 96., 80.); let sel = i == l.sel; if sel { v.rrect(q, 16., c(t.surface_high)) } let b = Rect::new(q.cx() - 20., q.y + 9., 40., 40.); v.rrect(b, 13., c(if sel { t.primary } else { t.primary_container })); v.icon(b.cx(), b.cy(), it.icon, 22., c(if sel { t.on_primary } else { t.on_primary_container })); let tw = text_width(&it.title, Medium, 12.).min(88.); v.label(Rect::new(q.cx() - tw / 2., q.y + 53., tw + 1., 20.), &it.title, Medium, 12., c(t.on_surface)); hits.push((q, Hit::Item(i))) }
        } else if l.items.is_empty() { v.text_center(Rect::new(r.x, r.y + 66., r.w, ROW), "Nothing found", Medium, 13.5, c(t.on_surface_dim)) }
        else {
            for (i, it) in l.items.iter().enumerate().skip(l.top).take(8) {
                let q = Rect::new(r.x + 10., r.y + 68. + (i - l.top) as f32 * ROW, r.w - 20., ROW - 2.); let sel = i == l.sel;
                if sel { v.rrect(q, 14., c(t.primary_container)) }
                let fg = if sel { t.on_primary_container } else { t.on_surface };
                v.icon(q.x + 26., q.cy(), it.icon, 22., c(if sel { t.on_primary_container } else { t.primary }));
                let armed = l.armed.is_some_and(|(k, t)| k == i && t.elapsed() < Duration::from_secs(4));
                let hint = if armed { "Press Enter again" } else if sel { it.hint } else { "" }; let hw = if hint.is_empty() { 0. } else { text_width(hint, Medium, 12.) + 20. };
                v.label(Rect::new(q.x + 52., q.y + 6., q.w - 62. - hw, 20.), &it.title, Semi, 14., c(fg)); v.label(Rect::new(q.x + 52., q.y + 26., q.w - 62. - hw, 17.), &it.sub, Regular, 12., c(if sel { fg } else { t.on_surface_dim }).a(if sel { 0.85 } else { 1. }));
                if hw > 0. { let b = Rect::new(q.right() - hw - 8., q.cy() - 12., hw, 24.); v.rrect(b, 12., c(if armed { t.error } else { t.primary })); v.text_center(b, hint, Medium, 12., c(if armed { t.on_error } else { t.on_primary })) }
                hits.push((q, Hit::Item(i)))
            }
        }
    });
    v.alpha = 1.;
    if !l.closing { for (r, h) in hits { s.hits.add(r, (id, h)) } }
    r
}

fn slider(v: &mut Canvas, t: &Theme, r: Rect, icon: char, f: f32) {
    v.rrect(r, r.h / 2., c(t.surface_high));
    let k = Rect::new(r.x, r.y, r.h + (r.w - r.h) * f.clamp(0., 1.), r.h); v.rrect(k, r.h / 2., c(t.primary));
    v.icon(r.x + r.h / 2., r.cy(), icon, 19., c(t.on_primary));
    let p = format!("{:.0}%", f * 100.); let inside = k.w > r.w - 56.; v.label(Rect::new(r.right() - 50., r.y, 44., r.h), &p, Medium, 12., c(if inside { t.on_primary } else { t.on_surface_dim }));
}
fn gauge(v: &mut Canvas, t: &Theme, r: Rect, name: &str, f: f32, val: &str) {
    let (x, y) = (r.cx(), r.y + 38.);
    v.arc(x, y, 30., 1., 6., c(t.surface_high)); v.arc(x, y, 30., f.clamp(0.005, 1.), 6., c(if f > 0.9 { t.error } else { t.primary }));
    v.text_center(Rect::new(x - 30., y - 12., 60., 24.), val, Semi, 13., c(t.on_surface)); v.text_center(Rect::new(r.x, y + 36., r.w, 18.), name, Medium, 11.5, c(t.on_surface_dim))
}
pub fn panel(s: &mut S, v: &mut Canvas) {
    let t = s.theme.clone();
    let Some(p) = &s.panel else { return };
    let (id, page, closing, x, scroll) = (p.id, p.page, p.closing, p.x.x.clamp(0., 1.2), p.scroll);
    let hh = v.height();
    v.ox = (1. - x) * (PW + 24.); v.alpha = x.min(1.);
    let r = Rect::new(8., 8., PW, hh - 24.);
    v.shadow(Rect::new(r.x, r.y + 4., r.w, r.h), 24., 12., 0.3); v.rrect(r, 24., c(t.surface)); v.stroke(r, 24., 1., c(t.outline).a(0.4));
    let mut hits: Vec<(Rect, Hit)> = vec![];
    let over = |h: &Hit| s.over.as_ref().is_some_and(|o| o.0 == id && o.1 == *h);
    // Rail
    let rail = Rect::new(r.x + 8., r.y + 8., 52., r.h - 16.);
    v.rrect(rail, 18., c(t.surface_container));
    for (i, ico) in [ic::DASHBOARD, ic::SPEED, ic::NOTIFICATIONS].into_iter().enumerate() {
        let q = Rect::new(rail.x + 6., rail.y + 6. + i as f32 * 46., 40., 40.);
        if i == page { v.rrect(q, 14., c(t.primary)) } else if over(&Hit::Page(i)) { v.rrect(q, 14., c(t.surface_high)) }
        v.icon(q.cx(), q.cy(), ico, 21., c(if i == page { t.on_primary } else { t.on_surface })); hits.push((q, Hit::Page(i)))
    }
    let low = [(ic::SETTINGS, Hit::Settings), (ic::LOCK, Hit::Lock), (ic::BEDTIME, Hit::Power(PowerAction::Suspend)), (ic::RESTART_ALT, Hit::Power(PowerAction::Reboot)), (ic::POWER_SETTINGS_NEW, Hit::Power(PowerAction::Poweroff))];
    let mut warn = None;
    for (i, (ico, h)) in low.into_iter().enumerate() {
        let q = Rect::new(rail.x + 6., rail.bottom() - 6. - (5 - i) as f32 * 44. + 4., 40., 40.);
        if q.y < rail.y + 150. { continue }
        let armed = s.armed.as_ref().is_some_and(|(k, t)| *k == h && t.elapsed() < Duration::from_secs(4));
        if armed { v.rrect(q, 14., c(t.error)); warn = Some((q, if h == Hit::Power(PowerAction::Reboot) { "Press again to restart" } else { "Press again to power off" })) } else if over(&h) { v.rrect(q, 14., c(t.surface_high)) }
        v.icon(q.cx(), q.cy(), ico, 21., c(if armed { t.on_error } else { t.on_surface })); hits.push((q, h))
    }
    let b = Rect::new(rail.right() + 14., r.y + 18., r.right() - rail.right() - 30., r.h - 36.);
    let title = |v: &mut Canvas, y: f32, x: &str| v.text(b.x, y, x, Semi, 12.5, c(t.on_surface_dim));
    match page {
        0 => {
            v.text(b.x, b.y - 2., "Quick settings", Bold, 19., c(t.on_surface));
            let layout = match s.comp.layout { Some(Layout::Master) => "Master", Some(Layout::Scroll) => "Scrolling", _ => "Split" };
            let nets = s.net.online().and_then(|i| i.addr.clone()).map(|a| a.split('/').next().unwrap_or("").to_string()).unwrap_or(if s.net.enabled { "Not connected".into() } else { "Off".into() });
            let tiles = [(ic::LAN, "Network", nets, s.net.enabled, Hit::Net), (if s.conf.dnd { ic::NOTIFICATIONS_OFF } else { ic::NOTIFICATIONS }, "Do not disturb", if s.conf.dnd { "On".into() } else { "Off".into() }, s.conf.dnd, Hit::Dnd), (ic::NIGHTLIGHT, "Dark theme", if t.dark { "On".into() } else { "Off".into() }, t.dark, Hit::Mode), (ic::WIDGETS, "Layout", layout.to_string(), false, Hit::Layout)];
            for (i, (ico, a, bb, on, h)) in tiles.into_iter().enumerate() {
                let w = (b.w - 8.) / 2.; let q = Rect::new(b.x + (i % 2) as f32 * (w + 8.), b.y + 34. + (i / 2) as f32 * 64., w, 56.);
                v.rrect(q, 18., c(if on { t.primary_container } else { t.surface_container })); if over(&h) { v.rrect(q, 18., c(t.on_surface).a(0.06)) }
                let f = if on { t.on_primary_container } else { t.on_surface }; v.icon(q.x + 22., q.cy(), ico, 20., c(f)); v.label(Rect::new(q.x + 42., q.y + 10., q.w - 48., 18.), a, Semi, 12.5, c(f)); v.label(Rect::new(q.x + 42., q.y + 28., q.w - 48., 16.), &bb, Regular, 11.5, c(f).a(0.8)); hits.push((q, h))
            }
            let mut y = b.y + 176.;
            title(v, y, "Sound and brightness"); y += 24.;
            if let Some(vol) = s.hw.volume { let q = Rect::new(b.x, y, b.w, 38.); slider(v, &t, q, s.vol_icon(), if s.hw.muted { 0. } else { vol as f32 / 100. }); hits.push((q, Hit::Vol)); hits.push((Rect::new(q.x, q.y, 38., 38.), Hit::Mute)); y += 48. } else { v.text(b.x, y, "No sound device", Regular, 12.5, c(t.on_surface_dim)); y += 26. }
            if let Some(k) = s.hw.brightness { let q = Rect::new(b.x, y, b.w, 38.); slider(v, &t, q, ic::BRIGHTNESS_6, k as f32 / 100.); hits.push((q, Hit::Bri)); y += 48. }
            if s.hw.profiles_supported {
                y += 6.; title(v, y, "Power profile"); y += 24.; let q = Rect::new(b.x, y, b.w, 38.); v.rrect(q, 19., c(t.surface_container));
                for (i, (ico, pr)) in [(ic::ECO, PowerProfile::PowerSaver), (ic::BALANCE, PowerProfile::Balanced), (ic::BOLT, PowerProfile::Performance)].into_iter().enumerate() { let k = Rect::new(q.x + i as f32 * q.w / 3., y, q.w / 3., 38.); let on = s.hw.profile == Some(pr); if on { v.rrect(k, 19., c(t.primary)) } v.icon(k.cx(), k.cy(), ico, 19., c(if on { t.on_primary } else { t.on_surface })); hits.push((k, Hit::Profile(pr))) } y += 50.
            }
            if let Some(k) = &s.hw.battery { y += 6.; let q = Rect::new(b.x, y, b.w, 52.); v.rrect(q, 18., c(t.surface_container)); v.icon(q.x + 24., q.cy(), bat_icon(k), 22., c(t.primary)); v.label(Rect::new(q.x + 46., q.y + 8., q.w - 60., 18.), &format!("{}% {}", k.pct, if k.charging { "charging" } else { "on battery" }), Semi, 13., c(t.on_surface)); v.label(Rect::new(q.x + 46., q.y + 27., q.w - 60., 16.), &format!("{:.1} W{}", k.watts, k.health_pct.map(|h| format!(" · health {h}%")).unwrap_or_default()), Regular, 11.5, c(t.on_surface_dim)); }
        }
        1 => {
            v.text(b.x, b.y - 2., "System", Bold, 19., c(t.on_surface));
            let m = s.hw.mem_used_kb as f32 / s.hw.mem_total_kb.max(1) as f32; let d = s.hw.disks.first();
            let w = b.w / 3.; let row = b.y + 38.;
            gauge(v, &t, Rect::new(b.x, row, w, 90.), "Processor", s.hw.cpu_pct / 100., &format!("{:.0}%", s.hw.cpu_pct)); gauge(v, &t, Rect::new(b.x + w, row, w, 90.), "Memory", m, &format!("{:.0}%", m * 100.));
            match s.hw.temp_c { Some(k) => gauge(v, &t, Rect::new(b.x + 2. * w, row, w, 90.), "Temperature", k / 100., &format!("{k:.0}°")), None => { let f = d.map_or(0., |d| d.used_kb as f32 / d.total_kb.max(1) as f32); gauge(v, &t, Rect::new(b.x + 2. * w, row, w, 90.), "Disk", f, &format!("{:.0}%", f * 100.)) } }
            let mut y = b.y + 150.;
            for (n, h, col) in [("Processor, last two minutes", &s.cpu, t.primary), ("Memory", &s.mem, t.accent)] { let q = Rect::new(b.x, y, b.w, 88.); v.rrect(q, 18., c(t.surface_container)); v.text(q.x + 14., q.y + 9., n, Medium, 11.5, c(t.on_surface_dim)); v.clipped(q.inset(1.), |v| v.graph(Rect::new(q.x + 12., q.y + 32., q.w - 24., 46.), h, 60, c(col))); y += 96. }
            y += 4.;
            let g = |k: u64| format!("{:.1} GiB", k as f32 / 1048576.);
            let mut rows = vec![("Used memory", format!("{} of {}", g(s.hw.mem_used_kb), g(s.hw.mem_total_kb))), ("Compressed swap", g(s.hw.swap_used_kb)), ("Clock", format!("{} MHz", s.hw.cpu_mhz)), ("Graphics tier", format!("{}", s.comp.tier)), ("Kernel", s.hw.kernel.clone())];
            if let Some(d) = d { rows.insert(2, ("Disk", format!("{} of {}", g(d.used_kb), g(d.total_kb)))) }
            for (a, k) in rows { if y > b.bottom() - 18. { break } v.text(b.x, y, a, Regular, 12.5, c(t.on_surface_dim)); let w = text_width(&k, Medium, 12.5).min(b.w - 130.); v.label(Rect::new(b.right() - w, y, w + 1., 17.), &k, Medium, 12.5, c(t.on_surface)); y += 25. }
        }
        _ => {
            v.text(b.x, b.y - 2., "Notifications", Bold, 19., c(t.on_surface));
            if s.notes.is_empty() { v.text(b.x, b.y + 38., "You are all caught up.", Regular, 13., c(t.on_surface_dim)); }
            else { let q = Rect::new(b.right() - 62., b.y - 2., 62., 26.); v.rrect(q, 13., c(t.surface_high)); v.text_center(q, "Clear", Medium, 12., c(t.on_surface)); hits.push((q, Hit::Clear)) }
            let area = Rect::new(b.x, b.y + 36., b.w, b.h - 36.); let max = (s.notes.len() as f32 * 82. - area.h).max(0.); let off = scroll.min(max);
            v.clipped(area, |v| for (i, n) in s.notes.iter().rev().enumerate() { let q = Rect::new(b.x, area.y + i as f32 * 82. - off, b.w, 74.); if q.bottom() < area.y || q.y > area.bottom() { continue } note(v, &t, q, n) })
        }
    }
    if let Some((q, w)) = warn { let tw = text_width(w, Medium, 12.) + 24.; let k = Rect::new(q.right() + 12., q.cy() - 14., tw, 28.); v.rrect(k, 14., c(t.error)); v.text_center(k, w, Medium, 12., c(t.on_error)) }
    v.ox = 0.; v.alpha = 1.;
    if !closing { for (r, h) in hits { s.hits.add(r, (id, h)) } }
    if let Some(p) = &mut s.panel { p.scroll = scroll.min((s.notes.len() as f32 * 82. - b.h + 36.).max(0.)) }
}
fn note(v: &mut Canvas, t: &Theme, q: Rect, n: &Note) {
    v.rrect(q, 18., c(t.surface_container));
    let b = Rect::new(q.x + 12., q.cy() - 18., 36., 36.); v.rrect(b, 12., c(if n.urgent { t.error } else { t.primary_container })); v.icon(b.cx(), b.cy(), if n.urgent { ic::WARNING } else { ic::NOTIFICATIONS }, 19., c(if n.urgent { t.on_error } else { t.on_primary_container }));
    let x = b.right() + 12.; let w = q.right() - x - 14.; let tw = text_width(&n.time, Regular, 11.);
    v.label(Rect::new(x, q.y + 9., w - tw - 8., 16.), &n.app, Medium, 11.5, c(t.primary)); v.text(q.right() - 14. - tw, q.y + 10., &n.time, Regular, 11., c(t.on_surface_dim));
    v.label(Rect::new(x, q.y + 26., w, 19.), &n.title, Semi, 13.5, c(t.on_surface)); v.label(Rect::new(x, q.y + 46., w, 17.), &n.body, Regular, 12., c(t.on_surface_dim));
}
pub fn toasts(s: &mut S, v: &mut Canvas, id: Id) {
    let t = s.theme.clone();
    for (i, k) in s.live_notes.clone().iter().rev().enumerate() { let Some(n) = s.notes.iter().find(|n| n.id == *k) else { continue }; let q = Rect::new(8., 8. + i as f32 * 84., 340., 76.); v.rrect(q, 20., c(t.outline).a(0.5)); note(v, &t, q.inset(1.), n); s.hits.add(q, (id, Hit::Toast(*k))) }
}
pub fn osd(s: &mut S, v: &mut Canvas) {
    let t = &s.theme;
    let Some(o) = &s.osd else { return };
    v.alpha = o.a.x.clamp(0., 1.); v.oy = (1. - o.a.x) * 14.;
    let r = Rect::new(10., 10., 280., 52.);
    v.rrect(r, 26., c(t.surface).a(0.97)); v.stroke(r, 26., 1., c(t.outline).a(0.4)); v.icon(r.x + 28., r.cy(), o.icon, 22., c(t.primary));
    let b = Rect::new(r.x + 54., r.cy() - 4., 170., 8.); v.rrect(b, 4., c(t.surface_high)); if o.val > 0. { v.rrect(Rect { w: (b.w * o.val).max(8.), ..b }, 4., c(t.primary)) }
    v.text_center(Rect::new(b.right() + 4., r.y, 48., r.h), &format!("{:.0}", o.val * 100.), Semi, 13., c(t.on_surface)); v.alpha = 1.; v.oy = 0.
}
pub fn lock(s: &mut S, v: &mut Canvas) {
    let t = &s.theme;
    let Some(l) = &s.lock else { return };
    let (w, h) = (v.width(), v.height());
    v.clear(c(t.surface));
    if let Some(i) = &l.wall { v.image(Rect::new(0., 0., w, h), i, 0.); v.rrect(Rect::new(0., 0., w, h), 0., c(t.surface).a(0.45)) }
    let n = now(); let y = (h * 0.2).round();
    v.text_center(Rect::new(0., y, w, 130.), &s.clock(), Bold, 104., c(t.on_surface));
    v.text_center(Rect::new(0., y + 126., w, 28.), &format!("{}, {} {}", ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][n.tm_wday as usize % 7], n.tm_mday, MONTHS[n.tm_mon as usize % 12]), Medium, 18., c(t.on_surface));
    let r = Rect::new(((w - 320.) / 2.).round() + l.shake.x, (h * 0.62).round(), 320., 52.);
    v.rrect(r, 26., c(t.surface).a(0.92)); v.stroke(r, 26., 1.5, if l.msg.is_empty() { c(t.outline).a(0.6) } else { c(t.error) });
    v.icon(r.x + 26., r.cy(), ic::LOCK, 20., c(t.primary));
    if l.busy { v.label(Rect::new(r.x + 50., r.y, 240., r.h), "Checking…", Regular, 14., c(t.on_surface_dim)); }
    else if l.pass.is_empty() { v.label(Rect::new(r.x + 50., r.y, 240., r.h), "Enter your password", Regular, 14., c(t.on_surface_dim)); }
    else { for i in 0..l.pass.chars().count().min(18) { v.circle(r.x + 56. + i as f32 * 14., r.cy(), 4., c(t.on_surface)) } }
    let below = Rect::new(0., r.bottom() + 12., w, 22.);
    if !l.msg.is_empty() { v.text_center(below, &l.msg, Medium, 13.5, c(t.error)) } else if !std::path::Path::new("/run/deployment").exists() { v.text_center(below, "Live session password: live", Regular, 13., c(t.on_surface_dim)) }
    if let Some(b) = &s.hw.battery { v.text_center(Rect::new(0., h - 48., w, 20.), &format!("{}%{}", b.pct, if b.charging { ", charging" } else { "" }), Medium, 13., c(t.on_surface_dim)) }
}

#[cfg(test)]
mod tests {
    #[test] fn calendar() { assert_eq!(super::month(2026, 11), (31, 2)); assert_eq!(super::month(2024, 1), (29, 4)); assert_eq!(super::month(2000, 0), (31, 6)); assert_eq!(super::month(1900, 1).0, 28) }
}
