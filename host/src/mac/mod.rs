//! What the host needs from macOS (Intel x86_64). The Linux module asserts Linux calls and paths; this one uses Mach, libproc and the C library.
//! Everything that is not implemented yet returns a clear error instead of pretending to work; the UI window and sound come later.
use std::os::fd::AsRawFd;

pub mod browser;
pub mod code;
pub mod fs;
pub mod gl;
pub mod link;
pub mod one;
pub mod page;
pub mod real;
pub mod screen;
pub mod sock;
mod sound;
mod window;

/// A process-wide lock for the mutable tables that Mach traps read (only reached from the fault handler and from page.rs threads).
pub static HEAP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

extern "C" {
    fn sysctlbyname(name: *const std::ffi::c_char, oldp: *mut std::ffi::c_void, oldlenp: *mut usize, newp: *mut std::ffi::c_void, newlen: usize) -> std::ffi::c_int;
    fn mach_task_self() -> u32;
    fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut std::ffi::c_void) -> i32;
    fn getrusage(who: i32, usage: *mut libc::rusage) -> i32;
    fn clock_gettime_nsec_np(clock: u32) -> u64;
    fn pthread_threadid_np(thread: libc::pthread_t, id: *mut u64) -> i32;
    fn pthread_mach_thread_np(thread: libc::pthread_t) -> u32;
    fn mach_thread_self() -> u32;
    fn thread_info(thread: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    fn mach_port_deallocate(task: u32, name: u32) -> i32;
    fn _dyld_get_image_header(index: u32) -> *const u8;
    fn _dyld_get_image_vmaddr_slide(index: u32) -> isize;
    fn _dyld_image_count() -> u32;
    pub fn proc_pidpath(pid: i32, buffer: *mut std::ffi::c_void, buffersize: u32) -> i32;
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut std::ffi::c_void, buffersize: i32) -> i32;
    pub fn mach_vm_region(task: u32, addr: *mut u64, size: *mut u64, flavor: u32, info: *mut i32, cnt: *mut u32, obj: *mut u32) -> i32;
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFLocaleCopyCurrent() -> *mut std::ffi::c_void;
    fn CFLocaleGetIdentifier(loc: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn CFStringGetCString(s: *mut std::ffi::c_void, buf: *mut u8, size: isize, enc: u32) -> u8;
    fn CFRelease(x: *mut std::ffi::c_void);
}

const TASK_VM_INFO: u32 = 22;
pub fn pressure_relief() { unsafe { malloc_zone_pressure_relief(libc::malloc_default_zone() as *mut std::ffi::c_void, 0); } }
const TASK_VM_INFO_COUNT: u32 = 89; // sizeof(task_vm_info_data_t)/4 = 89
const THREAD_BASIC_INFO: i32 = 3;
const THREAD_BASIC_INFO_COUNT: u32 = 10; // <mach/thread_info.h>
const CLOCK_MONOTONIC_RAW: u32 = 4;
const CLOCK_PROCESS_CPUTIME_ID_NS: u32 = 12;

/// Set the number of open files a process may have; the C library and Mach have no per-user equivalent of RLIMIT_NOFILE changes here.
pub fn init() {
    unsafe {
        let mut l: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) == 0 && l.rlim_cur < 32768 {
            l.rlim_cur = l.rlim_max.min(32768);
            let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &l);
        }
    }
}

/// macOS has no userfaultfd; file-backed pages may be mapped by the kernel in larger runs. Nothing to do.
pub fn exact(_a: usize, _n: usize) {}

pub fn random(b: &mut [u8]) {
    use std::io::Read;
    std::fs::File::open("/dev/urandom").expect("/dev/urandom").read_exact(b).expect("random");
}

/// There is nothing here that seals something for a user: his files are his (same rule as Linux).
pub fn seal(b: &[u8]) -> Option<Vec<u8>> { Some(b.to_vec()) }
pub fn unseal(b: &[u8]) -> Option<Vec<u8>> { Some(b.to_vec()) }

/// A file that nobody else can read (0600).
pub fn private(p: &str, b: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(p);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(p)?.write_all(b)
}

/// Give the pages of mapped files back to the kernel. macOS `madvise(MADV_DONTNEED)` on a shared file mapping drops clean pages.
pub fn forget(d: &[u8]) {
    if !fs::is_file(d) { return; }
    let a = (d.as_ptr() as usize + 4095) & !4095;
    let e = (d.as_ptr() as usize + d.len()) & !4095;
    if e > a { unsafe { libc::madvise(a as *mut libc::c_void, e - a, libc::MADV_DONTNEED); } }
}

