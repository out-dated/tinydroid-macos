//! The claim of the device (crate::one) on macOS: exclusive flock on the shared character devices /dev/null and /dev/zero.
//! All processes on the computer open the same nodes, and the kernel drops the lock when the process ends however it ends.
//! The lock sits on the open file description and survives exec when the descriptor is not FD_CLOEXEC (`keep` clears that flag
//! and records the numbers in TINYDROID_CLAIM_FD, which the next process reads and clears). A second start from a shell opens
//! new descriptions, and its flock fails with EWOULDBLOCK while a device is running. A replaced node is detected by fstat (dev, ino, rdev).
use crate::one::Claim;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::sync::atomic::*;
use std::sync::Mutex;

const NODES: [&str; 2] = ["/dev/null", "/dev/zero"];
static HELD: Mutex<Vec<i32>> = Mutex::new(Vec::new());

fn node(p: &str) -> Option<(u64, u64, u64)> {
    let m = std::fs::metadata(p).ok()?;
    m.file_type().is_char_device().then(|| (m.dev(), m.ino(), m.rdev()))
}
fn which(s: i32, p: &str) -> Option<(u64, u64, u64)> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(s, &mut st) } != 0 { return None; }
    let want = node(p)?;
    let got = (st.st_dev as u64, st.st_ino as u64, st.st_rdev as u64);
    (got == want).then_some(got)
}
fn open_node(p: &str) -> i32 {
    let c = std::ffi::CString::new(p).unwrap();
    unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) }
}
fn lock(s: i32) -> i32 {
    if unsafe { libc::flock(s, libc::LOCK_EX | libc::LOCK_NB) } == 0 { 0 } else { std::io::Error::last_os_error().raw_os_error().unwrap_or(5) }
}
fn node_name(s: i32) -> Option<&'static str> { NODES.iter().copied().find(|p| which(s, p).is_some()) }

/// The inherited descriptors from the process that replaced itself with us are named in the environment. They must still be the same
/// character device and already carry the flock (re-locking the same open file description answers 0; another device's lock gives EWOULDBLOCK).
fn inherited() -> Vec<i32> {
    let Ok(v) = std::env::var("TINYDROID_CLAIM_FD") else { return vec![] };
    std::env::remove_var("TINYDROID_CLAIM_FD");
    let mut out = vec![];
    for part in v.split(',') {
        let Some(fd) = part.trim().parse::<i32>().ok() else { continue };
        if fd < 3 || node_name(fd).is_none() { continue; }
        if lock(fd) == 0 { out.push(fd); } else { super::sock::close(fd); }
    }
    out
}

fn claim_with(inherit: bool) -> Claim {
    let mut held = HELD.lock().unwrap();
    let mut keep = if inherit { inherited() } else { vec![] };
    let was_inherited = !keep.is_empty();
    // Make sure both nodes are locked by us.
    for p in NODES.iter() {
        if keep.iter().any(|s| node_name(*s) == Some(*p)) { continue; }
        let s = open_node(p);
        if s < 0 {
            for h in keep.drain(..) { super::sock::close(h); }
            return Claim::Unknown(format!("{p}: {}", std::io::Error::last_os_error()));
        }
        let e = lock(s);
        if e != 0 {
            super::sock::close(s);
            for h in keep.drain(..) { super::sock::close(h); }
            return if e == libc::EWOULDBLOCK || e == libc::EAGAIN { Claim::Taken } else { Claim::Unknown(format!("{p}: {}", std::io::Error::from_raw_os_error(e))) };
        }
        keep.push(s);
    }
    for s in keep.iter() { super::sock::alone(*s); }
    if NODES.iter().any(|p| node(p).is_none()) { for s in keep.drain(..) { super::sock::close(s); } return Claim::Unknown("/dev/null or /dev/zero is missing.".into()); }
    for s in keep.iter() { if node_name(*s).is_none() { for h in keep.drain(..) { super::sock::close(h); } return Claim::Unknown("/dev/null or /dev/zero changed.".into()); } }
    *held = keep;
    if was_inherited { Claim::Heir } else { Claim::New }
}

pub fn claim() -> Claim {
    let inherit = std::env::var("TINYDROID_CLAIM_FD").is_ok();
    claim_with(inherit)
}

/// This process is about to replace itself with the next app: keep the locks open over exec and tell the next process which descriptors carry them.
pub fn keep() {
    let held = HELD.lock().unwrap();
    if held.is_empty() { return; }
    for s in held.iter() { super::inherit(*s); }
    std::env::set_var("TINYDROID_CLAIM_FD", held.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(","));
}

/// Is it still there, or here again? It can go away by mistake once, not twice.
pub fn look() -> bool {
    static LOST: AtomicBool = AtomicBool::new(false);
    let held = HELD.lock().unwrap();
    let there = !held.is_empty() && held.iter().all(|s| node_name(*s).is_some() && lock(*s) == 0);
    drop(held);
    if there { return true; }
    if LOST.swap(true, Ordering::Relaxed) { return false; }
    let mut cleared = HELD.lock().unwrap();
    for s in cleared.drain(..) { super::sock::close(s); }
    drop(cleared);
    matches!(claim_with(false), Claim::New | Claim::Heir)
}

/// The process that has it, if one can see it from here. macOS F_GETLK on a device does not report flock ownership, so this usually says none.
pub fn whose() -> Option<i32> {
    let s = open_node("/dev/null");
    if s < 0 { return None; }
    let mut l = libc::flock { l_start: 0, l_len: 0, l_pid: 0, l_type: libc::F_WRLCK as i16, l_whence: libc::SEEK_SET as i16 };
    let r = unsafe { libc::fcntl(s, libc::F_GETLK, &mut l) };
    super::sock::close(s);
    (r == 0 && l.l_type != libc::F_UNLCK as i16 && l.l_pid > 0).then_some(l.l_pid)
}

/// Has the device started this process, with this same program? Or has a program of an app that it has started: those may start others, too.
pub fn child() -> bool {
    let exe = |p: i32| -> Option<String> {
        let mut b = [0u8; 4096];
        let n = unsafe { crate::os::proc_pidpath(p, b.as_mut_ptr() as *mut libc::c_void, 4096) };
        (n > 0).then(|| String::from_utf8_lossy(&b[..n as usize]).trim_end_matches('\0').to_string())
    };
    let Some(me) = std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()) else { return false };
    let mut p = unsafe { libc::getppid() } as i32;
    let mut up = vec![];
    for _ in 0..64 {
        if p <= 1 { break; }
        if exe(p).as_deref() != Some(me.as_str()) { break; }
        up.push(p);
        p = unsafe { crate::os::parent_of(p) };
    }
    if up.is_empty() { return false; }
    // If an ancestor device holds the flock, a fresh open of /dev/null cannot take it.
    let s = open_node("/dev/null");
    if s < 0 { return false; }
    let taken = lock(s) != 0;
    super::sock::close(s);
    taken
}
