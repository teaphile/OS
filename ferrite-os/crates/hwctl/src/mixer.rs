//! Minimal ALSA control client: finds the main playback volume and mute switch on the first card that has one.
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

#[repr(C)] #[derive(Clone, Copy)]
struct ElemId { numid: u32, iface: i32, device: u32, subdevice: u32, name: [u8; 44], index: u32 }
#[repr(C)] struct ElemList { offset: u32, space: u32, used: u32, count: u32, pids: *mut ElemId, reserved: [u8; 50] }
#[repr(C)] struct ElemInfo { id: ElemId, typ: i32, access: u32, count: u32, owner: i32, min: libc::c_long, max: libc::c_long, step: libc::c_long, rest: [u8; 104], reserved: [u8; 64] }
#[repr(C)] struct ElemValue { id: ElemId, indirect: u32, value: [libc::c_long; 128], reserved: [u8; 128] }

const fn iowr(nr: u32, size: usize) -> libc::c_int { ((3u32 << 30) | ((size as u32) << 16) | ((b'U' as u32) << 8) | nr) as libc::c_int }

pub struct Mixer { f: File, vol: ElemId, range: (i64, i64), sw: Option<ElemId> }
impl Mixer {
    pub fn open() -> io::Result<Mixer> { (0..4).find_map(|c| Self::card(c).ok()).ok_or_else(|| io::Error::other("no sound card with a playback volume")) }
    fn card(n: u32) -> io::Result<Mixer> {
        let f = File::options().read(true).write(true).open(format!("/dev/snd/controlC{n}"))?;
        let mut l: ElemList = unsafe { std::mem::zeroed() };
        ctl(&f, iowr(0x10, size_of::<ElemList>()), &mut l)?;
        let mut ids = vec![unsafe { std::mem::zeroed::<ElemId>() }; l.count as usize];
        l.space = l.count; l.pids = ids.as_mut_ptr(); ctl(&f, iowr(0x10, size_of::<ElemList>()), &mut l)?;
        let find = |want: &[&str]| want.iter().find_map(|w| ids.iter().find(|i| { let e = i.name.iter().position(|c| *c == 0).unwrap_or(44); &i.name[..e] == w.as_bytes() }).copied());
        let vol = find(&["Master Playback Volume", "PCM Playback Volume", "Speaker Playback Volume", "Headphone Playback Volume", "Line Out Playback Volume"]).ok_or_else(|| io::Error::other("no volume control"))?;
        let sw = find(&["Master Playback Switch", "PCM Playback Switch", "Speaker Playback Switch", "Headphone Playback Switch", "Line Out Playback Switch"]);
        let mut i: ElemInfo = unsafe { std::mem::zeroed() }; i.id = vol; ctl(&f, iowr(0x11, size_of::<ElemInfo>()), &mut i)?;
        Ok(Mixer { f, vol, range: (i.min, i.max), sw })
    }
    fn get(&self, id: ElemId) -> Option<i64> { let mut v: ElemValue = unsafe { std::mem::zeroed() }; v.id = id; ctl(&self.f, iowr(0x12, size_of::<ElemValue>()), &mut v).ok()?; Some(v.value[0]) }
    fn set(&self, id: ElemId, x: i64) -> io::Result<()> { let mut v: ElemValue = unsafe { std::mem::zeroed() }; v.id = id; for c in &mut v.value[..8] { *c = x } ctl(&self.f, iowr(0x13, size_of::<ElemValue>()), &mut v) }
    pub fn volume(&self) -> Option<u8> { let (a, b) = self.range; (b > a).then(|| ((self.get(self.vol).unwrap_or(a) - a) * 100 / (b - a)) as u8) }
    pub fn set_volume(&self, pct: u8) -> io::Result<()> { let (a, b) = self.range; self.set(self.vol, a + ((b - a) * pct.min(100) as i64 + 50) / 100) }
    pub fn muted(&self) -> bool { self.sw.and_then(|s| self.get(s)).is_some_and(|v| v == 0) }
    pub fn set_mute(&self, m: bool) -> io::Result<()> { self.sw.map_or(Ok(()), |s| self.set(s, !m as i64)) }
}
fn ctl<T>(f: &File, req: libc::c_int, a: &mut T) -> io::Result<()> { if unsafe { libc::ioctl(f.as_raw_fd(), req, a as *mut T) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) } }

#[cfg(test)]
mod tests {
    use super::*;
    // Sizes from the kernel ABI (include/uapi/sound/asound.h); the ioctl numbers encode them.
    #[test] fn abi_sizes() { assert_eq!((size_of::<ElemId>(), size_of::<ElemList>(), size_of::<ElemInfo>(), size_of::<ElemValue>()), (64, 80, 272, 1224)) }
}
