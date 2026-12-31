//! Sockets on macOS. Nothing blocks; errors are translated to Linux error numbers because the core's VFS and net layer speak those.
//! The event bell is a non-blocking self-pipe; waiting uses poll (macOS has no ppoll and no epoll/eventfd).
use std::os::fd::RawFd;
pub type Sock = RawFd;
type Addr = ([u8; 4], u16);

fn last() -> i32 { super::fs::mac_errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(5)) }
fn sys(r: isize) -> Result<usize, i32> { if r < 0 { Err(last()) } else { Ok(r as usize) } }

fn addr(a: Addr) -> libc::sockaddr_in {
    let mut s: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    s.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
    s.sin_family = libc::AF_INET as u8;
    s.sin_port = a.1.to_be();
    s.sin_addr.s_addr = u32::from_ne_bytes(a.0);
    s
}
fn back(a: &libc::sockaddr_in) -> Addr { (a.sin_addr.s_addr.to_ne_bytes(), u16::from_be(a.sin_port)) }

pub fn open(udp: bool) -> Result<Sock, i32> {
    let s = sys(unsafe { libc::socket(libc::AF_INET, if udp { libc::SOCK_DGRAM } else { libc::SOCK_STREAM }, 0) } as isize)? as Sock;
    let fl = unsafe { libc::fcntl(s, libc::F_GETFL) };
    unsafe { libc::fcntl(s, libc::F_SETFL, fl | libc::O_NONBLOCK); libc::fcntl(s, libc::F_SETFD, libc::FD_CLOEXEC); }
    let on = 1i32;
    // Never let a write to a closed socket kill the process (MSG_NOSIGNAL does not exist on macOS).
    unsafe { libc::setsockopt(s, libc::SOL_SOCKET, libc::SO_NOSIGPIPE, &on as *const _ as *const _, 4); }
    if !udp { unsafe { libc::setsockopt(s, libc::IPPROTO_TCP, libc::TCP_NODELAY, &on as *const _ as *const _, 4); } }
    if udp { unsafe { libc::setsockopt(s, libc::SOL_SOCKET, libc::SO_BROADCAST, &on as *const _ as *const _, 4); } }
    watch(s);
    Ok(s)
}

static BELL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
static DOOR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
fn bell() -> i32 { BELL.load(std::sync::atomic::Ordering::Relaxed) }
fn make_pipe() -> (i32, i32) {
    let mut f = [-1i32; 2];
    if unsafe { libc::pipe(f.as_mut_ptr()) } != 0 { return (-1, -1); }
    for x in f { let fl = unsafe { libc::fcntl(x, libc::F_GETFL) }; unsafe { libc::fcntl(x, libc::F_SETFL, fl | libc::O_NONBLOCK); libc::fcntl(x, libc::F_SETFD, libc::FD_CLOEXEC); } }
    (f[0], f[1])
}
fn hang() {
    let (r, w) = make_pipe();
    BELL.store(r, std::sync::atomic::Ordering::Relaxed);
    DOOR.store(w, std::sync::atomic::Ordering::Relaxed);
}
pub fn watch(_s: Sock) { door(); }
pub fn belled() -> bool { bell() >= 0 }
pub fn rang() -> bool {
    let r = bell();
    if r < 0 { return false; }
    let mut b = [0u8; 4096];
    let mut any = false;
    loop {
        let n = unsafe { libc::read(r, b.as_mut_ptr() as *mut _, b.len()) };
        if n <= 0 { break; }
        any = true;
    }
    any
}
pub fn door() { if bell() < 0 { hang(); } }
pub fn stir() { ring(); }
fn ring() { let w = DOOR.load(std::sync::atomic::Ordering::Relaxed); if w >= 0 { let v = 1u8; unsafe { libc::write(w, &v as *const _ as *const _, 1); } } }
pub fn rest(ns: u64) { if bell() < 0 && HANDS.load(std::sync::atomic::Ordering::Relaxed) < 0 { std::thread::sleep(std::time::Duration::from_nanos(ns)); } else { wait(&[], ns); } }

