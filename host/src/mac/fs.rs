//! Real directories behind the guest's paths on macOS. /system and /apex are read-only. Uses libc and Mach VM; no Linux raw syscalls.
use crate::ahead;
use crate::disk;
use tinydroid_core::vfs::*;
use std::sync::atomic::Ordering::Relaxed;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CString;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

/// What is mapped where, so that memory can be given back without losing data.
#[derive(Clone, Copy)]
struct M { end: usize, anon: bool, clean: bool, prot: i32, private: bool }
static MAPS: std::sync::Mutex<BTreeMap<usize, M>> = std::sync::Mutex::new(BTreeMap::new());
static FILES: std::sync::Mutex<Vec<(usize, usize, bool)>> = std::sync::Mutex::new(Vec::new());
static STALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn stale() { STALE.store(true, std::sync::atomic::Ordering::Relaxed); }
fn carve(t: &mut BTreeMap<usize, M>, a: usize, e: usize) -> Vec<(usize, M)> {
    let mut o = vec![];
    let ks: Vec<usize> = t.range(..a).next_back().map(|x| *x.0).into_iter().chain(t.range(a..e).map(|x| *x.0)).collect();
    for k in ks {
        let m = t[&k];
        if m.end <= a { continue; }
        if !m.anon { stale(); }
        t.remove(&k);
        if k < a { t.insert(k, M { end: a, ..m }); }
        if m.end > e { t.insert(e, m); }
        o.push((k.max(a), M { end: m.end.min(e), ..m }));
    }
    o
}
fn up(n: usize) -> usize { (n + 4095) & !4095 }

const ARENA: usize = 1 << 30;
struct Arena { lo: usize, top: usize, free: BTreeMap<usize, usize> }
static PLACE: std::sync::Mutex<Arena> = std::sync::Mutex::new(Arena { lo: 0, top: 0, free: BTreeMap::new() });
static LO: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TOP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn arena() -> (usize, usize) {
    if LO.load(Relaxed) == 0 {
        let p = unsafe { libc::mmap(std::ptr::null_mut(), ARENA, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
        if p != libc::MAP_FAILED { LO.store(p as usize, Relaxed); TOP.store(p as usize, Relaxed); let mut t = PLACE.lock().unwrap(); t.lo = p as usize; t.top = t.lo; }
    }
    (LO.load(Relaxed), (TOP.load(Relaxed) - LO.load(Relaxed)) / 4096)
}
fn inside(a: usize) -> bool { let l = LO.load(Relaxed); l != 0 && a >= l && a - l < ARENA }

static CAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static CAGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn cage() -> (usize, usize) { let l = CAGE.load(Relaxed); (l, CAGED.load(Relaxed).saturating_sub(l) / 4096) }
fn enter(a: usize, e: usize) {
    if inside(a) { return; }
    if CAGE.load(Relaxed) == 0 {
        let t = MAPS.lock().unwrap();
        match t.range(..=a).next_back() { Some((k, m)) if m.end >= e && m.end - k >= ARENA && m.anon && m.private && m.prot == 0 => { CAGED.store(*k, Relaxed); CAGE.store(*k, Relaxed); } _ => return }
    }
    if caged(a) { CAGED.fetch_max(e.min(CAGE.load(Relaxed) + ARENA), Relaxed); }
}
fn caged(a: usize) -> bool { let l = CAGE.load(Relaxed); l != 0 && a >= l && a - l < ARENA }
fn kept(a: usize) -> bool { inside(a) || caged(a) }
fn find(n: usize) -> Option<usize> {
    arena();
    let mut t = PLACE.lock().unwrap();
    if t.lo == 0 { return None; }
    if let Some((a, l)) = t.free.iter().find(|x| *x.1 >= n).map(|x| (*x.0, *x.1)) { t.free.remove(&a); if l > n { t.free.insert(a + n, l - n); } return Some(a); }
    if t.top + n > t.lo + ARENA { return None; }
    t.top += n;
    TOP.store(t.top, Relaxed);
    Some(t.top - n)
}
fn leave(a: usize, n: usize) {
    unsafe { libc::mmap(a as *mut libc::c_void, n, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_FIXED, -1, 0); }
    let mut t = PLACE.lock().unwrap();
    let (mut a, mut n) = (a, n);
    if let Some(l) = t.free.remove(&(a + n)) { n += l; }
    if let Some((b, l)) = t.free.range(..a).next_back().map(|x| (*x.0, *x.1)) { if b + l == a { t.free.remove(&b); a = b; n += l; } }
    t.free.insert(a, n);
}
fn put(a: usize, n: usize, m: Option<M>) { let mut t = MAPS.lock().unwrap(); let e = a + up(n); carve(&mut t, a, e); if let Some(m) = m { if !m.anon { stale(); } t.insert(a, M { end: e, ..m }); } }
pub fn note(a: usize, n: usize) { put(a, n, Some(M { end: 0, anon: false, clean: true, prot: 1, private: true })); }
pub fn is_file(d: &[u8]) -> bool { let a = d.as_ptr() as usize; let t = MAPS.lock().unwrap(); t.range(..=a).next_back().map_or(false, |x| x.1.clean && a + d.len() <= x.1.end) }

#[cfg(feature = "lazy")]
pub static WATCH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "lazy")]
pub fn hide(a: usize, n: usize) {
    if a & 0xfff != 0 { return; }
    unsafe { libc::mprotect(a as *mut libc::c_void, up(n), libc::PROT_NONE); }
    tinydroid_core::mem::add(a, n, a as u32, |_, o, p, n| { if WATCH.load(std::sync::atomic::Ordering::Relaxed) == p as usize - o as usize { eprintln!("FILL {o:x}\n{}", std::backtrace::Backtrace::force_capture()); } unsafe { libc::mprotect(p as *mut libc::c_void, up(n), libc::PROT_READ); } });
}

