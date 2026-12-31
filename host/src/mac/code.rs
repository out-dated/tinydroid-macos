//! Memory for translated code on macOS (jit in the core), and what faults have to do with it.
//! macOS has no memfd: a privately created, unlinked file in the user's temp directory is mapped twice, once writable and once executable
//! (W^X by separate mappings). If the system refuses executable mappings of such a file, a MAP_JIT mapping is tried; if that also fails,
//! the core runs interpreted and says why.
use tinydroid_core::a64::{jit, trap};
use tinydroid_core::gl::jit::{provide as shaders, ROOM};
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::*;

extern "C" {
    fn mmap(a: *mut c_void, n: usize, p: c_int, f: c_int, fd: c_int, o: i64) -> *mut c_void;
    fn munmap(a: *mut c_void, n: usize) -> c_int;
    fn madvise(a: *mut c_void, n: usize, k: c_int) -> c_int;
    fn ftruncate(fd: c_int, n: i64) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn open(p: *const c_char, flags: c_int, mode: c_int) -> c_int;
    fn unlink(p: *const c_char) -> c_int;
    fn sigaction(sig: c_int, act: *const libc::sigaction, old: *mut libc::sigaction) -> c_int;
    fn getpid() -> i32;
    fn pthread_self() -> libc::pthread_t;
}

const MAP_FIXED: c_int = 0x10;
const MAP_PRIVATE: c_int = 0x2;
const MAP_SHARED: c_int = 0x1;
const MAP_ANON: c_int = 0x1000;
const MAP_JIT: c_int = 0x0800;
const PROT_NONE: c_int = 0;
const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const PROT_EXEC: c_int = 4;
const F_PUNCHHOLE: c_int = 99;
const MADV_DONTNEED: c_int = 4;

#[repr(C)]
struct Fpunchhole { flags: u32, reserved: u32, offset: i64, length: i64 }

static mut FD: c_int = -1;
static mut RW: usize = 0;

/// Create an unlinked file of `size` bytes in the temp directory, owned by us (0600).
fn temp_file(size: usize) -> Result<c_int, &'static str> {
    let mut tries = 0u32;
    loop {
        let name = std::env::temp_dir().join(format!("tinydroid-code-{}-{}-{}.bin", unsafe { getpid() }, std::process::id(), (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) ^ tries.wrapping_mul(0x9e37_79b9)) as u32));
        let c = std::ffi::CString::new(name.to_string_lossy().as_bytes()).map_err(|_| "no memory for code (name)")?;
        let fd = unsafe { open(c.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC, 0o600) };
        if fd < 0 {
            tries += 1;
            if tries > 32 { return Err("no memory for code (temp file)"); }
            continue;
        }
        unsafe { unlink(c.as_ptr()); }
        if unsafe { ftruncate(fd, size as i64) } != 0 { unsafe { close(fd); } return Err("no memory for code (size)"); }
        return Ok(fd);
    }
}

fn punch(fd: c_int, off: usize, n: usize) -> bool {
    let fp = Fpunchhole { flags: 0, reserved: 0, offset: off as i64, length: n as i64 };
    unsafe { fcntl(fd, F_PUNCHHOLE, &fp) == 0 }
}

/// Pages [a, a + n) are not written any more for now; with `all` nobody needs their contents.
fn drop_(a: usize, n: usize, all: bool) {
    let (a, e) = (a & !4095, (a + n + 4095) & !4095);
    if e == a { return; }
    unsafe {
        let fd = *std::ptr::addr_of!(FD);
        if all && fd >= 0 { punch(fd, a, e - a); }
        let rw = *std::ptr::addr_of!(RW);
        madvise((rw + a) as *mut c_void, e - a, MADV_DONTNEED);
    }
}

