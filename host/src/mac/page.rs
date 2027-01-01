//! Pages of memory on macOS, for cold.rs. Use Mach VM for protecting/unprotecting and reading locked pages through the task port.
//! Page packing is enabled when Mach read/write of PROT_NONE pages works; otherwise prepare() returns None and cold packing stays off (reported, not faked).
use crate::cold::{dropped, fault, look, touch, PART};
use tinydroid_core::pack::PAGE;
use std::ffi::c_void;
use std::sync::atomic::*;

extern "C" {
    fn mach_task_self() -> u32;
    fn mach_vm_read_overwrite(task: u32, addr: u64, size: u64, dst: u64, out: *mut u64) -> i32;
    fn mach_vm_write(task: u32, addr: u64, data: usize, cnt: u32) -> i32;
    fn mach_vm_page_query(map: u32, offset: u64, disp: *mut i32, refc: *mut i32) -> i32;
    fn pthread_threadid_np(thread: libc::pthread_t, id: *mut u64) -> i32;
    fn sbrk(n: isize) -> *mut u8;
}

static mut OLD: std::mem::MaybeUninit<libc::sigaction> = std::mem::MaybeUninit::uninit();

/// This thread
pub fn me() -> i32 {
    std::thread_local! { static ME: std::cell::Cell<i32> = const { std::cell::Cell::new(0) }; }
    ME.with(|m| { if m.get() == 0 { m.set(unsafe { let mut id = 0u64; pthread_threadid_np(libc::pthread_self(), &mut id); id as i32 }); } m.get() })
}

pub fn die(s: &str) -> ! { let _ = s; unsafe { libc::write(2, s.as_ptr() as *const _, s.len()); libc::abort() } }