/// Drop what can be read again from a file and, if `deep`, pages that hold only zeros and what is free in the program's heap.
pub fn reclaim(deep: bool, most: u64) -> (usize, usize, bool) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let from = NEXT.swap(0, Relaxed);
    let began = std::time::Instant::now();
    let late = |p: usize| { let l = most != u64::MAX && began.elapsed().as_nanos() as u64 >= most; if l { NEXT.store(p, Relaxed); } l };
    let alone = tinydroid_core::hands::alone();
    let t = MAPS.lock().unwrap();
    let (mut f, mut z) = (0, 0);
    let mut inc = vec![0u8; 4096];
    let mut l = FILES.lock().unwrap();
    if STALE.swap(false, Relaxed) {
        l.clear();
        for (&a, m) in t.iter().filter(|x| !x.1.anon) {
            let ask = !m.clean && m.private;
            match l.last_mut() { Some(x) if x.1 == a && x.2 == ask => x.1 = m.end, _ => l.push((a, m.end, ask)) }
        }
        l.shrink_to_fit();
    }
    for &(a, e, ask) in l.iter() {
        if e <= from { continue; }
        let mut p = a.max(from);
        if !ask {
            while p < e { let n = (e - p).min(2 << 20); unsafe { libc::madvise(p as *mut libc::c_void, n, libc::MADV_DONTNEED); } f += n; p += n; if late(p) { return (f, 0, false); } }
            continue;
        }
        if !alone { continue; }
        while p < e {
            let n = ((e - p) / 4096).min(512);
            if !super::page::whole(p, n, inc.as_mut_ptr()) { break; }
            let mut run = 0;
            for i in 0..=n { if i < n && inc[i] != 0 { run += 1; } else if run > 0 { unsafe { libc::madvise((p + (i - run) * 4096) as *mut libc::c_void, run * 4096, libc::MADV_DONTNEED); } f += run * 4096; run = 0; } }
            p += n * 4096;
            if late(p) { return (f, 0, false); }
        }
    }
    drop(l);
    if deep { for (&a, m) in t.iter() {
        if !m.anon || m.prot & 3 != 3 || crate::cold::on() && kept(a) { continue; }
        let mut p = a;
        while p < m.end {
            let n = ((m.end - p) / 4096).min(4096);
            if !super::page::there(p, n, inc.as_mut_ptr()) { break; }
            let mut run = 0;
            for i in 0..=n {
                let zero = i < n && inc[i] & 1 != 0 && unsafe { std::slice::from_raw_parts((p + i * 4096) as *const u128, 256) }.iter().all(|v| *v == 0);
                if zero { run += 1; } else if run > 0 { unsafe { libc::madvise((p + (i - run) * 4096) as *mut libc::c_void, run * 4096, libc::MADV_DONTNEED); } z += run * 4096; run = 0; }
            }
            p += n * 4096;
        }
    } }
    drop(t);
    if deep { super::pressure_relief(); crate::cold::settle(None); }
    (f, z, true)
}

fn ours(a: usize, e: usize) -> bool { let t = MAPS.lock().unwrap(); let mut at = a; for (k, m) in t.range(..=a).next_back().into_iter().chain(t.range(a + 1..e.max(a + 1))) { if *k > at || m.end <= at { break; } at = m.end; if at >= e { break; } } at >= e }

fn within(pc: &str, r: &str) -> (String, bool) {
    let p = format!("{pc}{r}");
    let mut q = std::path::Path::new(&p);
    let real = loop { match std::fs::canonicalize(q) { Ok(x) => break x, Err(_) if std::fs::symlink_metadata(q).map_or(false, |m| m.file_type().is_symlink()) => break "/".into(), Err(_) => match q.parent() { Some(x) => q = x, None => break "/".into() } } };
    if real.starts_with(pc) { (p, !r.is_empty()) } else { (format!("{pc}/.outside/."), false) }
}
const PC: &str = "/storage/emulated/0/Computer";
struct F { fd: i32, name: String, ram: bool, mapped: bool }
const LATER: u64 = 10_000_000_000;
pub struct HostFs { pub sys: String, pub data: String, extra: HashMap<String, String>, lent: bool, pc: Option<String>, fds: Vec<Option<F>>,
    ram: String, most: u64, grown: u64, seen: RefCell<HashSet<String>>,
    later: BTreeMap<u64, (i32, u64)> }