/// Reserve address space for `len` bytes of code, near `near` if there is room, and some more for shaders.
pub fn provide(len: usize, less: bool, near: usize) -> Result<(), &'static str> {
    unsafe {
        let all = len + ROOM;
        let fd = temp_file(all)?;
        let rw = mmap(std::ptr::null_mut(), all, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        let bad = usize::MAX as *mut c_void;
        if rw == bad { close(fd); return Err("no memory for code (mmap rw)"); }
        // constants are shorter if the code is not far from the libraries of the app
        let hint = if near > len * 4 { near.max(len * 4) - len * 4 } else { 0 };
        let mut rx = mmap(hint as *mut c_void, all, PROT_READ | PROT_EXEC, MAP_SHARED, fd, 0);
        if rx == bad && hint != 0 { rx = mmap(std::ptr::null_mut(), all, PROT_READ | PROT_EXEC, MAP_SHARED, fd, 0); }
        let (settled_rw, settled_rx, rwx_alias) = if rx != bad {
            (rw as usize, rx as usize, false)
        } else {
            // Fallback: one mapping with MAP_JIT that is writable and executable. Intel macOS may allow it; otherwise interpret only.
            munmap(rw, all);
            let m = mmap(std::ptr::null_mut(), all, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANON | MAP_JIT, -1, 0);
            if m == bad { close(fd); return Err("the system does not allow translated code"); }
            (m as usize, m as usize, true)
        };
        FD = fd;
        RW = settled_rw;
        install();
        jit::provide(jit::Space { rw: settled_rw, rx: settled_rx, len, drop: drop_, traps: true }, less || rwx_alias);
        shaders(settled_rw + len, settled_rx + len, ROOM);
    }
    Ok(())
}

/// Register handlers for signals that native code of an app can cause (`catch(11)` etc. from tests).
pub fn catch(sig: c_int) {
    unsafe {
        let mut a: libc::sigaction = std::mem::zeroed();
        a.sa_sigaction = signal as *const () as usize;
        a.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART | libc::SA_NODEFER;
        sigaction(sig, &a, std::ptr::null_mut());
    }
}

pub fn install() {
    for s in [libc::SIGSEGV, libc::SIGBUS, libc::SIGFPE, libc::SIGILL, libc::SIGTRAP] { catch(s); }
}

/// Where translated code of the a64 JIT or of Java can be executing. Used only by the host's own diagnostics.
#[allow(dead_code)]
pub fn inside(_ip: usize) -> bool { false }

/// A fault: registers are in the macOS thread state (qword indices equal x86 register numbers 0..15, rip 16, rflags 17; xmm at __fs). Return true if
/// execution goes on where somebody waits for it.
pub unsafe fn resume(ctx: *mut c_void, a: usize) -> bool {
    let g = super::ctx_thread_state(ctx) as *mut u64;
    let mut r = trap::Regs { gp: std::array::from_fn(|k| *g.add(k)), ip: *g.add(16), flags: *g.add(17), xmm: super::ctx_xmm(ctx) };
    if !trap::fault(&mut r, a as u64) { return false; }
    for (k, v) in r.gp.iter().enumerate() { *g.add(k) = *v; }
    *g.add(16) = r.ip;
    *g.add(17) = r.flags;
    true
}

extern "C" fn signal(sig: c_int, info: *const libc::siginfo_t, ctx: *mut c_void) {
    unsafe {
        if sig == libc::SIGFPE {
            // reset the floating-point control word: invalid is unmasked again, as the interpreter expects
            let uc = &*(ctx as *const super::UContext);
            let fs = uc.uc_mcontext.add(184);
            *(fs.add(32) as *mut u32) = 0x1f80;
        }
        let a = if sig == libc::SIGSEGV || sig == libc::SIGBUS { (*info).si_addr as usize } else if sig == libc::SIGFPE { 0 } else { super::ctx_ip(ctx) };
        if sig == libc::SIGSEGV || sig == libc::SIGBUS {
            if crate::cold::fault(a) || tinydroid_core::ghost::fault(a) || tinydroid_core::ghost::there(a) { return; }
            if resume(ctx, a) { return; }
            // restore the default and let it happen again
            let mut d: libc::sigaction = std::mem::zeroed();
            d.sa_sigaction = libc::SIG_DFL;
            sigaction(sig, &d, std::ptr::null_mut());
            return;
        }
        if resume(ctx, a) { return; }
        let mut d: libc::sigaction = std::mem::zeroed();
        d.sa_sigaction = libc::SIG_DFL;
        sigaction(sig, &d, std::ptr::null_mut());
    }
}

