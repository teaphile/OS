//! Hardware access through sysfs, procfs and ioctls. No udev, no D-Bus.
use common_ipc::{Battery, Disk, HwSnapshot, PowerProfile};
use std::fs;
use std::path::{Path, PathBuf};
pub mod mixer;

pub fn rd(p: impl AsRef<Path>) -> Option<String> { fs::read_to_string(p).ok().map(|s| s.trim().to_string()) }
pub fn num(p: impl AsRef<Path>) -> Option<f64> { rd(p)?.parse().ok() }
fn dir(p: &str) -> Vec<PathBuf> { let mut v: Vec<_> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect(); v.sort(); v }

/// Prefer firmware/platform backlights over raw GPU ones, as the kernel documentation recommends.
pub fn backlight() -> Option<PathBuf> {
    let v = dir("/sys/class/backlight");
    ["firmware", "platform", "raw"].iter().find_map(|t| v.iter().find(|p| rd(p.join("type")).as_deref() == Some(t)).cloned())
}
/// The slider is perceptual (squared) so low steps stay usable; never fully dark.
pub fn set_brightness(pct: u8) -> std::io::Result<()> {
    let b = backlight().ok_or_else(|| std::io::Error::other("no backlight on this machine"))?;
    let max = num(b.join("max_brightness")).unwrap_or(100.); let p = pct.clamp(1, 100) as f64 / 100.;
    fs::write(b.join("brightness"), format!("{}", (p * p * max).max(1.).round() as u64))
}
pub fn brightness() -> Option<u8> { let b = backlight()?; Some(((num(b.join("brightness"))? / num(b.join("max_brightness"))?).sqrt() * 100.).round() as u8) }

pub fn battery() -> Option<Battery> {
    let b = dir("/sys/class/power_supply").into_iter().find(|p| rd(p.join("type")).as_deref() == Some("Battery") && rd(p.join("scope")).as_deref() != Some("Device"))?;
    let g = |f: &str| num(b.join(f));
    // Firmware reports either energy (µWh/µW) or charge (µAh/µA).
    let watts = g("power_now").map(|p| p / 1e6).or_else(|| Some(g("current_now")? / 1e6 * g("voltage_now")? / 1e6)).unwrap_or(0.);
    let health = g("energy_full").zip(g("energy_full_design")).or_else(|| g("charge_full").zip(g("charge_full_design"))).map(|(a, b)| (a / b * 100.).clamp(0., 100.) as u8);
    let pct = g("capacity").or_else(|| Some(g("energy_now")? / g("energy_full")? * 100.))?;
    Some(Battery { pct: pct.clamp(0., 100.) as u8, charging: matches!(rd(b.join("status")).as_deref(), Some("Charging" | "Full" | "Not charging")), watts: watts.abs() as f32, health_pct: health })
}
pub fn ac_online() -> bool { let v = dir("/sys/class/power_supply"); let m: Vec<_> = v.iter().filter(|p| rd(p.join("type")).as_deref() == Some("Mains")).collect(); m.is_empty() || m.iter().any(|p| rd(p.join("online")).as_deref() == Some("1")) }

fn cpufreq() -> Vec<PathBuf> { dir("/sys/devices/system/cpu/cpufreq").into_iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("policy"))).collect() }
pub fn set_profile(p: PowerProfile) -> std::io::Result<()> {
    let pp = "/sys/firmware/acpi/platform_profile"; let mut done = false;
    if Path::new(pp).exists() { let w = match p { PowerProfile::Performance => "performance", PowerProfile::Balanced => "balanced", PowerProfile::PowerSaver => "low-power" }; done |= fs::write(pp, w).is_ok() }
    for c in cpufreq() {
        let avail = rd(c.join("scaling_available_governors")).unwrap_or_default();
        let want: &[&str] = match p { PowerProfile::Performance => &["performance"], PowerProfile::Balanced => &["schedutil", "powersave"], PowerProfile::PowerSaver => &["powersave"] };
        if let Some(g) = want.iter().find(|g| avail.split_whitespace().any(|a| a == **g)) { done |= fs::write(c.join("scaling_governor"), g).is_ok() }
        let epp = match p { PowerProfile::Performance => "performance", PowerProfile::Balanced => "balance_performance", PowerProfile::PowerSaver => "power" };
        let _ = fs::write(c.join("energy_performance_preference"), epp);
    }
    if done { Ok(()) } else { Err(std::io::Error::other("this machine exposes no power profile or cpufreq control")) }
}
pub fn profiles_supported() -> bool { !cpufreq().is_empty() || Path::new("/sys/firmware/acpi/platform_profile").exists() }

fn temperature() -> Option<f32> {
    let hw = dir("/sys/class/hwmon").into_iter().find(|h| matches!(rd(h.join("name")).as_deref(), Some("coretemp" | "k10temp" | "zenpower"))).and_then(|h| num(h.join("temp1_input")));
    hw.or_else(|| dir("/sys/class/thermal").iter().filter(|p| p.join("temp").exists()).filter_map(|p| num(p.join("temp"))).reduce(f64::max)).map(|t| t as f32 / 1000.)
}

