//! Who takes addresses with a name of their own on macOS. LaunchServices needs an app bundle with CFBundleURLTypes in its Info.plist;
//! registering that is not implemented yet, so `claim` returns none (an address still reaches a running device when passed to --link by hand).
//! Local socket paths on macOS are limited to 104 bytes, so the socket for passing an address lives in the temp directory under a short name.
use std::io::{Read, Write};
use std::os::unix::net::*;
use std::sync::Mutex;

/// Be the one for these names, all but those that somebody has already. Returns which (none without LaunchServices registration).
pub fn claim(_names: &[String], _start: &[String]) -> Vec<String> { vec![] }

pub fn release(_names: &[String]) { if let Some((_, p)) = DOOR.lock().unwrap().take() { let _ = std::fs::remove_file(p); } }
static DOOR: Mutex<Option<(UnixListener, String)>> = Mutex::new(None);

fn fnv(s: &str) -> u64 { s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)) }
/// A short path for the socket, derived from the storage folder; kept in the user's temp directory.
fn place(data: &str) -> String {
    let abs = std::path::absolute(data).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| data.to_string());
    let base = std::env::var("TMPDIR").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/tmp".into());
    format!("{}/tinydroid-{}-{:016x}.s", base.trim_end_matches('/'), unsafe { libc::getuid() }, fnv(&abs))
}

pub fn listen(data: &str) {
    let mut d = DOOR.lock().unwrap();
    if d.is_some() { return; }
    let p = place(data);
    let _ = std::fs::remove_file(&p);
    let old = unsafe { libc::umask(0o177) };
    let l = UnixListener::bind(&p);
    unsafe { libc::umask(old); }
    if let Ok(l) = l { let _ = l.set_nonblocking(true); *d = Some((l, p)); }
}

pub fn come() -> Option<String> {
    let d = DOOR.lock().unwrap();
    let (mut s, _) = d.as_ref()?.0.accept().ok()?;
    let _ = (s.set_nonblocking(false), s.set_read_timeout(Some(std::time::Duration::from_millis(300))));
    let mut b = vec![];
    let _ = (&mut s).take(9000).read_to_end(&mut b);
    let _ = s.write_all(b"ok");
    String::from_utf8(b).ok()
}

pub fn send(data: &str, u: &str) -> bool {
    let p = place(data);
    let Some(mut s) = UnixStream::connect(p).ok() else { return false };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut b = [0u8; 2];
    s.write_all(u.as_bytes()).and_then(|_| s.shutdown(std::net::Shutdown::Write)).and_then(|_| s.read_exact(&mut b)).is_ok()
}