impl HostFs {
    pub fn share(&mut self, host: &str) -> Result<(), String> { let p = std::fs::canonicalize(host).map_err(|e| format!("{host}: {e}"))?; if !p.is_dir() { return Err(format!("{host} is not a folder")); } self.pc = Some(p.to_string_lossy().trim_end_matches('/').to_string()); Ok(()) }
    pub fn new(sys: &str, data: &str) -> HostFs {
        for d in ["data/data", "data/app", "data/local/tmp", "data/misc", "data/user/0", "data/user_de/0", "data/system", "sdcard", "storage/emulated/0/Android/obb", "storage/emulated/0/Android/data", "mnt"] { let _ = std::fs::create_dir_all(format!("{data}/{d}")); }
        crate::folders(data);
        let (ram, most) = memory(data).unwrap_or_default();
        HostFs { sys: sys.into(), data: data.into(), extra: HashMap::new(), lent: false, pc: None, fds: vec![], ram, most, grown: most, seen: Default::default(), later: BTreeMap::new() }
    }
    fn there(&self, p: &str) -> bool { std::fs::metadata(self.real(p).0).is_ok() }
    fn letters(&mut self, path: &str, all: bool) {
        if self.lent || !path.starts_with("/system/fonts") || !all && self.there(path) { return; }
        self.lent = true;
        for (n, h) in crate::fonts::lent() { if !self.there(&n) { self.bind(&n, &h); } }
    }
    pub fn bind(&mut self, guest: &str, host: &str) { self.extra.insert(guest.into(), host.into()); }
    fn real(&self, p: &str) -> (String, bool) {
        let p = norm(p);
        if crate::vault::ours(&p) { return (format!("{}/.none/.", self.data), false); }
        if let Some(h) = lent(&self.extra, &p) { return (h, false); }
        if p == "/system" || p.starts_with("/system/") || p == "/apex" || p.starts_with("/apex/") || p.starts_with("/vendor") || p.starts_with("/product") {
            let mut p = p;
            for _ in 0..4 { match std::fs::read_link(format!("{}{}", self.sys, p)) { Ok(t) if t.is_absolute() => p = t.to_string_lossy().into_owned(), Ok(t) => { let d = p.rsplit_once('/').map_or("", |x| x.0).to_string(); p = norm(&format!("{d}/{}", t.to_string_lossy())); } Err(_) => break } }
            return (format!("{}{}", self.sys, p), false);
        }
        let p = if let Some(r) = p.strip_prefix("/sdcard") { format!("/storage/emulated/0{r}") } else { p };
        if let (Some(pc), Some(r)) = (&self.pc, p.strip_prefix(PC)) { if r.is_empty() || r.starts_with('/') { return within(pc, r); } }
        if !self.ram.is_empty() {
            if disk::cache(&p).map_or(false, |n| self.mount(&p[..n])) { return (format!("{}{p}", self.ram), true); }
            if disk::shared(&p) { return (format!("{}{}", self.ram, &p["/data/local/tmp".len()..]), true); }
        }
        (format!("{}{}", self.data, p), true)
    }
    fn mount(&self, m: &str) -> bool {
        if self.seen.borrow().contains(m) { return true; }
        let (r, d) = (format!("{}{m}", self.ram), format!("{}{m}", self.data));
        let Ok(old) = names(&d) else { return false };
        if std::fs::create_dir_all(&r).is_err() { return false; }
        if !old.is_empty() { if names(&r).map_or(true, |v| v.is_empty()) { self.adopt(&d, &r); let _ = std::fs::create_dir_all(&d); } else { sweep(&d, &r); } }
        self.seen.borrow_mut().insert(m.into())
    }
    fn adopt(&self, d: &str, r: &str) {
        let (mut v, mut room, mut dirs) = (vec![], self.most / 2, vec![d.to_string()]);
        while let Some(x) = dirs.pop() {
            let _ = std::fs::create_dir_all(format!("{r}{}", &x[d.len()..]));
            for n in names(&x).unwrap_or_default() { let p = format!("{x}/{n}"); match std::fs::symlink_metadata(&p) { Ok(m) if m.is_dir() => dirs.push(p), Ok(m) if m.is_file() => v.push((m.modified().ok(), m.len(), p)), _ => {} } }
        }
        v.sort();
        for (t, n, p) in v.into_iter().rev() {
            if n > room { break; }
            room -= n;
            let to = format!("{r}{}", &p[d.len()..]);
            if std::fs::copy(&p, &to).is_ok() { if let (Ok(f), Some(t)) = (std::fs::File::open(&to), t) { let _ = f.set_modified(t); } }
        }
        let _ = std::fs::remove_dir_all(d);
    }
    fn inside(&self, p: &str) -> bool { !self.ram.is_empty() && p.starts_with(&self.ram) }
    fn link(&self, p: &str) -> Option<std::path::PathBuf> { if self.inside(p) { std::fs::read_link(p).ok() } else { None } }
    fn swap(&mut self, ino: (u64, u64), to: &str, ram: bool) {
        let shut = std::fs::metadata(to).ok().map(|m| m.permissions()).filter(|p| p.readonly());
        if shut.is_some() { let _ = std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600)); }
        for f in self.fds.iter_mut().flatten() {
            let mut s: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(f.fd, &mut s) } != 0 || (s.st_dev as u64, s.st_ino as u64) != ino { continue; }
            unsafe {
                let n = libc::open(CString::new(to).unwrap_or_default().as_ptr(), libc::fcntl(f.fd, libc::F_GETFL) & 3 | libc::O_CLOEXEC);
                if n >= 0 { libc::dup2(n, f.fd); libc::close(n); f.ram = ram; }
            }
        }
        if let Some(p) = shut { let _ = std::fs::set_permissions(to, p); }
    }
    fn spill(&mut self, h: u32) -> Result<(), i32> {
        let g = match self.fds.get(h as usize) { Some(Some(f)) if f.ram => f.name.clone(), _ => return Ok(()) };
        self.lay(&g)
    }
    fn lay(&mut self, g: &str) -> Result<(), i32> {
        let (from, to) = (format!("{}{g}", self.ram), format!("{}{g}", self.data));
        let m = std::fs::symlink_metadata(&from).map_err(e)?;
        if !m.is_file() { return Ok(()); }
        if let Some((d, _)) = to.rsplit_once('/') { let _ = std::fs::create_dir_all(d); }
        let n = std::fs::copy(&from, &to).map_err(e)?;
        disk::wrote(g, n as usize, false);
        self.swap((m.dev(), m.ino()), &to, false);
        std::fs::remove_file(&from).map_err(e)?;
        std::os::unix::fs::symlink(std::fs::canonicalize(&to).map_err(e)?, &from).map_err(e)
    }
    fn tidy(&mut self) {
        self.grown = 0;
        let mut v = vec![];
        let mut all = 0;
        walk(&self.ram, &mut |p, m| { all += m.len(); v.push((m.modified().ok().max(m.accessed().ok()), m.len(), m.ino(), p)); });
        if all <= self.most { return; }
        let open: Vec<(u32, u64, u64)> = self.fds.iter().enumerate().filter_map(|(i, f)| { let f = f.as_ref().filter(|f| f.ram)?; let mut s: libc::stat = unsafe { std::mem::zeroed() }; if unsafe { libc::fstat(f.fd, &mut s) } != 0 { return None; } Some((i as u32, s.st_ino as u64, if f.mapped { 0 } else { s.st_size as u64 })) }).collect();
        v.sort();
        for (t, n, ino, p) in v {
            if all <= self.most / 4 * 3 { return; }
            if open.iter().any(|o| o.1 == ino) { continue; }
            if !disk::fleeting(&p[self.ram.len()..]) && t.and_then(|t| t.elapsed().ok()).map_or(true, |t| t.as_secs() < disk::YOUNG) { let g = p[self.ram.len()..].to_string(); if self.lay(&g).is_ok() { all -= n; } continue; }
            if std::fs::remove_file(&p).is_ok() { all -= n; }
        }
        let mut open = open;
        open.sort_by_key(|o| std::cmp::Reverse(o.2));
        for (h, _, n) in open { if all <= self.most || n == 0 { return; } if self.spill(h).is_ok() { all -= n.min(all); } }
    }
    fn carry(&mut self, a: &str, b: &str) -> Result<(), i32> {
        let m = std::fs::symlink_metadata(a).map_err(e)?;
        if m.is_dir() {
            std::fs::create_dir(b).or_else(|x| if std::path::Path::new(b).is_dir() { Ok(()) } else { Err(x) }).map_err(e)?;
            for n in names(a)? { self.shift(&format!("{a}/{n}"), &format!("{b}/{n}"))?; }
            return std::fs::remove_dir(a).map_err(e);
        }
        if let Some(t) = self.link(a) { if !self.inside(b) { std::fs::rename(t, b).map_err(e)?; return std::fs::remove_file(a).map_err(e); } }
        let t = format!("{b}.moving");
        let n = std::fs::copy(a, &t).map_err(|x| { let _ = std::fs::remove_file(&t); e(x) })?;
        let ram = self.inside(b);
        disk::wrote(b.strip_prefix(if ram { &self.ram } else { &self.data }).unwrap_or(b), n as usize, ram);
        if let (Ok(f), Ok(t)) = (std::fs::File::open(&t), m.modified()) { let _ = f.set_modified(t); }
        std::fs::rename(&t, b).map_err(|x| { let _ = std::fs::remove_file(&t); e(x) })?;
        self.swap((m.dev(), m.ino()), b, ram);
        std::fs::remove_file(a).map_err(e)
    }
    fn shift(&mut self, a: &str, b: &str) -> Result<(), i32> {
        if a == b { return std::fs::symlink_metadata(a).map(|_| ()).map_err(e); }
        if std::path::Path::new(a).is_dir() { ahead::forget(); } else { for p in [a, b] { ahead::note(ahead::key(p.as_bytes()), true); } }
        let gone = self.link(b);
        match std::fs::rename(a, b) { Err(x) if x.raw_os_error() == Some(18) => self.carry(a, b)?, r => r.map_err(e)? }
        if let Some(g) = gone { let _ = std::fs::remove_file(g); }
        for f in self.fds.iter_mut().flatten() { if let Some(r) = f.name.strip_prefix(a.strip_prefix(if f.ram { &self.ram } else { &self.data }).unwrap_or("/.")) { if r.is_empty() || r.starts_with('/') { f.name = format!("{}{r}", b.strip_prefix(&self.ram).filter(|_| !self.ram.is_empty()).or_else(|| b.strip_prefix(&self.data)).unwrap_or(b)); } } }
        Ok(())
    }
    fn st(m: &std::fs::Metadata) -> Stat { Stat { mode: m.permissions().mode(), size: m.len(), mtime: m.mtime() * 1000 + m.mtime_nsec() / 1_000_000, ino: number(m.dev(), m.ino()), nlink: m.nlink() as u32 } }
    fn fd(&self, h: u32) -> Result<i32, i32> { self.fds.get(h as usize).and_then(|f| f.as_ref()).map(|f| f.fd).ok_or(EBADF) }
}
fn most(p: &str) -> u32 { if p.starts_with("/data/user") { 0o700 } else { 0o777 } }
fn lent(m: &HashMap<String, String>, p: &str) -> Option<String> {
    if m.is_empty() { return None; }
    let q = p.strip_prefix("/sdcard").map(|r| format!("/storage/emulated/0{r}"));
    let p = q.as_deref().unwrap_or(p);
    m.get(p).cloned().or_else(|| m.iter().find_map(|(k, h)| p.strip_prefix(k.as_str()).filter(|r| r.starts_with('/')).map(|r| format!("{h}{r}"))))
}
fn number(dev: u64, ino: u64) -> u64 { if dev == RAM.load(Relaxed) { ino | 1 << 52 } else { ino } }
static RAM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// A folder for caches in `data`. macOS has no /dev/shm tmpfs: use the user's temp directory (per-user, 0700) under a stable name.
fn memory(data: &str) -> Option<(String, u64)> {
    let me = unsafe { libc::getuid() };
    let data = std::fs::canonicalize(data).ok()?;
    let t = data.join(".ram");
    if !t.exists() { let mut b = [0u8; 8]; super::random(&mut b); let _ = std::fs::write(&t, format!("{:016x}", u64::from_le_bytes(b))); }
    let name = |d: &std::path::Path| format!("tinydroid-{me}-{:016x}", d.to_string_lossy().bytes().chain(std::fs::read(d.join(".ram")).unwrap_or_default()).fold(0xcbf2_9ce4_8422_2325u64, |h, c| (h ^ c as u64).wrapping_mul(0x100_0000_01b3)));
    let mine = name(&data);
    // Memory of the computer and room on the temp volume
    let mut mem: u64 = 0; let mut msize = std::mem::size_of::<u64>();
    unsafe { sysctl_u64_name(c"hw.memsize".as_ptr(), &mut mem as *mut u64 as *mut _, &mut msize); }
    let free = mem / 2;
    let base = std::env::var("TMPDIR").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/tmp".into());
    let d = format!("{}/{}", base.trim_end_matches('/'), mine);
    if disk::safe() { return None; }
    let most = disk::most(free);
    if most == 0 { return None; }
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    let c = CString::new(base.clone()).ok()?;
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 { return None; }
    let avail = (s.f_bavail as u64) * (s.f_bsize as u64);
    let most = most.min(avail / 4).max(1 << 20);
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&d);
    if !std::fs::symlink_metadata(&d).map_or(false, |m| m.is_dir() && m.uid() == me && m.mode() & 0o77 == 0) { return None; }
    let _ = std::os::unix::fs::symlink(&data, format!("{d}/.data"));
    // macOS temp and data are on the same file system: leave real inode numbers alone (the directories are distinct)
    RAM.store(u64::MAX, Relaxed);
    Some((d, most))
}
extern "C" { fn sysctlbyname(name: *const libc::c_char, oldp: *mut libc::c_void, oldlenp: *mut usize, newp: *mut libc::c_void, newlen: usize) -> i32; }
unsafe fn sysctl_u64_name(name: *const libc::c_char, oldp: *mut libc::c_void, oldlenp: *mut usize) { sysctlbyname(name, oldp, oldlenp, std::ptr::null_mut(), 0); }
fn sweep(d: &str, r: &str) {
    for n in names(d).unwrap_or_default() {
        let (p, q) = (format!("{d}/{n}"), format!("{r}/{n}"));
        if std::fs::symlink_metadata(&p).map_or(false, |m| m.is_dir()) { sweep(&p, &q); let _ = std::fs::remove_dir(&p); } else if std::fs::read_link(&q).is_err() { let _ = std::fs::remove_file(&p); }
    }
}
fn walk(d: &str, f: &mut dyn FnMut(String, std::fs::Metadata)) { for n in names(d).unwrap_or_default() { let p = format!("{d}/{n}"); match std::fs::symlink_metadata(&p) { Ok(m) if m.is_dir() => walk(&p, f), Ok(m) if m.is_file() => f(p, m), _ => {} } } }
fn raw_last() -> i32 { std::io::Error::last_os_error().raw_os_error().unwrap_or(5) }
fn plain(p: *const u8, w: [u32; 3]) -> ahead::Got { let fd = unsafe { libc::open(p as *const libc::c_char, w[0] as i32, w[1] as libc::c_uint) }; if fd < 0 { Err(raw_last() as u32) } else { Ok(fd as isize) } }
pub fn shut(h: isize) { unsafe { libc::close(h as i32); } }
fn e(x: std::io::Error) -> i32 { mac_errno(x.raw_os_error().unwrap_or(5)) }
fn last() -> i32 { mac_errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(5)) }