// ---- the same for code made from Java (dj in the core), in a place of its own ----
static mut DFD: c_int = -1;
static mut DRW: usize = 0;
fn ddrop(a: usize, n: usize, all: bool) {
    let (a, e) = (a & !4095, (a + n + 4095) & !4095);
    if e == a { return; }
    unsafe {
        let fd = *std::ptr::addr_of!(DFD);
        if all && fd >= 0 { punch(fd, a, e - a); }
        let rw = *std::ptr::addr_of!(DRW);
        madvise((rw + a) as *mut c_void, e - a, MADV_DONTNEED);
    }
}

/// `more`: so much address space stays free behind the code that can run, for files (`shelf`)
pub fn java(len: usize, more: usize) -> Result<tinydroid_core::dj::Space, &'static str> {
    unsafe {
        let fd = temp_file(len)?;
        let rw = mmap(std::ptr::null_mut(), len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        let bad = usize::MAX as *mut c_void;
        if rw == bad { close(fd); return Err("no memory for code (rw)"); }
        let all = mmap(std::ptr::null_mut(), len + more, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0);
        let mut rwx_alias = false;
        let rx = if all == bad { bad } else { mmap(all, len, PROT_READ | PROT_EXEC, MAP_SHARED | MAP_FIXED, fd, 0) };
        let (rx, more) = if rx == all {
            (all as usize, more)
        } else {
            if all != bad { munmap(all, len + more); }
            // fallback: MAP_JIT writable+executable alias with room behind for shelves
            let base = mmap(std::ptr::null_mut(), len + more, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0);
            let m = if base == bad { bad } else { mmap(base, len, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANON | MAP_JIT | MAP_FIXED, -1, 0) };
            if m != base { if base != bad { munmap(base, len + more); } close(fd); return Err("the system does not allow translated code"); }
            munmap(rw, len);
            rwx_alias = true;
            (base as usize, more)
        };
        DFD = fd;
        DRW = if rwx_alias { rx } else { rw as usize };
        // When rw and rx are one mapping, both aliases are the same address.
        let rw_addr = if rwx_alias { rx } else { rw as usize };
        if rwx_alias { DFD = fd; }
        Ok(tinydroid_core::dj::Space { rw: rw_addr, rx, len, more, drop: ddrop })
    }
}

/// A file with code comes to this address, where there is `room`: how long it is. Its pages can be read and executed, and nobody writes them.
pub fn shelf(p: &str, at: usize, room: usize) -> Option<usize> {
    use std::os::fd::AsRawFd;
    let f = std::fs::File::open(p).ok()?;
    let n = f.metadata().ok()?.len() as usize;
    if n == 0 || n > room { return None; }
    let r = unsafe { mmap(at as *mut c_void, n, PROT_READ | PROT_EXEC, MAP_SHARED | MAP_FIXED, f.as_raw_fd(), 0) };
    if r == at as *mut c_void { return Some(n); }
    unshelf(at, n);
    None
}

/// Its pages need not be in memory: whoever wants one gets it again.
pub fn rest(at: usize, n: usize) { unsafe { madvise(at as *mut c_void, n, MADV_DONTNEED); } }

pub fn unshelf(at: usize, n: usize) { unsafe { mmap(at as *mut c_void, n, PROT_NONE, MAP_PRIVATE | MAP_ANON | MAP_FIXED, -1, 0); } }
