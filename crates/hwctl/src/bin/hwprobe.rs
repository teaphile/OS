//! One-shot hardware report; works without any daemon, including from the recovery shell.
fn main() {
    let mut s = hwctl::Sampler::default(); s.tick(); std::thread::sleep(std::time::Duration::from_millis(200)); s.tick();
    let h = s.snapshot(None);
    if std::env::args().any(|a| a == "--json") { println!("{}", serde_json::to_string_pretty(&h).unwrap_or_default()); return }
    println!("board     {}\nfirmware  {}\nkernel    {}\ncpu       {} ({} threads)\nmemory    {} MiB used of {} MiB\nswap      {} MiB (zram)\ngpu       {}", h.board, h.firmware, h.kernel, h.cpu_model, h.cpu_cores, h.mem_used_kb / 1024, h.mem_total_kb / 1024, h.swap_total_kb / 1024, h.gpu);
    let has = |f: &str| if h.cpu_model.is_empty() { false } else { std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines().find(|l| l.starts_with("flags")).is_some_and(|l| l.split(' ').any(|x| x == f)) };
    println!("cpu level {}", if has("avx512f") { "x86-64-v4" } else if has("avx2") { "x86-64-v3" } else if has("sse4_2") { "x86-64-v2" } else { "x86-64-v1" });
    let mut cards: Vec<String> = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("card") && !n.contains('-')).collect(); cards.sort();
    for c in cards { let (t, why) = hwctl::gpu_tier(&c); println!("{c}     tier {t} ({why})") }
    if let Some(b) = h.battery { println!("battery   {}%{} {:.1} W", b.pct, if b.charging { " charging" } else { "" }, b.watts) }
}