pub fn connect(s: Sock, to: Addr) -> Result<(), i32> {
    let a = addr(to);
    match sys(unsafe { libc::connect(s, &a as *const _ as *const libc::sockaddr, std::mem::size_of_val(&a) as u32) } as isize) {
        Ok(_) => Ok(()),
        // Darwin reports EINPROGRESS (mapped to 115 by last()) for non-blocking connects
        Err(e) => Err(e),
    }
}

/// Datagrams may come from anybody again. Darwin has no AF_UNSPEC disconnect for UDP necessarily; use connect to 0.0.0.0:0 which clears the peer.
pub fn part(s: Sock) -> Result<(), i32> {
    let mut a = addr(([0; 4], 0));
    a.sin_family = libc::AF_UNSPEC as u8;
    let r = sys(unsafe { libc::connect(s, &a as *const _ as *const libc::sockaddr, std::mem::size_of_val(&a) as u32) } as isize);
    if r.is_err() {
        let mut b = addr(([0; 4], 0));
        b.sin_family = libc::AF_INET as u8;
        return sys(unsafe { libc::connect(s, &b as *const _ as *const libc::sockaddr, std::mem::size_of_val(&b) as u32) } as isize).map(|_| ());
    }
    r.map(|_| ())
}

pub fn send(s: Sock, b: &[u8]) -> Result<usize, i32> { sys(unsafe { libc::send(s, b.as_ptr() as *const _, b.len(), 0) } as isize) }
pub fn send_to(s: Sock, b: &[u8], to: Addr) -> Result<usize, i32> {
    let a = addr(to);
    sys(unsafe { libc::sendto(s, b.as_ptr() as *const _, b.len(), 0, &a as *const _ as *const libc::sockaddr, std::mem::size_of_val(&a) as u32) } as isize)
}
pub fn recv(s: Sock, b: &mut [u8], peek: bool) -> Result<(usize, Addr), i32> {
    crate::cold::touch(b.as_ptr() as usize, b.len());
    let mut a = addr(([0; 4], 0));
    let mut l = std::mem::size_of_val(&a) as u32;
    let n = sys(unsafe { libc::recvfrom(s, b.as_mut_ptr() as *mut _, b.len(), if peek { libc::MSG_PEEK } else { 0 }, &mut a as *mut _ as *mut libc::sockaddr, &mut l) } as isize)?;
    Ok((n, back(&a)))
}

pub fn ready(s: Sock) -> u16 {
    let mut p = libc::pollfd { fd: s, events: libc::POLLIN | libc::POLLOUT, revents: 0 };
    unsafe { libc::poll(&mut p, 1, 0); }
    p.revents as u16
}
pub fn avail(s: Sock) -> usize { let mut n = 0i32; unsafe { libc::ioctl(s, libc::FIONREAD, &mut n); } n.max(0) as usize }
pub fn knock(s: Sock) -> bool { ready(s) & 1 != 0 }

pub fn connected(s: Sock) -> Option<i32> {
    let mut p = libc::pollfd { fd: s, events: libc::POLLOUT, revents: 0 };
    if unsafe { libc::poll(&mut p, 1, 0) } <= 0 { return None; }
    let (mut e, mut l) = (0i32, 4u32);
    unsafe { libc::getsockopt(s, libc::SOL_SOCKET, libc::SO_ERROR, &mut e as *mut _ as *mut _, &mut l); }
    Some(super::fs::mac_errno(e))
}
pub fn name(s: Sock) -> Addr {
    let mut a = addr(([0; 4], 0));
    let mut l = std::mem::size_of_val(&a) as u32;
    unsafe { libc::getsockname(s, &mut a as *mut _ as *mut libc::sockaddr, &mut l); }
    back(&a)
}
pub fn shut(s: Sock, how: i32) { unsafe { libc::shutdown(s, how); } }
pub fn close(s: Sock) { unsafe { libc::close(s); } }
pub fn alone(s: Sock) { unsafe { libc::fcntl(s, libc::F_SETFD, libc::FD_CLOEXEC); } }
pub fn adopt(s: Sock) -> Sock { alone(s); s }

pub fn lookup(h: &str, done: impl FnOnce(Vec<Vec<u8>>) + Send + 'static) {
    let (h, a) = (h.to_string(), crate::cold::blind());
    std::thread::spawn(move || { let r = resolve(&h); drop(a); done(r); ring(); });
}
pub fn answers() {}

