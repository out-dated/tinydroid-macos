//! The window as the device sees it: what somebody did there goes in, pictures, sound and messages come out (crate::serve::Front).
use super::sound::Speaker;
use super::window::{self, In, Window};
use crate::os::sock::Sock;
use crate::serve::{self, Front};
use tinydroid_core::gfx::geom::IRect;
use tinydroid_core::machine::*;
use tinydroid_core::tr;

pub struct Screen { w: Window, s: Speaker, data: String, open: Option<String>, close: bool }
pub fn there() -> bool { window::there() }
impl Screen {
    pub fn new() -> Result<Screen, String> { Ok(Screen { w: Window::new(), s: Speaker::default(), data: String::new(), open: None, close: false }) }
    pub fn resume(_s: &str) -> Option<Screen> { None }
    pub fn fit(&mut self) -> (i32, i32, i32) { window::fit() }
    pub fn begin(&mut self, new: bool, w: i32, h: i32, data: &str) { self.data = data.into(); if new { self.w.open(w, h); } else { self.w.become(w, h); } }
}
impl Front for Screen {
    fn keep(&mut self) -> Option<String> { self.s.close(); Some(self.w.keep()) }
    fn sleep(&self, ns: u64, more: Vec<(Sock, bool)>) {
        // the window has no descriptor to wait on: poll sockets and the clock often enough for input and frames
        crate::os::sock::wait(&more, ns.min(4_000_000));
    }
    fn tell(&mut self, s: &str) {
        match s.split_once(' ') {
            Some(("typing", v)) => self.w.typing(v == "1"),
            Some(("full", v)) => self.w.full(v == "1"),
            Some(("url", u)) if u.starts_with("http") => window::open_url(u),
            Some(("reveal", p)) => window::show_outside(p),
            _ => {}
        }
    }
    fn listening(&self) -> bool { true }
    fn hear(&mut self, pcm: &[i16]) { self.s.play(pcm); }
    fn pump(&mut self, m: &mut Machine) {
        self.s.go_on();
        self.w.pump();
        for i in std::mem::take(&mut self.w.inputs) {
            match i {
                In::Touch(a, x, y) => m.touch(a, x, y),
                In::Wheel(x, y, dx, dy) => m.wheel(x, y, dx, dy, true),
                In::Key(a, k, s) => m.key(a, k, s),
                In::Text(t) => m.text(&t),
                In::Turn => m.turn(""),
                In::Meter => {}
                In::Full(on) => m.tell("Ltinydroid/Prefs;", "full(Ljava/lang/String;)V", if on { "1" } else { "0" }),
                In::Lost(r) => m.expose(r),
                In::Pick => { self.pick(); }
                In::Close => { self.close = true; window::hide(); }
                In::File(p) => match serve::take(&self.data, &p) {
                    Some((n, true)) => self.open = Some(format!("/data/app/{n}")),
                    r => tinydroid_core::fw::sysui::toast(&mut m.vm, &r.map_or(tr!("The file can't be copied").into(), |x| tr!("Copied to Downloads: {0}", x.0)), 5000),
                },
            }
        }
        if let Some(t) = self.w.say.take() { tinydroid_core::fw::sysui::toast(&mut m.vm, &t, 8000); }
    }
    fn opened(&mut self) -> Option<String> { self.open.take() }
    fn ready(&self) -> bool { true }
    fn turned(&mut self, w: i32, h: i32) { self.w.turned(w, h) }
    fn show(&mut self, all: &IRect, part: &IRect, px: &[u8], stride: usize, more: bool) { self.w.show(all, part, px, stride, more) }
    fn title(&mut self, t: &str) { self.w.named(t) }
    fn pick(&mut self) -> bool { self.w.pick() }
    fn closing(&mut self) -> bool { std::mem::take(&mut self.close) }
    fn gone(&self) -> bool { self.w.gone }
}
