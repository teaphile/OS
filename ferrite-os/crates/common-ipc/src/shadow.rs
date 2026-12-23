//! SHA-512-crypt (`$6$`) so /etc/shadow stays compatible with every other Linux tool.
use sha2::{Digest, Sha512};
const B64: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

pub fn sha512_crypt(key: &[u8], salt: &str, rounds: u32, explicit: bool) -> String {
    let salt = &salt.as_bytes()[..salt.len().min(16)];
    let b = Sha512::new().chain_update(key).chain_update(salt).chain_update(key).finalize();
    let mut a = Sha512::new().chain_update(key).chain_update(salt);
    let fill = |h: &mut Sha512, src: &[u8], mut n: usize| while n > 0 { let k = n.min(64); h.update(&src[..k]); n -= k };
    fill(&mut a, &b, key.len());
    let mut n = key.len();
    while n > 0 { if n & 1 == 1 { a.update(b) } else { a.update(key) } n >>= 1 }
    let mut a = a.finalize();
    let mut dp = Sha512::new(); for _ in 0..key.len() { dp.update(key) }
    let dp = dp.finalize(); let p: Vec<u8> = dp.iter().cycle().take(key.len()).copied().collect();
    let mut ds = Sha512::new(); for _ in 0..16 + a[0] as usize { ds.update(salt) }
    let ds = ds.finalize(); let s: Vec<u8> = ds.iter().cycle().take(salt.len()).copied().collect();
    for i in 0..rounds {
        let mut c = Sha512::new();
        if i & 1 == 1 { c.update(&p) } else { c.update(a) }
        if i % 3 != 0 { c.update(&s) }
        if i % 7 != 0 { c.update(&p) }
        if i & 1 == 1 { c.update(a) } else { c.update(&p) }
        a = c.finalize();
    }
    let mut out = String::from("$6$");
    if explicit { out += &format!("rounds={rounds}$") }
    out += std::str::from_utf8(salt).unwrap_or(""); out.push('$');
    let mut enc = |x: u8, y: u8, z: u8, n: usize| { let mut w = (x as u32) << 16 | (y as u32) << 8 | z as u32; for _ in 0..n { out.push(B64[(w & 63) as usize] as char); w >>= 6 } };
    for i in 0..21 { let t = [i, i + 21, i + 42]; let r = i % 3; enc(a[t[r]], a[t[(r + 1) % 3]], a[t[(r + 2) % 3]], 4) }
    enc(0, 0, a[63], 2);
    out
}

pub fn verify(password: &str, hash: &str) -> bool {
    let Some(rest) = hash.strip_prefix("$6$") else { return false };
    let mut parts = rest.split('$');
    let (Some(mut salt), mut rounds, mut explicit) = (parts.next(), 5000, false) else { return false };
    if let Some(r) = salt.strip_prefix("rounds=") {
        rounds = r.parse::<u32>().unwrap_or(5000).clamp(1000, 5_000_000); explicit = true;
        let Some(s) = parts.next() else { return false }; salt = s;
    }
    let got = sha512_crypt(password.as_bytes(), salt, rounds, explicit);
    got.len() == hash.len() && got.bytes().zip(hash.bytes()).fold(0, |a, (x, y)| a | (x ^ y)) == 0
}

pub fn verify_user(user: &str, password: &str) -> bool {
    std::fs::read_to_string("/etc/shadow").ok()
        .and_then(|s| s.lines().find_map(|l| { let mut f = l.split(':'); (f.next()? == user).then(|| f.next().map(str::to_string))? }))
        .is_some_and(|h| verify(password, &h))
}

#[cfg(test)]
mod tests {
    use super::*;
    // Vectors cross-checked against glibc's crypt(3).
    #[test]
    fn spec_vectors() {
        assert_eq!(sha512_crypt(b"Hello world!", "saltstring", 5000, false),
            "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJuesI68u4OTLiBFdcbYEdFCoEOfaS35inz1");
        assert!(verify("Hello world!", "$6$rounds=10000$saltstringsaltst$OW1/O6BYHV6BcXZu8QVeXbDWra3Oeqh0sbHbbMCVNSnCM/UrjmM0Dp8vOuZeHBy/YTBmSK6H9qs/y3RnOaw5v."));
        assert!(!verify("hello world!", "$6$rounds=10000$saltstringsaltst$OW1/O6BYHV6BcXZu8QVeXbDWra3Oeqh0sbHbbMCVNSnCM/UrjmM0Dp8vOuZeHBy/YTBmSK6H9qs/y3RnOaw5v."));
    }
    #[test]
    fn locked_accounts_never_verify() { for h in ["!", "*", "", "$6$", "$1$a$b"] { assert!(!verify("", h)) } }
}
