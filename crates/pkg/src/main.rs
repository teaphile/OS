use pkg::*;
use std::path::Path;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect(); let db = Db::system();
    if let Err(e) = run(&db, a.first().map_or("", |s| s), a.get(1..).unwrap_or(&[])) { eprintln!("pkg: {e}"); if e.contains("Permission denied") || e.contains("Read-only") { eprintln!("     system packages need root: sudo pkg ...") } std::process::exit(1) }
}
fn run(db: &Db, c: &str, a: &[String]) -> R<()> {
    match c {
        "install" | "add" if !a.is_empty() => { let g = db.install(a)?; println!("generation {} active ({} packages)", g.id, g.packages.len()) }
        "remove" if !a.is_empty() => println!("generation {} active", db.remove(a)?.id),
        "list" => for (n, s) in db.current().packages { println!("{n:<20} {}", db.manifest(&s).map(|m| format!("{:<10} {}", m.version, m.summary)).unwrap_or(s)) },
        "search" => for e in db.search(a.first().map_or("", |s| s)) { println!("{:<20} {:<10} {}", e.name, e.version, e.summary) },
        "history" => { let c = db.current().id; for g in db.generations() { println!("{} {:>3}  {:<30} {} packages", if g.id == c { "*" } else { " " }, g.id, g.reason, g.packages.len()) } }
        "rollback" => println!("generation {} active", db.rollback(a.first().and_then(|s| s.parse().ok()))?),
        "verify" => { let b = db.verify()?; if b.is_empty() { println!("all files intact") } else { return Err(format!("modified files:\n  {}", b.join("\n  "))) } }
        "gc" => println!("removed {} store entries", db.gc(a.first().and_then(|s| s.parse().ok()).unwrap_or(3))?),
        // pkg build DIR NAME VERSION OUT [SUMMARY] [DEP...]
        "build" if a.len() >= 4 => println!("{}", build(Path::new(&a[0]), Manifest { name: a[1].clone(), version: a[2].clone(), summary: a.get(4).cloned().unwrap_or_default(), depends: a.get(5..).unwrap_or(&[]).to_vec(), ..Default::default() }, Path::new(&a[3]))?.display()),
        "index" if a.len() == 1 => println!("{} packages indexed", write_index(Path::new(&a[0]))?),
        _ => { println!("usage: pkg install|remove NAME|FILE...   pkg list|search [TEXT]|history|verify\n       pkg rollback [GEN]   pkg gc [KEEP]   pkg build DIR NAME VERSION OUT [SUMMARY] [DEP...]   pkg index DIR") }
    } Ok(())
}