/// Memory for translated code, for the whole program.
#[cfg(target_arch = "x86_64")]
pub fn translate() -> Result<(), &'static str> {
    page::catch();
    code::provide(64 << 20, std::env::var("TINYDROID_JIT").map_or(false, |v| v == "less"), page::guest().0)
}

/// The same for code made from Java.
#[cfg(target_arch = "x86_64")]
pub fn java_code() -> Result<tinydroid_core::dj::Space, &'static str> {
    page::catch();
    code::java(64 << 20, 16 << 20)
}

/// What the system says about the memory, for the log.
pub fn parts() -> String { String::new() }

fn vm_info() -> Option<[u64; 64]> {
    let mut info = [0u64; 64];
    let mut count = TASK_VM_INFO_COUNT;
    let kr = unsafe { task_info(mach_task_self(), TASK_VM_INFO, info.as_mut_ptr() as *mut i32, &mut count) };
    if kr != 0 { return None; }
    Some(info)
}
fn foot_and_resident() -> (u64, u64) {
    let Some(info) = vm_info() else { return (0, 0); };
    // task_vm_info offsets: resident_size 16 (qword 2), resident_size_peak 24 (qword 3), phys_footprint 144 (qword 18)
    let resident = info[2];
    let footprint = info[18];
    (footprint >> 10, resident >> 10)
}

/// KiB in memory, and what of it is pages of files. We report the physical footprint and the portion of it that is resident private memory (a conservative split on macOS).
pub fn resident() -> (u64, u64) {
    let (foot, resident) = foot_and_resident();
    let mapped = tinydroid_core::a64::jit::held().saturating_add(tinydroid_core::dj::held()) as u64 >> 10;
    let files = resident.saturating_sub(foot.min(resident)).saturating_add(mapped);
    (foot, files)
}

pub fn shown() -> (u64, u64) { let (r, f) = resident(); (r.saturating_sub(f), f) }

/// What this computer is, for the statistics: system, bytes of memory, processor threads, and whether it is ARM.
pub fn kind() -> (String, u64, usize, bool) {
    let mut os = [0u8; 128];
    let mut n = os.len();
    unsafe { sysctlbyname(c"kern.osproductversion".as_ptr(), os.as_mut_ptr() as *mut _, &mut n, std::ptr::null_mut(), 0); }
    let ver = String::from_utf8_lossy(&os[..n.saturating_sub(1).min(os.len())]).trim().to_string();
    let mut mem: u64 = 0;
    let mut m = std::mem::size_of::<u64>();
    unsafe { sysctlbyname(c"hw.memsize".as_ptr(), &mut mem as *mut _ as *mut _, &mut m, std::ptr::null_mut(), 0); }
    let ncpu = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as usize;
    let arm = cfg!(target_arch = "aarch64");
    (format!("macos {ver}"), mem, ncpu, arm)
}

/// The most that was resident at any time, in KiB. Darwin keeps peak footprint in `ri_phys_footprint` only for current/peak; we use `task_vm_info` peak resident.
pub fn most() -> u64 { vm_info().map_or(0, |i| i[3] >> 10) }

/// Resident, proportional, private and written, of files; in KiB. macOS has no smaps_rollup: use rusage_info_v2 resident/footprint and a share estimate.
pub fn usage() -> (u64, u64, u64, u64) {
    let Some(info) = vm_info() else { return (0, 0, 0, 0); };
    let resident = info[2] >> 10;
    let foot = info[18] >> 10;
    let file = foot.saturating_sub(resident);
    (resident, resident, foot.min(resident), file)
}

/// Bytes that this process has made the kernel write to a disk. `proc_pid_rusage` with RUSAGE_INFO_V2 gives disk I/O bytes; `ri_diskio_byteswritten` is at offset 17 u64 words.
pub fn written() -> u64 {
    let mut buf = [0u64; 32];
    let ok = unsafe { proc_pid_rusage(libc::getpid(), 2, buf.as_mut_ptr() as *mut libc::c_void) };
    if ok == 0 { buf[19] } else { 0 }
}