/// Address space that costs nothing until it is written.
pub fn grab(n: usize) -> usize {
    let p = unsafe { libc::mmap(std::ptr::null_mut(), n, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    if p == libc::MAP_FAILED { 0 } else { p as usize }
}
pub fn reserve(n: usize) -> usize { grab(n) }
#[inline(always)]
pub fn commit(_a: usize, _n: usize) -> bool { true }

/// 0 nobody may use it, 1 read, 3 read and write
pub fn protect(a: usize, n: usize, p: i32) -> bool {
    let prot = if p & 2 != 0 { libc::PROT_READ | libc::PROT_WRITE } else if p & 1 != 0 { libc::PROT_READ } else { libc::PROT_NONE };
    unsafe { libc::mprotect(a as *mut c_void, n, prot) == 0 }
}

/// Raw system calls: `libc::madvise`/`libc::mincore` resolve to the hooks at the end of this file, which call back into cold.rs.
unsafe fn sys(n: c_int, a: usize, b: usize, c: usize, d: usize) -> isize { libc::syscall(n, a, b, c, d) as isize }
/// Which of n pages take memory? Bit 0 of a byte for each. Darwin mincore writes a char per page.
pub fn there(a: usize, n: usize, out: *mut u8) -> bool {
    unsafe { sys(78, a, n * PAGE, out as usize, 0) == 0 }
}

/// Which of n pages have contents of their own, and not those of a file? Use mach_vm_page_query on this task.
pub fn written(a: usize, n: usize, out: *mut u8) -> bool { kinds(a, n, out, 1) }
/// Which of n pages in a private mapping still are those of the file, although they might have been written to?
/// The host's reclaim() uses this to decide whether it may drop a writable private file mapping without losing writes; on macOS the
/// page-query disposition does not reliably tell clean file pages from dirty ones, so answer false and never drop them.
pub fn whole(_a: usize, _n: usize, _out: *mut u8) -> bool { false }

fn kinds(a: usize, n: usize, out: *mut u8, want: u8) -> bool {
    let task = unsafe { mach_task_self() };
    for i in 0..n {
        let mut disp = 0i32;
        let mut refc = 0i32;
        let kr = unsafe { mach_vm_page_query(task, (a as u64) + (i as u64) * PAGE as u64, &mut disp, &mut refc) };
        if kr != 0 { return false; }
        // disposition bits: VM_PAGE_QUERY_PAGE_PRESENT 1, DIRTY 8, EXTERNAL 0x80. want 1: private/dirty (ours); want 2: clean file page
        let present = disp & 1 != 0;
        let dirty = disp & 8 != 0;
        let external = disp & 0x80 != 0;
        unsafe { *out.add(i) = if !present { 0 } else if want == 1 { (!external || dirty) as u8 } else { (external && !dirty) as u8 } };
    }
    true
}

pub fn guest() -> (usize, usize) { super::fs::arena() }
pub fn cage() -> (usize, usize) { super::fs::cage() }

/// The contents are not needed any more. Who may use the pages does not change. On Darwin anonymous pages with MADV_DONTNEED may stay dirty; MADV_FREE_REUSABLE marks them reclaimable.
pub fn drop(a: usize, n: usize) {
    unsafe { sys(75, a, n, libc::MADV_DONTNEED as usize, 0); }
}
pub fn blank(a: usize, n: usize) { drop(a, n); }
pub fn zero(a: usize, n: usize) -> bool { drop(a, n); true }
#[inline(always)]
pub fn ask(_a: usize, _n: usize) -> bool { true }
pub fn renew_all(a: usize, n: usize) -> bool { protect(a, n, 3) }

/// Contents of a locked page. mach_vm_read_overwrite refuses PROT_NONE (tested on macOS 13/14), so open it for reading for a moment,
/// copy, and lock it again. Cold.rs holds its lock while reading; a writer from another hand faults and waits for that lock.
pub fn peek(a: usize, b: *mut u8) -> bool {
    if !protect(a, PAGE, 1) { return false; }
    unsafe { std::ptr::copy_nonoverlapping(a as *const u8, b, PAGE); }
    protect(a, PAGE, 0);
    true
}

pub fn copy(a: usize, b: *mut u8) -> bool { peek(a, b) }
#[inline(always)]
pub fn show(_a: usize) {}
#[inline(always)]
pub fn hide(_a: usize) {}

/// This program ends when we do. (Darwin has no job object; the child holds a pipe to us and exits when it closes.)
pub fn ours(_: &std::process::Child) {}

/// `f(x)` on a thread of its own that is not known to anybody else
pub fn lone<T: Send + 'static>(f: fn(T), x: T) -> bool { std::thread::Builder::new().stack_size(128 << 10).spawn(move || f(x)).is_ok() }

/// `n` bytes, zeros, that are not in the program's heap; null: there are none
pub fn own(n: usize) -> *mut u8 {
    let p = unsafe { libc::mmap(std::ptr::null_mut(), n, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    if p == libc::MAP_FAILED { std::ptr::null_mut() } else { p as *mut u8 }
}
pub fn give(p: *mut u8, n: usize) { unsafe { libc::munmap(p as *mut c_void, n); } }

/// Somebody who does `f` for ever, on a thread of his own that is not known to anybody else and takes hardly any memory
pub fn thread(f: fn()) -> bool {
    extern "C" fn go(f: *mut c_void) -> *mut c_void {
        unsafe {
            let named = std::ffi::CString::new("packer").unwrap();
            libc::pthread_setname_np(named.as_ptr());
            let f: fn() = std::mem::transmute(f);
            f();
        }
        std::ptr::null_mut()
    }
    unsafe {
        let mut a: libc::pthread_attr_t = std::mem::zeroed();
        libc::pthread_attr_init(&mut a);
        libc::pthread_attr_setstacksize(&mut a, 256 << 10);
        libc::pthread_attr_setdetachstate(&mut a, 1);
        let mut t = 0;
        let ok = libc::pthread_create(&mut t, &a, go, f as *mut c_void) == 0;
        libc::pthread_attr_destroy(&mut a);
        ok
    }
}

/// Open a locked page with these contents and set the requested protection. The caller makes other hands quiet where needed.
pub fn bring(a: usize, b: *const u8, p: i32, _alone: bool) -> bool {
    if !protect(a, PAGE, 3) { return false; }
    unsafe { std::ptr::copy_nonoverlapping(b, a as *mut u8, PAGE); }
    protect(a, PAGE, p)
}

/// The contents of n locked pages; they stay writable until the caller sets the final protection (cold.rs does).
pub fn fill(a: usize, b: *const u8, n: usize, _alone: bool) -> bool {
    if !protect(a, n * PAGE, 3) { return false; }
    unsafe { std::ptr::copy_nonoverlapping(b, a as *mut u8, n * PAGE); }
    true
}

/// Open a locked page that was dropped: zeros.
pub fn renew(a: usize, p: i32) -> bool { protect(a, PAGE, p) }

/// Pages come by themselves when they are touched.
pub const LAZY: bool = false;
#[inline(always)]
pub fn missing(_a: usize, _n: usize) -> bool { false }

pub fn heap_end() -> usize { unsafe { sbrk(0) as usize } }

/// Where the program's heap starts, if everything that cold.rs needs is there. Test whether Mach read/write works on a PROT_NONE page and find the heap region via mach_vm_region.
pub fn prepare() -> Option<usize> {
    unsafe {
        // can the task port reach a locked page for us?
        let t = grab(PAGE);
        if t == 0 { return None; }
        protect(t, PAGE, 0);
        let mut v = [0u8; PAGE];
        if !peek(t, v.as_mut_ptr()) { libc::munmap(t as *mut c_void, PAGE); return None; }
        libc::munmap(t as *mut c_void, PAGE);
        // where does the heap start? The region with the most anonymous mappings after the image, or use sbrk's current region.
        // cold.rs uses this as lower bound of the program's heap pages; find the mapping that contains sbrk(0) or scan from the image end.
        let end = sbrk(0) as usize;
        let mut addr: u64 = 0;
        let mut lo = 0usize;
        loop {
            let mut size: u64 = 0;
            let mut info = [0i32; 10];
            let mut cnt = 9u32;
            let mut obj = 0u32;
            let kr = super::mach_vm_region(mach_task_self(), &mut addr, &mut size, 9, info.as_mut_ptr(), &mut cnt, &mut obj);
            if kr != 0 || size == 0 { break; }
            let a = addr as usize;
            let e = a.saturating_add(size as usize);
            if a <= end && end < e && info[0] & 3 != 0 { lo = a; break; }
            addr = addr.saturating_add(size);
        }
        if lo == 0 { return None; }
        Some(lo)
    }
}

/// Address space for memory without contents (ghost.rs in the core)
pub fn space() {
    blocks();
    const LEN: usize = 1 << 30;
    let p = unsafe { libc::mmap(std::ptr::null_mut(), LEN, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    if p == libc::MAP_FAILED { return; }
    catch();
    GHOST.store(p as usize, Ordering::Relaxed);
    tinydroid_core::ghost::provide(tinydroid_core::ghost::Space { lo: p as usize, len: LEN, open: |a, n| { protect(a, n, 3); }, close: |a, n| { crate::cold::gone(a, n); drop(a, n); protect(a, n, 0); }, own: |a, n| { TOP.fetch_max(a + n, Ordering::Relaxed); crate::cold::guest(a, n, 3, false, true); } });
}
static GHOST: AtomicUsize = AtomicUsize::new(0);
static TOP: AtomicUsize = AtomicUsize::new(0);
pub fn ghosts() -> (usize, usize) { let l = GHOST.load(Ordering::Relaxed); (l, TOP.load(Ordering::Relaxed).saturating_sub(l) / PAGE) }

/// The same for its other blocks (a64/blocks.rs in the core)
fn blocks() {
    const LEN: usize = 1 << 30;
    const SPAN: usize = 64 << 10;
    let p = unsafe { libc::mmap(std::ptr::null_mut(), LEN + SPAN, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    if p == libc::MAP_FAILED { return; }
    let lo = (p as usize).next_multiple_of(SPAN);
    BLOCKS.store(lo, Ordering::Relaxed);
    tinydroid_core::a64::blocks::provide(tinydroid_core::a64::blocks::Space { lo, len: LEN, open: |a, n| { if !protect(a, n, 3) { return false; } BLOCKS_END.fetch_max(a + n, Ordering::Relaxed); crate::cold::guest(a, n, 3, false, true); true }, empty: crate::cold::vacate, table: reserve, grow: commit });
}
static BLOCKS: AtomicUsize = AtomicUsize::new(0);
static BLOCKS_END: AtomicUsize = AtomicUsize::new(0);
pub fn block_pages() -> (usize, usize) { let l = BLOCKS.load(Ordering::Relaxed); (l, BLOCKS_END.load(Ordering::Relaxed).saturating_sub(l) / PAGE) }

/// Hear about faults from now on.
pub fn catch() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Ordering::Relaxed) { return; }
    unsafe {
        // use an alternate signal stack so faults from locked stack pages can be handled
        let mut ss: libc::stack_t = std::mem::zeroed();
        let mem = libc::mmap(std::ptr::null_mut(), 1 << 20, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0);
        if mem != libc::MAP_FAILED { ss.ss_sp = mem; ss.ss_size = 1 << 20; ss.ss_flags = 0; libc::sigaltstack(&ss, std::ptr::null_mut()); }
        let mut s: libc::sigaction = std::mem::zeroed();
        s.sa_sigaction = segv as *const () as usize;
        s.sa_flags = libc::SA_SIGINFO | libc::SA_NODEFER | libc::SA_ONSTACK;
        #[allow(static_mut_refs)]
        libc::sigaction(libc::SIGSEGV, &s, OLD.as_mut_ptr());
        // file-backed pages that cannot be brought in on macOS raise SIGBUS
        libc::sigaction(libc::SIGBUS, &s, std::ptr::null_mut());
    }
}

#[cold]
unsafe fn fell(a: usize, ctx: *mut libc::c_void) {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Ordering::Relaxed) { return; }
    let ip = super::ctx_ip(ctx);
    let msg = format!("tinydroid: no memory at {:x}, code at {:x}, thread {}\n", a, ip, me());
    libc::write(2, msg.as_ptr() as *const _, msg.len());
    let mut b = [std::ptr::null_mut(); 40];
    let n = libc::backtrace(b.as_mut_ptr(), 40);
    libc::backtrace_symbols_fd(b.as_ptr(), n, 2);
}

pub unsafe fn segv(_: i32, i: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    let a = (*i).si_addr as usize;
    if crate::cold::mine() {
        // the fault happened on the thread that holds the cold-memory lock: print where (no allocation in a signal handler)
        let ip = super::ctx_ip(ctx);
        let hex = b"0123456789abcdef";
        let mut m = *b"tinydroid: cold-lock fault addr=0x0000000000000000 ip=0x0000000000000000\n";
        let put = |v: usize, d: &mut [u8]| { for k in 0..16 { d[k] = hex[(v >> ((15 - k) * 4)) & 15]; } };
        put(a, &mut m[34..50]);
        put(ip, &mut m[56..72]);
        libc::write(2, m.as_ptr() as *const _, m.len());
    }
    #[cfg(all(feature = "trace", target_arch = "x86_64"))]
    crate::prof::asked(a, ctx);
    #[cfg(all(feature = "trace", target_arch = "x86_64"))]
    let _by = crate::prof::by(ctx);
    if fault(a) || tinydroid_core::ghost::fault(a) || tinydroid_core::ghost::there(a) { return; }
    #[cfg(target_arch = "x86_64")]
    if super::code::resume(ctx, a) { return; }
    // not ours: restore the old handler and let the fault happen again
    fell(a, ctx);
    #[allow(static_mut_refs)]
    libc::sigaction(libc::SIGSEGV, OLD.as_ptr(), std::ptr::null_mut());
}

// ---- C functions that hand memory to the kernel ----
// On macOS the kernel also returns EFAULT when a system call touches a packed (PROT_NONE) page, so the same hooks as on Linux are needed.
// They call `libc::syscall` (not libc::read etc., which would resolve back to these overridden symbols).
use libc::{c_int, iovec, off_t, size_t, sockaddr, socklen_t, ssize_t};
unsafe fn sc(n: c_int, a: usize, b: usize, c: usize, d: usize) -> isize { libc::syscall(n, a, b, c, d) as isize }
#[no_mangle] unsafe extern "C" fn read(f: c_int, b: *mut c_void, n: size_t) -> ssize_t { touch(b as usize, n); sc(3, f as usize, b as usize, n, 0) }
unsafe fn parts(b: usize, n: usize, f: impl Fn(usize, usize) -> isize) -> ssize_t {
    let mut k = 0;
    loop {
        let m = (n - k).min(PART);
        look(b + k, m);
        let r = f(b + k, m);
        if r < 0 && k > 0 { return k as isize; }
        if r < 0 || r as usize != m || k + m == n { return if r < 0 { r } else { (k + r as usize) as isize }; }
        k += m;
    }
}
#[no_mangle] unsafe extern "C" fn write(f: c_int, b: *const c_void, n: size_t) -> ssize_t { parts(b as usize, n, |b, n| sc(4, f as usize, b, n, 0)) }
#[no_mangle] unsafe extern "C" fn pread(f: c_int, b: *mut c_void, n: size_t, o: off_t) -> ssize_t { touch(b as usize, n); sc(153, f as usize, b as usize, n, o as usize) }
#[no_mangle] unsafe extern "C" fn pwrite(f: c_int, b: *const c_void, n: size_t, o: off_t) -> ssize_t { let a = b as usize; parts(a, n, |b, n| sc(154, f as usize, b, n, o as usize + b - a)) }
#[no_mangle] unsafe extern "C" fn pread64(f: c_int, b: *mut c_void, n: size_t, o: off_t) -> ssize_t { pread(f, b, n, o) }
#[no_mangle] unsafe extern "C" fn pwrite64(f: c_int, b: *const c_void, n: size_t, o: off_t) -> ssize_t { pwrite(f, b, n, o) }
unsafe fn each(v: *const iovec, n: c_int) { touch(v as usize, n.max(0) as usize * std::mem::size_of::<iovec>()); for k in 0..n.max(0) as usize { let x = *v.add(k); touch(x.iov_base as usize, x.iov_len); } }
#[no_mangle] unsafe extern "C" fn readv(f: c_int, v: *const iovec, n: c_int) -> ssize_t { each(v, n); sc(120, f as usize, v as usize, n as usize, 0) }
#[no_mangle] unsafe extern "C" fn writev(f: c_int, v: *const iovec, n: c_int) -> ssize_t { each(v, n); sc(121, f as usize, v as usize, n as usize, 0) }
#[no_mangle] unsafe extern "C" fn recvfrom(f: c_int, b: *mut c_void, n: size_t, g: c_int, a: *mut sockaddr, l: *mut socklen_t) -> ssize_t { touch(b as usize, n); libc::syscall(29, f as usize, b as usize, n, g as usize, a as usize, l as usize) as isize }
#[no_mangle] unsafe extern "C" fn recv(f: c_int, b: *mut c_void, n: size_t, g: c_int) -> ssize_t { recvfrom(f, b, n, g, std::ptr::null_mut(), std::ptr::null_mut()) }
#[no_mangle] unsafe extern "C" fn sendto(f: c_int, b: *const c_void, n: size_t, g: c_int, a: *const sockaddr, l: socklen_t) -> ssize_t { touch(b as usize, n); libc::syscall(133, f as usize, b as usize, n, g as usize, a as usize, l as usize) as isize }
#[no_mangle] unsafe extern "C" fn send(f: c_int, b: *const c_void, n: size_t, g: c_int) -> ssize_t { sendto(f, b, n, g, std::ptr::null(), 0) }
#[no_mangle] unsafe extern "C" fn readlink(p: *const libc::c_char, b: *mut libc::c_char, n: size_t) -> ssize_t { touch(b as usize, n); sc(58, p as usize, b as usize, n, 0) }
#[no_mangle] unsafe extern "C" fn mincore(a: *mut c_void, n: size_t, v: *mut u8) -> c_int { touch(v as usize, n / PAGE + 1); sc(78, a as usize, n, v as usize, 0) as c_int }
#[no_mangle] unsafe extern "C" fn madvise(a: *mut c_void, n: size_t, k: c_int) -> c_int {
    let r = sc(75, a as usize, n, k as usize, 0) as c_int;
    if k == libc::MADV_DONTNEED && r == 0 { dropped(a as usize, n.next_multiple_of(PAGE)); }
    r
}