/// The servers that this computer asks for names. macOS keeps them in the SystemConfiguration dynamic store; /etc/resolv.conf is often a stub,
/// so ask `scutil --dns` when possible and fall back to /etc/resolv.conf.
pub fn resolvers() -> Vec<[u8; 4]> {
    let mut v = vec![];
    if let Ok(o) = std::process::Command::new("/usr/sbin/scutil").args(["--dns"]).output() {
        let s = String::from_utf8_lossy(&o.stdout);
        for l in s.lines() {
            if let Some(i) = l.find("nameserver[") {
                if let Some((_, rest)) = l[i..].split_once(": ") {
                    if let Ok(a) = rest.trim().parse::<std::net::Ipv4Addr>() { if !a.is_unspecified() && !v.contains(&a.octets()) { v.push(a.octets()); } }
                }
            }
            if v.len() >= 3 { break; }
        }
    }
    if v.is_empty() {
        let s = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        for l in s.lines() {
            if let Some(a) = l.trim().strip_prefix("nameserver").and_then(|x| x.trim().parse::<std::net::Ipv4Addr>().ok()) {
                if !a.is_unspecified() { v.push(a.octets()); }
            }
            if v.len() >= 3 { break; }
        }
    }
    v
}

pub fn resolve(h: &str) -> Vec<Vec<u8>> {
    use std::net::ToSocketAddrs;
    if let Some(ip) = crate::net::back(h) {
        let a = addr((ip, 0));
        let mut b = [0u8; 256];
        if unsafe { libc::getnameinfo(&a as *const _ as *const libc::sockaddr, std::mem::size_of_val(&a) as u32, b.as_mut_ptr() as *mut _, 256, std::ptr::null_mut(), 0, libc::NI_NAMEREQD) } != 0 { return vec![]; }
        return b.split(|c| *c == 0).take(1).map(|n| n.to_vec()).collect();
    }
    (h, 0).to_socket_addrs().map_or(vec![], |i| i.filter_map(|a| if let std::net::IpAddr::V4(i) = a.ip() { Some(i.octets().to_vec()) } else { None }).collect())
}

static HANDS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
static HREAD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
pub fn crowd() {
    if HANDS.load(std::sync::atomic::Ordering::Relaxed) >= 0 { return; }
    let (r, w) = make_pipe();
    HREAD.store(r, std::sync::atomic::Ordering::Relaxed);
    HANDS.store(w, std::sync::atomic::Ordering::Relaxed);
    tinydroid_core::hands::bell(|| { let w = HANDS.load(std::sync::atomic::Ordering::Relaxed); if w >= 0 { let v = 1u8; unsafe { libc::write(w, &v as *const _ as *const _, 1); } } });
}

pub fn wait(l: &[(Sock, bool)], ns: u64) {
    let mut p: Vec<libc::pollfd> = l.iter().map(|(s, w)| libc::pollfd { fd: *s, events: libc::POLLIN | if *w { libc::POLLOUT } else { 0 }, revents: 0 }).collect();
    let b = bell();
    if b >= 0 { p.push(libc::pollfd { fd: b, events: libc::POLLIN, revents: 0 }); }
    let h = HREAD.load(std::sync::atomic::Ordering::Relaxed);
    if h >= 0 { p.push(libc::pollfd { fd: h, events: libc::POLLIN, revents: 0 }); }
    let ms = ((ns / 1_000_000).min(i32::MAX as u64) as i32).max(0);
    tinydroid_core::hands::sleep(|| unsafe {
        libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, ms);
        if b >= 0 && p.get(p.len().saturating_sub(if h >= 0 { 2 } else { 1 })).is_some_and(|x| x.fd == b && x.revents != 0) { let mut v = [0u8; 256]; while libc::read(b, v.as_mut_ptr() as *mut _, v.len()) > 0 {} }
        if h >= 0 && p.last().is_some_and(|x| x.fd == h && x.revents != 0) { let mut v = [0u8; 256]; while libc::read(h, v.as_mut_ptr() as *mut _, v.len()) > 0 {} }
    });
}