/// The mappings that hold most resident memory (from Mach VM region info, no smaps equivalent).
pub fn maps() {
    let mut addr: u64 = 0;
    let mut rows: Vec<(String, u64, u64)> = vec![];
    loop {
        let mut size: u64 = 0;
        let mut info = [0u32; 12];
        let mut count = 9u32; // vm_region_basic_info_64 count = 9
        let mut obj: u32 = 0;
        let kr = unsafe { mach_vm_region(mach_task_self(), &mut addr, &mut size, 9, info.as_mut_ptr() as *mut i32, &mut count, &mut obj) };
        if kr != 0 { break; }
        if size == 0 { break; }
        let prot = info[0];
        let shared = info[3] != 0;
        rows.push((format!("{} {}{}", if prot & 2 != 0 { "rw" } else if prot & 1 != 0 { "r-" } else { "--" }, if shared { "shared" } else { "private" }, ""), size >> 10, 0));
        addr = addr.saturating_add(size);
        if addr == 0 { break; }
    }
    rows.sort_by_key(|x| std::cmp::Reverse(x.1));
    for (n, k, _) in rows.iter().take(18) { println!("    {:>7} KiB mapped {n}", k); }
}

/// What this computer calls its time zone, a line for each name, and minutes east of Greenwich in the last one (core/src/zone.rs reads this)
pub fn zone() -> String {
    let link = std::fs::read_link("/etc/localtime").ok().and_then(|p| p.to_str()?.split_once("zoneinfo/").map(|x| x.1.to_string()));
    let v = [std::env::var("TZ").ok().map(|t| t.trim_start_matches(':').rsplit("zoneinfo/").next().unwrap_or("").to_string()), link, east().map(|m| format!("{m:+}"))];
    v.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

fn east() -> Option<i32> {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut m: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut m).is_null() { None } else { Some((m.tm_gmtoff / 60) as i32) }
    }
}

/// The languages of this computer, the best one first. CoreFoundation prefers the user's list; the C locale variables are used by --locale-like overrides.
pub fn languages() -> String {
    let of = |v: &[&str]| v.iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default().split('.').next().unwrap().replace('_', "-");
    // macOS GUI sessions often have no LANG: ask CoreFoundation for the preferred locale identifier (e.g. en_US -> en-US)
    let apple = unsafe {
        let loc = CFLocaleCopyCurrent();
        if loc.is_null() { String::new() } else {
            let id = CFLocaleGetIdentifier(loc);
            let mut b = [0u8; 128];
            let ok = !id.is_null() && CFStringGetCString(id, b.as_mut_ptr(), b.len() as isize, 0x0800_0100) != 0;
            CFRelease(loc);
            if ok { String::from_utf8_lossy(&b).split('\0').next().unwrap_or("").replace('_', "-") } else { String::new() }
        }
    };
    let env = of(&["LC_ALL", "LC_MESSAGES", "LANG"]);
    let mut v: Vec<String> = vec![];
    if !env.is_empty() && env != "C" { v.push(env.clone()); }
    if !apple.is_empty() && !v.contains(&apple) { v.push(apple.clone()); }
    if !env.is_empty() && !v.contains(&env) { v.push(env.clone()); }
    let list: Vec<&str> = v.iter().map(|s| s.as_str()).collect();
    let lang = if list.is_empty() { String::from("en-US") } else { list[0].to_string() };
    let mut all: Vec<String> = Vec::new();
    if !apple.is_empty() { all.push(apple); }
    all.extend(list.into_iter().map(|s| s.to_string()));
    tinydroid_core::machine::languages(&all, &if env.is_empty() { lang } else { env })
}

pub fn hours() -> Option<bool> { None }

/// Seconds of work so far
pub fn cpu() -> f64 {
    unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        (u.ru_utime.tv_sec + u.ru_stime.tv_sec) as f64 + (u.ru_utime.tv_usec + u.ru_stime.tv_usec) as f64 / 1e6
    }
}

/// Process CPU time in ns, exact as the host has it
pub fn spent() -> u64 { unsafe { clock_gettime_nsec_np(CLOCK_PROCESS_CPUTIME_ID_NS) } }

/// The same for this thread alone
pub fn alone() -> u64 { unsafe { thread_cpu_ns(libc::pthread_self()) } }

/// Thread CPU time in ns (thread_info THREAD_BASIC_INFO: user+system seconds/microseconds)
pub fn thread_cpu_ns(t: libc::pthread_t) -> u64 {
    unsafe {
        let port = pthread_mach_thread_np(t);
        let mut info = [0i32; 16];
        let mut count = THREAD_BASIC_INFO_COUNT;
        if thread_info(port, THREAD_BASIC_INFO, info.as_mut_ptr(), &mut count) != 0 { return 0; }
        let user_sec = info[0] as i64 as u64;
        let user_usec = info[1] as i64 as u64;
        let sys_sec = info[2] as i64 as u64;
        let sys_usec = info[3] as i64 as u64;
        (user_sec + sys_sec) * 1_000_000_000 + (user_usec + sys_usec) * 1_000
    }
}

