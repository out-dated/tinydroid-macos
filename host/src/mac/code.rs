//! Memory for translated code on macOS (jit in the core), and what faults have to do with it.
//! Self-contained (no libc crate) because core/src/a64/jit/test.rs includes this file directly in the core test build.
//! macOS has no memfd: a privately created, unlinked file in the temp directory is mapped twice, once writable and once executable (W^X by separate mappings).
//! If the system refuses executable mappings of such a file, a MAP_JIT mapping is tried; if that also fails, the core runs interpreted and says why.
use tinydroid_core::a64::{jit, trap};
use tinydroid_core::gl::jit::{provide as shaders, ROOM};
use std::ffi::{c_char, c_int, c_void};

extern "C" {
    fn mmap(a: *mut c_void, n: usize, p: c_int, f: c_int, fd: c_int, o: i64) -> *mut c_void;
    fn munmap(a: *mut c_void, n: usize) -> c_int;
    fn madvise(a: *mut c_void, n: usize, k: c_int) -> c_int;
    fn ftruncate(fd: c_int, n: i64) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn open(p: *const c_char, flags: c_int, ...) -> c_int;
    fn unlink(p: *const c_char) -> c_int;
    fn sigaction(sig: c_int, act: *const Act, old: *mut Act) -> c_int;
    fn getpid() -> i32;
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
const O_RDWR: c_int = 2;
const O_CREAT: c_int = 0x200;
const O_EXCL: c_int = 0x800;
const O_CLOEXEC: c_int = 0x0100_0000;
const SIGILL: c_int = 4;
const SIGTRAP: c_int = 5;
const SIGFPE: c_int = 8;
const SIGBUS: c_int = 10;
const SIGSEGV: c_int = 11;
const SA_SIGINFO: c_int = 0x40;
const SA_RESTART: c_int = 0x2;
const SA_NODEFER: c_int = 0x10;

#[repr(C)]
struct Act { f: usize, mask: u32, flags: c_int }
#[repr(C)]
struct Fpunchhole { flags: u32, reserved: u32, offset: i64, length: i64 }
#[repr(C)]
struct SI { signo: i32, errno: i32, code: i32, pid: i32, uid: u32, status: i32, _pad: i32, addr: *mut c_void }
/// macOS `ucontext_t`: 56 bytes, uc_mcontext at offset 48 points to mcontext64 (__ss at +16, __fs at +184, xmm0 at +352).
#[repr(C)]
struct UContext { onstack: i32, sigmask: u32, stack: [u64; 3], link: *mut UContext, mcsize: usize, mc: *mut u8 }

static mut FD: c_int = -1;
static mut RW: usize = 0;

unsafe fn ts(ctx: *mut c_void) -> *mut u64 { (*(ctx as *const UContext)).mc.add(16) as *mut u64 }
unsafe fn xmm(ctx: *mut c_void) -> *const [u64; 2] { (*(ctx as *const UContext)).mc.add(352) as *const [u64; 2] }
unsafe fn ip_of(ctx: *mut c_void) -> usize { *ts(ctx).add(16) as usize }

/// Create an unlinked file of `size` bytes in the temp directory, owned by us (0600).
fn temp_file(size: usize) -> Result<c_int, &'static str> {
    let mut tries = 0u32;
    loop {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) ^ tries.wrapping_mul(0x9e37_79b9);
        let name = std::env::temp_dir().join(format!("tinydroid-code-{}-{:08x}.bin", unsafe { getpid() }, seed));
        let c = std::ffi::CString::new(name.to_string_lossy().as_bytes()).map_err(|_| "no memory for code (name)")?;
        let fd = unsafe { open(c.as_ptr(), O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0o600) };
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
    unsafe { fcntl(fd, F_PUNCHHOLE, &fp as *const Fpunchhole) == 0 }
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
        jit::provide(jit::Space { rw: settled_rw, rx: settled_rx, len, drop: drop_, traps: true }, less);
        shaders(settled_rw + len, settled_rx + len, ROOM);
        let _ = rwx_alias;
    }
    Ok(())
}

/// Register a handler for one signal that native code of an app can cause (`catch(11)` etc. from tests).
pub fn catch(sig: c_int) {
    let a = Act { f: signal as *const () as usize, mask: 0, flags: SA_SIGINFO | SA_RESTART | SA_NODEFER };
    unsafe { sigaction(sig, &a, std::ptr::null_mut()); }
}

/// Install the arithmetic/illegal-instruction handlers that the translator can raise. SIGSEGV and SIGBUS are installed by the host's page fault handler.
pub fn install() { for s in [SIGFPE, SIGILL, SIGTRAP] { catch(s); } }

/// Whether the address is inside translated code space (diagnostics only).
#[allow(dead_code)]
pub fn inside(_ip: usize) -> bool { false }

/// The x86 register number -> qword index in macOS thread state: rax, rbx, rcx, rdx, rdi, rsi, rbp, rsp, r8..r15.
const TS: [usize; 16] = [0, 2, 3, 1, 7, 6, 5, 4, 8, 9, 10, 11, 12, 13, 14, 15];
/// A fault: registers are in the macOS thread state (qword indices rax0 rbx1 rcx2 rdx3 rdi4 rsi5 rbp6 rsp7 r8..r15; rip16; rflags17; xmm at __fs).
pub unsafe fn resume(ctx: *mut c_void, a: usize) -> bool {
    let g = ts(ctx);
    let mut r = trap::Regs { gp: std::array::from_fn(|k| *g.add(TS[k])), ip: *g.add(16), flags: *g.add(17), xmm: xmm(ctx) };
    if !trap::fault(&mut r, a as u64) { return false; }
    for (k, v) in r.gp.iter().enumerate() { *g.add(TS[k]) = *v; }
    *g.add(16) = r.ip;
    *g.add(17) = r.flags;
    true
}

extern "C" fn signal(sig: c_int, info: *const SI, ctx: *mut c_void) {
    unsafe {
        if sig == SIGFPE {
            // reset the floating-point control word: invalid is unmasked again, as the interpreter expects
            let uc = &*(ctx as *const UContext);
            let fs = uc.mc.add(184);
            *(fs.add(32) as *mut u32) = 0x1f80;
        }
        let a = if sig == SIGSEGV || sig == SIGBUS { (*info).addr as usize } else if sig == SIGFPE { 0 } else { ip_of(ctx) };
        if resume(ctx, a) { return; }
        let d = Act { f: 0, mask: 0, flags: 0 };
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
        let rx = if rx == all {
            all as usize
        } else {
            if all != bad { munmap(all, len + more); }
            let base = mmap(std::ptr::null_mut(), len + more, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0);
            let m = if base == bad { bad } else { mmap(base, len, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANON | MAP_JIT | MAP_FIXED, -1, 0) };
            if m != base { if base != bad { munmap(base, len + more); } close(fd); return Err("the system does not allow translated code"); }
            munmap(rw, len);
            rwx_alias = true;
            base as usize
        };
        DFD = fd;
        DRW = if rwx_alias { rx } else { rw as usize };
        let rw_addr = if rwx_alias { rx } else { rw as usize };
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