/// Translate a Darwin errno into the Linux error number that the guest ABI (and tinydroid_core::vfs) expects.
pub fn mac_errno(e: i32) -> i32 {
    match e {
        0 => 0,
        35 => 11, 36 => 115, 37 => 114, 4 => 4, 54 => 104, 9 => 9, 13 => 13, 14 => 14, 22 => 22, 24 => 24, 40 => 90, 45 | 102 => 95, 47 => 97, 48 => 98, 49 => 99,
        50 => 100, 51 => 101, 52 => 102, 53 => 103, 55 => 105, 56 => 106, 57 => 107, 58 => 32, 60 => 110, 61 => 111, 64 | 65 => 113,
        11 => 35, // EDEADLK on Darwin is 11, Linux 35 (but EAGAIN is 11 in Linux: careful; only for deadlock, rare)
        12 => 12, 17 => 17, 18 => 18, 20 => 20, 21 => 21, 28 => 28, 29 => 29, 30 => 30, 32 => 32, 62 => 40, 63 => 36, 66 => 39, 78 => 38,
        1 => 1, 2 => 2, 5 => 5, 6 => 6,
        _ => e,
    }
}
/// Error number that is already in Linux numbering (EAGAIN etc. from our socket layer) stays.
pub fn to_mac_errno(e: i32) -> i32 {
    match e { 11 => 35, 115 => 36, 114 => 37, 104 => 54, 95 => 45, 97 => 47, 98 => 48, 99 => 49, 100 => 50, 101 => 51, 102 => 52, 103 => 53, 105 => 55, 106 => 56, 107 => 57, 110 => 60, 111 => 61, 113 => 65, 40 => 62, 36 => 63, 39 => 66, 38 => 78, _ => e }
}