fn pci_gpus() -> Vec<(String, String)> {
    dir("/sys/bus/pci/devices").into_iter().filter(|d| rd(d.join("class")).is_some_and(|c| c.starts_with("0x03"))).map(|d| {
        let v = match rd(d.join("vendor")).as_deref() { Some("0x8086") => "Intel", Some("0x1002") => "AMD", Some("0x10de") => "NVIDIA", Some("0x1af4") => "VirtIO", Some("0x1234") => "QEMU VGA", Some("0x1b36") => "Red Hat QXL", Some("0x15ad") => "VMware", Some("0x1013") => "Cirrus", _ => "Unknown" };
        let drv = fs::read_link(d.join("driver")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or("no driver".into());
        (format!("{v} [{}]", rd(d.join("device")).unwrap_or_default().trim_start_matches("0x")), drv)
    }).collect()
}
pub fn gpu_name() -> String { let v = pci_gpus(); if v.is_empty() { "none".into() } else { v.iter().map(|(n, d)| format!("{n} ({d})")).collect::<Vec<_>>().join(", ") } }

/// What the renderer can use, decided from the DRM driver behind a card node.
/// Tier 1: modern GPU; 2: legacy GPU; 3: scan-out only.
pub fn gpu_tier(card: &str) -> (u8, String) {
    let dev = Path::new("/sys/class/drm").join(card).join("device");
    let drv = fs::read_link(dev.join("driver")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
    let render = dir("/sys/class/drm").iter().any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("renderD")));
    let id = rd(dev.join("device")).and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(0);
    match drv.as_str() {
        _ if !render => (3, format!("{} has no render node", if drv.is_empty() { "firmware framebuffer" } else { &drv })),
        // Sandy/Ivy Bridge/Haswell and older: 0x01xx/0x04xx/0x0Axx/0x0Dxx/0x2xxx.
        "i915" if matches!(id >> 8, 0x01 | 0x04 | 0x0a | 0x0c | 0x0d | 0x00 | 0x20..=0x2f) => (2, "legacy Intel graphics".into()),
        "i915" | "xe" | "amdgpu" | "nvidia-drm" => (1, format!("{drv} render node")),
        "radeon" | "nouveau" => (2, format!("{drv} render node")),
        // A render node also exists without VirGL, so ask nothing more of it than 2D here.
        d => (3, format!("{d}: no 3D acceleration detected")),
    }
}

#[derive(Default)]
pub struct Sampler { last: (f64, f64), cpu: f32 }
impl Sampler {
    pub fn tick(&mut self) {
        let s = fs::read_to_string("/proc/stat").unwrap_or_default();
        let v: Vec<f64> = s.lines().next().unwrap_or("").split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        if v.len() < 5 { return }
        let (idle, total) = (v[3] + v[4], v[..v.len().min(8)].iter().sum::<f64>());
        let (di, dt) = (idle - self.last.0, total - self.last.1);
        if dt > 0. && self.last.1 > 0. { self.cpu = ((1. - di / dt) * 100.).clamp(0., 100.) as f32 }
        self.last = (idle, total);
    }
    pub fn snapshot(&self, profile: Option<PowerProfile>) -> HwSnapshot {
        let mi = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let m = |k: &str| mi.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
        let ci = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let c = |k: &str| ci.lines().find_map(|l| { let (a, b) = l.split_once(':')?; (a.trim() == k).then(|| b.trim().to_string()) });
        let zr: Vec<f64> = rd("/sys/block/zram0/mm_stat").unwrap_or_default().split_whitespace().filter_map(|x| x.parse().ok()).collect();
        let mix = mixer::Mixer::open().ok();
        let disks = fs::read_to_string("/proc/mounts").unwrap_or_default().lines().filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            if !matches!(f[2], "ext4" | "btrfs" | "vfat" | "overlay" | "exfat") || ["/home", "/var"].contains(&f[1]) { return None }
            let p = std::ffi::CString::new(f[1]).ok()?; let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statvfs(p.as_ptr(), &mut s) } != 0 { return None }
            Some(Disk { name: f[0].rsplit('/').next()?.into(), mount: f[1].into(), total_kb: s.f_blocks * s.f_frsize / 1024, used_kb: (s.f_blocks - s.f_bfree) * s.f_frsize / 1024 })
        }).collect();
        HwSnapshot {
            cpu_model: c("model name").unwrap_or_else(|| "unknown".into()), cpu_cores: ci.lines().filter(|l| l.starts_with("processor")).count() as u32, cpu_pct: self.cpu,
            cpu_mhz: num("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq").map(|k| (k / 1000.) as u32).or_else(|| c("cpu MHz")?.parse::<f64>().ok().map(|x| x as u32)).unwrap_or(0),
            load1: rd("/proc/loadavg").and_then(|s| s.split(' ').next()?.parse().ok()).unwrap_or(0.),
            mem_total_kb: m("MemTotal"), mem_used_kb: m("MemTotal").saturating_sub(m("MemAvailable")), swap_total_kb: m("SwapTotal"), swap_used_kb: m("SwapTotal") - m("SwapFree"),
            zram_ratio: if zr.len() > 1 && zr[1] > 0. { (zr[0] / zr[1]) as f32 } else { 0. }, temp_c: temperature(), battery: battery(), ac_online: ac_online(), brightness: brightness(),
            volume: mix.as_ref().and_then(|x| x.volume()), muted: mix.as_ref().is_some_and(|x| x.muted()), profile, profiles_supported: profiles_supported(), disks, gpu: gpu_name(),
            board: [rd("/sys/class/dmi/id/sys_vendor"), rd("/sys/class/dmi/id/product_name")].into_iter().flatten().collect::<Vec<_>>().join(" "),
            firmware: if Path::new("/sys/firmware/efi").exists() { "UEFI".into() } else { "BIOS".into() },
            kernel: rd("/proc/sys/kernel/osrelease").unwrap_or_default(), uptime_s: rd("/proc/uptime").and_then(|s| s.split('.').next()?.parse().ok()).unwrap_or(0),
        }
    }
}