/// A whole file in memory, page by page as it is read.
pub fn map(p: &str) -> Result<&'static [u8], String> {
    let f = std::fs::File::open(p).map_err(|e| format!("{p}: {e}"))?;
    let n = f.metadata().map_err(|e| e.to_string())?.len() as usize;
    unsafe {
        let a = libc::mmap(std::ptr::null_mut(), n, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0);
        if a == libc::MAP_FAILED { return Err(format!("{p}: mmap")); }
        libc::madvise(a, n, libc::MADV_RANDOM);
        exact(a as usize, n);
        fs::note(a as usize, n);
        #[cfg(feature = "lazy")]
        fs::hide(a as usize, n);
        Ok(std::slice::from_raw_parts(a as *const u8, n))
    }
}

/// Start this program again in the same process, with other arguments.
pub fn again(args: &[String]) -> ! {
    use std::os::unix::process::CommandExt;
    one::keep();
    let me = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("/proc/self/exe"));
    let e = std::process::Command::new(me).args(args).exec();
    panic!("exec: {e}")
}

/// A game runs: this process may take more of the computer than others. macOS: user-interactive QoS for this thread
/// (and a little more priority for the whole process, which needs no privileges for that).
pub fn game(on: bool) {
    extern "C" { fn pthread_set_qos_class_self_np(class: u32, priority: i32) -> i32; }
    unsafe {
        pthread_set_qos_class_self_np(if on { 0x21 } else { 0x15 }, 0);
        libc::setpriority(0, 0, if on { -5 } else { 0 });
    }
}
pub fn crowd() { sock::crowd(); }

/// Keep a socket open over `again`.
pub fn inherit(s: sock::Sock) { unsafe { libc::fcntl(s, libc::F_SETFD, 0); } }

/// The address of the program image (`_dyld_get_image_header(0)` plus slide): the first mapping in `/proc/self/maps` on Linux.
pub fn image_base() -> usize {
    unsafe { (_dyld_get_image_header(0) as usize).wrapping_add(_dyld_get_image_vmaddr_slide(0) as usize) }
}

/// macOS `ucontext_t` (the libc crate does not expose it on Apple): 56 bytes, uc_mcontext is at offset 48 and points to mcontext64.
#[repr(C)]
pub struct UContext {
    pub uc_onstack: i32,
    pub uc_sigmask: u32,
    pub uc_stack: libc::stack_t,
    pub uc_link: *mut UContext,
    pub uc_mcsize: usize,
    pub uc_mcontext: *mut u8,
}
/// x86_64 fault context helpers: macOS `ucontext_t` has `uc_mcontext` pointer to mcontext64, __ss at +16, thread state qwords:
/// rax=0 rbx=1 rcx=2 rdx=3 rdi=4 rsi=5 rbp=6 rsp=7 r8=8..r15=15 rip=16 rflags=17; __fs at +184, xmm0 at __fs+168 = mc+352.
pub unsafe fn ctx_thread_state(u: *mut std::ffi::c_void) -> *mut u64 {
    let uc = &*(u as *const UContext);
    uc.uc_mcontext.add(16) as *mut u64
}
pub unsafe fn ctx_xmm(u: *mut std::ffi::c_void) -> *const [u64; 2] {
    let uc = &*(u as *const UContext);
    uc.uc_mcontext.add(352) as *const [u64; 2]
}
pub unsafe fn ctx_ip(u: *mut std::ffi::c_void) -> usize {
    *ctx_thread_state(u).add(16) as usize
}
pub unsafe fn ctx_ip_rbx(u: *mut std::ffi::c_void) -> (usize, usize) {
    let ss = ctx_thread_state(u);
    (*ss.add(16) as usize, *ss.add(1) as usize)
}
/// Parent pid of `pid` through libproc, without /proc.
pub unsafe fn parent_of(pid: i32) -> i32 {
    let mut b = [0u8; 512];
    let n = proc_pidinfo(pid, 3, 0, b.as_mut_ptr() as *mut _, b.len() as i32);
    if n as usize >= 20 { u32::from_ne_bytes([b[16], b[17], b[18], b[19]]) as i32 } else { 0 }
}

pub fn dyld_images() -> Vec<(usize, usize)> {
    let mut v = vec![];
    let n = unsafe { _dyld_image_count() };
    for i in 0..n {
        let h = unsafe { _dyld_get_image_header(i) } as usize;
        let slide = unsafe { _dyld_get_image_vmaddr_slide(i) } as usize;
        if h != 0 { v.push((h.wrapping_add(slide), h)); }
    }
    v
}