/// What is in a directory. Use the raw `getdirentries64` syscall to avoid the C library allocating into a possibly locked heap.
pub fn names(p: &str) -> Result<Vec<String>, i32> {
    let fd = unsafe { libc::open(CString::new(p).map_err(|_| EINVAL)?.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 { return Err(last()); }
    let mut v = vec![];
    let mut b = [0u64; 512];
    loop {
        let n = unsafe { libc::syscall(344, fd, b.as_mut_ptr(), 4096, std::ptr::null_mut::<i64>()) };
        if n <= 0 { break; }
        let d = unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, n as usize) };
        let mut i = 0;
        while i + 21 < d.len() {
            // struct dirent: d_ino u64, d_seekoff u64, d_reclen u16, d_namlen u16, d_type u8, d_name[]
            let l = u16::from_le_bytes([d[i + 16], d[i + 17]]) as usize;
            let nlen = u16::from_le_bytes([d[i + 18], d[i + 19]]) as usize;
            if l == 0 || i + 21 + nlen > d.len() { break; }
            let name = &d[i + 21..i + 21 + nlen];
            if name != b"." && name != b".." { v.push(String::from_utf8_lossy(name).into_owned()); }
            i += l;
        }
    }
    unsafe { libc::close(fd); }
    Ok(v)
}

impl Fs for HostFs {
    fn open(&mut self, path: &str, flags: i32, mode: u32) -> Result<u32, i32> {
        self.letters(path, false);
        let (p, w) = self.real(path);
        if !w && flags & 3 != 0 { return Err(30); }
        let there = std::fs::metadata(&p);
        if there.as_ref().is_ok_and(|m| m.is_dir()) { return Err(EISDIR); }
        if flags & 3 != 0 && there.as_ref().is_ok_and(|m| m.permissions().readonly()) { return Err(EACCES); }
        let mut f = match flags & 3 { 1 => libc::O_WRONLY, 2 => libc::O_RDWR, _ => libc::O_RDONLY };
        if flags & O_CREAT != 0 { f |= libc::O_CREAT; }
        if flags & O_EXCL != 0 { f |= libc::O_EXCL; }
        if flags & O_TRUNC != 0 { f |= libc::O_TRUNC; }
        if flags & O_APPEND != 0 { f |= libc::O_APPEND; }
        if flags & O_NONBLOCK != 0 { f |= libc::O_NONBLOCK; }
        f |= libc::O_CLOEXEC;
        let (q, k) = (CString::new(p.clone()).map_err(|_| EINVAL)?, ahead::key(p.as_bytes()));
        let fd = match ahead::open(k, q.as_bytes_with_nul(), [f as u32, (mode | 0o600) & most(path), 0], there.is_err() && flags & O_CREAT == 0, plain) { Ok(fd) => fd as i32, Err(ahead::LATER) => return Err(SOON), Err(e) => unsafe { *libc::__error() = e as i32; -1 } };
        if fd >= 0 { ahead::note(k, flags & (3 | O_CREAT) != 0); }
        if std::env::var("TINYDROID_FILES").is_ok() { println!("file {} {path} {}", if fd < 0 { "none" } else { "open" }, std::fs::metadata(&p).map_or(0, |m| m.len())); }
        if fd < 0 { return Err(last()); }
        let i = self.fds.iter().position(|x| x.is_none()).unwrap_or_else(|| { self.fds.push(None); self.fds.len() - 1 });
        let ram = self.inside(&p) && std::fs::symlink_metadata(&p).map_or(false, |m| m.is_file());
        let name = norm(path);
        let name = if let Some(r) = name.strip_prefix("/sdcard") { format!("/storage/emulated/0{r}") } else { name };
        self.fds[i] = Some(F { fd, name, ram, mapped: false });
        Ok(i as u32)
    }
    fn close(&mut self, h: u32) { if let Ok(fd) = self.fd(h) { unsafe { libc::close(fd); } self.fds[h as usize] = None; } }
    fn read(&mut self, h: u32, off: u64, b: &mut [u8]) -> Result<usize, i32> { let n = unsafe { libc::pread(self.fd(h)?, b.as_mut_ptr() as _, b.len(), off as i64) }; if n < 0 { Err(last()) } else { Ok(n as usize) } }
    fn write(&mut self, h: u32, off: u64, b: &[u8]) -> Result<usize, i32> {
        let mut n = unsafe { libc::pwrite(self.fd(h)?, b.as_ptr() as _, b.len(), off as i64) };
        if n < 0 && last() == 28 && self.fds[h as usize].as_ref().map_or(false, |f| f.ram) { self.spill(h)?; n = unsafe { libc::pwrite(self.fd(h)?, b.as_ptr() as _, b.len(), off as i64) }; }
        if n < 0 { return Err(last()); }
        let f = self.fds[h as usize].as_ref().unwrap();
        disk::wrote(&f.name, n as usize, f.ram);
        if f.ram { self.grown += n as u64; if off + n as u64 > disk::BIG { let _ = self.spill(h); } else if self.grown > self.most / 4 { self.tidy(); } }
        Ok(n as usize)
    }
    fn fsync(&mut self, h: u32) {
        let Some(Some(f)) = self.fds.get(h as usize) else { return };
        if f.ram { return; }
        if disk::safe() { unsafe { libc::fsync(f.fd); } return; }
        let mut s: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(f.fd, &mut s) } != 0 { return; }
        if let std::collections::btree_map::Entry::Vacant(v) = self.later.entry(s.st_ino as u64) { let d = unsafe { libc::fcntl(f.fd, libc::F_DUPFD_CLOEXEC, 0) }; if d >= 0 { v.insert((d, 0)); } }
        if self.later.len() > 64 { self.sync(); }
    }
    fn patience(&mut self, who: u32) { ahead::WHO.store(who, Relaxed); }
    fn gone(&mut self, who: u32) { ahead::gone(who); }
    fn hasty(&mut self) { ahead::WHO.store(ahead::NOBODY, Relaxed); }
    fn errand(&mut self) -> Option<Box<dyn FnOnce() + Send>> { ahead::errand() }
    fn soon(&self) -> u64 { if ahead::waits() { ahead::LOOK } else { u64::MAX } }
    fn turn(&mut self, now: u64) {
        ahead::sweep();
        if self.later.is_empty() { return; }
        self.later.retain(|_, x| {
            if x.1 == 0 { x.1 = now + LATER; }
            if now < x.1 { return true; }
            // macOS: ask the drive to flush at the next convenient moment without blocking here
            unsafe { libc::fsync(x.0); libc::close(x.0); }
            false
        });
    }
    fn fstat(&mut self, h: u32) -> Result<Stat, i32> {
        let mut s: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(self.fd(h)?, &mut s) } < 0 { return Err(last()); }
        Ok(Stat { mode: s.st_mode as u32, size: s.st_size as u64, mtime: s.st_mtime * 1000 + s.st_mtime_nsec / 1_000_000, ino: number(s.st_dev as u64, s.st_ino as u64), nlink: s.st_nlink as u32 })
    }
    fn stat(&mut self, path: &str, follow: bool) -> Result<Stat, i32> { self.letters(path, false); let p = self.real(path).0; (if follow || self.inside(&p) { std::fs::metadata(p) } else { std::fs::symlink_metadata(p) }).map(|m| Self::st(&m)).map_err(e) }
    fn truncate(&mut self, h: u32, len: u64) -> Result<(), i32> {
        if unsafe { libc::ftruncate(self.fd(h)?, len as i64) } < 0 { Err(last()) } else { Ok(()) }
    }
    fn sync(&mut self) { for (_, (d, _)) in std::mem::take(&mut self.later) { unsafe { libc::fsync(d); libc::close(d); } } }
    fn list(&mut self, path: &str) -> Result<Vec<String>, i32> { self.letters(path, true); let mut v = names(&self.real(path).0)?; if crate::vault::above(path) { v.retain(|n| !crate::vault::ours(&format!("{}/{n}", norm(path)))); } let pre = format!("{}/", norm(path)); v.extend(self.extra.keys().filter_map(|k| k.strip_prefix(&pre)).filter(|k| !k.contains('/')).map(|k| k.to_string())); if self.pc.is_some() && matches!(pre.as_str(), "/sdcard/" | "/storage/emulated/0/") { v.push("Computer".into()); } v.sort(); v.dedup(); Ok(v) }
    fn mkdir(&mut self, path: &str) -> Result<(), i32> { let (p, w) = self.real(path); if !w { return Err(30); } std::fs::DirBuilder::new().mode(most(path)).create(p).map_err(e) }
    fn remove(&mut self, path: &str, dir: Option<bool>) -> Result<(), i32> {
        let (p, w) = self.real(path);
        if !w { return Err(30); }
        let m = std::fs::symlink_metadata(&p).map_err(e)?;
        let is = m.is_dir();
        ahead::note(ahead::key(p.as_bytes()), true);
        if !is && m.nlink() == 1 { if let Some((d, _)) = self.later.remove(&m.ino()) { unsafe { libc::close(d); } } }
        if let Some(t) = self.link(&p) { if dir != Some(true) { let _ = std::fs::remove_file(t); } }
        if is && self.inside(&p) && dir != Some(false) { let r = std::fs::remove_dir(&p).map_err(e); if r.is_ok() { let g = &p[self.ram.len()..]; if self.seen.borrow_mut().remove(g) { let _ = std::fs::remove_dir(format!("{}{g}", self.data)); } } return r; }
        if is { if dir == Some(false) { return Err(EISDIR); } std::fs::remove_dir(p).map_err(e) } else { if dir == Some(true) { return Err(ENOTDIR); } std::fs::remove_file(p).map_err(e) }
    }
    fn rename(&mut self, a: &str, b: &str) -> Result<(), i32> { if crate::vault::above(a) { return Err(16); } let (a, w) = self.real(a); let (b, x) = self.real(b); if !w || !x { return Err(30); } self.shift(&a, &b) }
    fn set_mtime(&mut self, p: &str, ms: i64) -> Result<(), i32> { let f = std::fs::File::open(self.real(p).0).map_err(e)?; f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms.max(0) as u64)).map_err(e) }
    fn set_mode(&mut self, p: &str, mode: u32) -> Result<(), i32> {
        let (p, w) = self.real(p);
        if !w { return Err(30); }
        let m = std::fs::metadata(&p).map_err(e)?;
        let mode = mode & 0o755 | if m.is_dir() { 0o700 } else { 0 };
        if m.mode() & 0o777 == mode { Ok(()) } else { std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).map_err(e) }
    }
    fn readlink(&mut self, p: &str) -> Result<String, i32> { let p = self.real(p).0; if self.inside(&p) { return Err(EINVAL); } std::fs::read_link(p).map(|p| p.to_string_lossy().into_owned()).map_err(e) }
    fn map(&mut self, h: u32, off: u64, len: usize, write: bool, shared: bool) -> Result<*mut u8, i32> {
        let pg = off & 4095;
        if write && shared { if let Some(Some(f)) = self.fds.get_mut(h as usize) { f.mapped = true; } }
        let p = unsafe { libc::mmap(std::ptr::null_mut(), len + pg as usize, libc::PROT_READ | if write { libc::PROT_WRITE } else { 0 }, if shared && write { libc::MAP_SHARED } else { libc::MAP_PRIVATE }, self.fd(h)?, (off - pg) as i64) };
        if p == libc::MAP_FAILED { return Err(last()); }
        if !write { note(p as usize, len + pg as usize); }
        unsafe { libc::madvise(p, len, libc::MADV_RANDOM); }
        if !write { super::exact(p as usize, len + pg as usize); }
        #[cfg(feature = "lazy")]
        if !write && len > 65536 { hide(p as usize, len); }
        unsafe { Ok((p as *mut u8).add(pg as usize)) }
    }
    fn unmap(&mut self, p: *mut u8, len: usize) { let a = p as usize & !4095; put(a, len + (p as usize - a), None); unsafe { libc::munmap(a as *mut libc::c_void, len + (p as usize - a)); } }
    fn mmap(&mut self, a: u64, n: usize, prot: i32, flags: i32, h: Option<u32>, off: u64) -> Result<u64, i32> {
        let fd = match h { Some(h) => self.fd(h)?, None => -1 };
        let prot = prot & 3;
        if let (3, 1, Some(h)) = (prot, flags & 3, h) { if let Some(Some(f)) = self.fds.get_mut(h as usize) { f.mapped = true; } }
        // Guest flags are Linux numbers: MAP_SHARED 1, MAP_PRIVATE 2, MAP_FIXED 0x10, MAP_ANONYMOUS 0x20, MAP_NORESERVE 0x4000, MAP_FIXED_NOREPLACE 0x100000.
        let shared = flags & 1 != 0;
        let private = flags & 2 != 0;
        let noreplace = flags & 0x10_0000 != 0;
        let want_fixed = flags & 0x10 != 0;
        let fixed = want_fixed || noreplace;
        let anon = h.is_none();
        // sharing what nobody can write to is the same as having it private
        let shared = if h.is_some() && shared && prot & 2 == 0 && unsafe { libc::fcntl(fd, libc::F_GETFL) } & 3 == 0 { false } else { shared };
        let private = private || !shared;
        let upn = up(n);
        let place = if fixed || n == 0 { None } else { find(upn) };
        let (target, map_fixed) = match place { Some(p) => (p as u64, true), None => (a, want_fixed) };
        let mut map_flags = if shared { libc::MAP_SHARED } else { libc::MAP_PRIVATE };
        if map_fixed { map_flags |= libc::MAP_FIXED; }
        if anon { map_flags |= libc::MAP_ANON; }
        if flags & 0x4000 != 0 { map_flags |= libc::MAP_NORESERVE; }
        let p = unsafe { libc::mmap(target as *mut libc::c_void, n, prot, map_flags, if anon { -1 } else { fd }, off as i64) };
        if p == libc::MAP_FAILED { let e = last(); if let Some(p) = place { leave(p, upn); } return Err(e); }
        if noreplace && p as u64 != a { unsafe { libc::munmap(p, upn); } return Err(17); }
        if fixed && p as usize == a as usize { if prot != 0 && anon { enter(p as usize, p as usize + upn); } if kept(p as usize) { crate::cold::gone(p as usize, upn); } }
        if kept(p as usize) { crate::cold::guest(p as usize, upn, prot, h.is_some(), private && (anon || prot & 2 != 0)); }
        put(p as usize, n, Some(M { end: 0, anon: anon && private, clean: h.is_some() && prot & 2 == 0, prot, private }));
        if h.is_some() && prot & 2 == 0 { unsafe { libc::madvise(p, n, libc::MADV_RANDOM); } super::exact(p as usize, n); }
        Ok(p as u64)
    }
    fn munmap(&mut self, a: u64, n: usize) {
        let l = carve(&mut MAPS.lock().unwrap(), a as usize, a as usize + up(n));
        for (k, m) in l { if inside(k) { crate::cold::gone(k, m.end - k); leave(k, m.end - k); } else { if caged(k) { crate::cold::gone(k, m.end - k); } unsafe { libc::munmap(k as *mut libc::c_void, m.end - k); } } }
    }
    fn mprotect(&mut self, a: u64, n: usize, p: i32) {
        let p = p & 3;
        if !ours(a as usize, a as usize + up(n)) { eprintln!("mprotect of memory that is not the guest's: {a:x} {n:x}"); return; }
        if p != 0 { enter(a as usize, a as usize + up(n)); }
        crate::cold::whole(a as usize, up(n));
        let l = { let mut t = MAPS.lock().unwrap(); let l = carve(&mut t, a as usize, a as usize + up(n)); for (k, m) in &l { t.insert(*k, M { clean: m.clean && p & 2 == 0, prot: p, ..*m }); } l };
        unsafe { libc::mprotect(a as *mut libc::c_void, n, p); }
        for (k, m) in l { if kept(k) { crate::cold::guest(k, m.end - k, p, !m.anon, m.anon || m.private && !(m.clean && p & 2 == 0)); } }
    }
    /// Darwin has no mremap: map new space with mmap, copy, unmap the old one.
    fn mremap(&mut self, a: u64, o: usize, n: usize, f: i32) -> Result<u64, i32> {
        let (x, o, n) = (a as usize, up(o), up(n));
        if n <= o { if n < o { self.munmap((x + n) as u64, o - n); } return Ok(a); }
        if f & 1 == 0 { return Err(12); }
        crate::cold::whole(x, o);
        let old = { let mut t = MAPS.lock().unwrap(); carve(&mut t, x, x + o) };
        let Some(mm) = old.first().map(|x| x.1) else { return Err(14); };
        let prot = mm.prot & 3;
        let place = if inside(x) { find(n) } else { None };
        let flags = libc::MAP_PRIVATE | libc::MAP_ANON | if place.is_some() { libc::MAP_FIXED } else { 0 };
        let p = unsafe { libc::mmap(place.unwrap_or(0) as *mut libc::c_void, n, libc::PROT_READ | libc::PROT_WRITE, flags, -1, 0) };
        if p == libc::MAP_FAILED { let e = last(); if let Some(t) = place { leave(t, n); } return Err(e); }
        unsafe { std::ptr::copy_nonoverlapping(x as *const u8, p as *mut u8, o.min(n)); }
        if prot != (libc::PROT_READ | libc::PROT_WRITE) { unsafe { libc::mprotect(p, n, if prot == 0 { libc::PROT_NONE } else { prot }); } }
        if kept(x) { crate::cold::gone(x, o); if inside(x) { leave(x, o); } else { unsafe { libc::munmap(x as *mut libc::c_void, o); } } }
        put(p as usize, n, Some(mm));
        if kept(p as usize) { crate::cold::guest(p as usize, n, mm.prot, !mm.anon, mm.anon || mm.private && !mm.clean); }
        Ok(p as u64)
    }
    fn move_to(&mut self, a: u64, o: usize, n: usize, to: u64) -> Result<u64, i32> {
        // Darwin has no MREMAP_FIXED: let the caller copy (core already has that fallback on ENOSYS)
        let _ = (a, o, n, to);
        Err(38)
    }
    fn madvise(&mut self, a: u64, n: usize, k: i32) {
        let k = if k == 8 { 4 } else { k };
        let k = if k == 15 { return; } else { k };
        if matches!(k, 0..=4 | 8 | 9) && ours(a as usize, a as usize + up(n)) { unsafe { libc::madvise(a as *mut libc::c_void, n, k); } }
    }
    fn msync(&mut self, a: u64, n: usize) { unsafe { libc::msync(a as *mut libc::c_void, n, libc::MS_SYNC); } }
    fn zero(&mut self, a: u64, n: usize) -> bool {
        let (a, e) = (a as usize, a as usize + n);
        let ok = { let t = MAPS.lock().unwrap(); let mut at = a; for (_, m) in t.range(..=a).next_back().into_iter().chain(t.range(a + 1..e)) { if m.end <= at || !m.anon { break; } at = m.end; if at >= e { break; } } at >= e };
        ok && unsafe { libc::madvise(a as *mut libc::c_void, n, libc::MADV_DONTNEED) == 0 }
    }
    fn forget(&mut self, d: &'static [u8]) { super::forget(d) }
    fn reclaim(&mut self, deep: bool, most: u64) -> (usize, usize, bool) { reclaim(deep, most) }
    fn scan(&mut self, on: bool) { crate::cold::scan(on) }
    fn look(&mut self, on: bool) { crate::cold::peek(on) }
    fn back(&mut self, most: u64) -> bool { crate::cold::back(most) }
    fn wake(&mut self, now: u64) { crate::cold::wake(now) }
    fn go_on(&mut self, now: u64) { crate::cold::go_on(now) }
    fn squeeze(&mut self, most: u64) -> u64 { crate::cold::squeeze(most) }
    fn cool(&mut self, now: u64, round: u64, java: usize, rest: bool, most: u64) { if round == 0 { crate::cold::relax() } else if round == u64::MAX { crate::cold::frames() } else { crate::cold::step(now, round, java, rest, most) } }
    fn mapped(&mut self, a: u64, n: usize) -> bool { let s = a & !4095; let e = (a + n as u64 + 4095) & !4095; let mut v = vec![0u8; ((e - s) / 4096) as usize]; unsafe { libc::mincore(s as *const libc::c_void, (e - s) as usize, v.as_mut_ptr() as *mut libc::c_char) == 0 } }
    fn space(&self) -> (u64, u64) {
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if CString::new(self.data.as_str()).map_or(true, |p| unsafe { libc::statvfs(p.as_ptr(), &mut s) } != 0) { return (6 << 30, 16 << 30); }
        ((s.f_bavail as u64 * s.f_frsize as u64).min(64 << 30), (s.f_blocks as u64 * s.f_frsize as u64).min(128 << 30))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_cache_that_is_half_on_the_disk() {
        let _alone = crate::ahead::tests::ALONE.lock();
        let t = std::env::temp_dir().join(format!("tinydroid-cache-{}", std::process::id()));
        let at = |n: &str| t.join(n).to_str().unwrap().to_string();
        let (c, stray) = ("/data/user/0/a.b/cache", at("disk/data/user/0/a.b/cache/apk/stray"));
        for d in [at("ram"), at("disk/data/user/0/a.b/cache")] { std::fs::create_dir_all(d).unwrap(); }
        let start = || { let mut f = HostFs::new("/", &at("disk")); f.most = 4000; let own = std::mem::replace(&mut f.ram, at("ram")); if !own.is_empty() { let _ = std::fs::remove_dir_all(own); } f };
        let mut f = start();
        f.mkdir(&format!("{c}/apk")).unwrap();
        for i in 0..9u8 { let h = f.open(&format!("{c}/apk/{i}"), O_CREAT | 1, 0o600).unwrap(); f.write(h, 0, &[i; 1000]).unwrap(); f.close(h); }
        let moved = |t: &str| (0..9).filter(|i| std::fs::read_link(format!("{t}{c}/apk/{i}")).is_ok()).count();
        {
            let mut ram = vec![];
            walk(&at("ram"), &mut |p, m| ram.push((p, m.len())));
            let mut diskv = vec![];
            walk(&at("disk"), &mut |p, m| diskv.push((p, m.len())));
            eprintln!("DIAG most={} grown={} ram_inside={} names_ram={:?}", f.most, f.grown, f.inside(&format!("{c}/apk/0")), names(&at("ram")));
            eprintln!("DIAG ram_files={ram:?} disk_files={diskv:?}");
            for i in 0..9u8 { let p = format!("{}{c}/apk/{i}", at("ram")); eprintln!("DIAG {i}: md={:?} link={:?}", std::fs::symlink_metadata(&p).map(|m| (m.is_file(), m.is_dir(), m.len())), std::fs::read_link(&p)); }
            eprintln!("DIAG fleeting={} cache={:?}", disk::fleeting(&format!("{c}/apk/0")), disk::cache(&format!("{c}/apk/0")));
        }
        assert!(moved(&at("ram")) > 3, "{}", moved(&at("ram")));
        for _ in 0..2 {
            std::fs::write(&stray, "x").unwrap();
            let mut f = start();
            for i in 0..9u8 { let h = f.open(&format!("{c}/apk/{i}"), 0, 0).unwrap(); let mut b = [99; 2000]; assert_eq!(f.read(h, 0, &mut b), Ok(1000)); assert!(b[..1000].iter().all(|x| *x == i)); f.close(h); }
            assert!(!std::path::Path::new(&stray).exists());
        }
        std::fs::remove_dir_all(&t).unwrap();
    }
}
