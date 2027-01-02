//! Native macOS window (Cocoa/AppKit through the Objective-C runtime; no extra crates).
//! The device picture is drawn by an NSView; mouse, keyboard, scroll and drag events become device input.
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;
use tinydroid_core::gfx::geom::IRect;

type Id = *mut c_void;
type Sel = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint { x: f64, y: f64 }
#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize { w: f64, h: f64 }
#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect { origin: CGPoint, size: CGSize }
type NSRect = CGRect;

extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_msgSend_stret();
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(cls: Id);
    fn class_addMethod(cls: Id, name: Sel, imp: *const c_void, types: *const c_char) -> u8;
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(s: *mut c_void);
    fn CGDataProviderCreateWithData(info: *mut c_void, data: *const c_void, size: usize, release: *const c_void) -> *mut c_void;
    fn CGDataProviderRelease(p: *mut c_void);
    fn CGImageCreate(w: usize, h: usize, bpc: usize, bpp: usize, bpr: usize, space: *mut c_void, info: u32, prov: *mut c_void, decode: *const c_void, interp: u8, intent: u32) -> *mut c_void;
    fn CGImageRelease(img: *mut c_void);
    fn CGContextDrawImage(c: *mut c_void, r: CGRect, img: *mut c_void);
    fn CGContextSetRGBFillColor(c: *mut c_void, r: f64, g: f64, b: f64, a: f64);
    fn CGContextFillRect(c: *mut c_void, r: CGRect);
    fn CGSessionCopyCurrentDictionary() -> *mut c_void;
    fn CFRelease(x: *mut c_void);
}
#[link(name = "AppKit", kind = "framework")]
extern "C" {
    static NSDefaultRunLoopMode: Id;
}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {}

#[inline]
unsafe fn send_ptr() -> usize { objc_msgSend as *const () as usize }
#[inline]
unsafe fn stret_ptr() -> usize { objc_msgSend_stret as *const () as usize }
unsafe fn msg0<T>(o: Id, s: Sel) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel) -> T>(send_ptr())(o, s) }
unsafe fn msg1<T, A>(o: Id, s: Sel, a: A) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel, A) -> T>(send_ptr())(o, s, a) }
unsafe fn msg2<T, A, B>(o: Id, s: Sel, a: A, b: B) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel, A, B) -> T>(send_ptr())(o, s, a, b) }
unsafe fn msg3<T, A, B, C>(o: Id, s: Sel, a: A, b: B, c: C) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel, A, B, C) -> T>(send_ptr())(o, s, a, b, c) }
unsafe fn msg4<T, A, B, C, D>(o: Id, s: Sel, a: A, b: B, c: C, d: D) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel, A, B, C, D) -> T>(send_ptr())(o, s, a, b, c, d) }
unsafe fn ms0<T>(o: Id, s: Sel) -> T { let mut r: T = std::mem::zeroed(); std::mem::transmute::<usize, extern "C" fn(*mut T, Id, Sel)>(stret_ptr())(&mut r, o, s); r }
unsafe fn cls(n: &CStr) -> Id { objc_getClass(n.as_ptr()) }
fn sel(n: &str) -> Sel { let c = CString::new(n).unwrap(); unsafe { sel_registerName(c.as_ptr()) } }
unsafe fn nsstr(s: &str) -> Id { let c = CString::new(s).unwrap(); msg1::<Id, *const c_char>(cls(c"NSString"), sel("stringWithUTF8String:"), c.as_ptr()) }

const FLAG_SHIFT: u64 = 1 << 17;
const FLAG_CTRL: u64 = 1 << 18;
const FLAG_ALT: u64 = 1 << 19;
const FLAG_CMD: u64 = 1 << 20;
const MASK_FULLSCREEN: u64 = 1 << 14;

struct Frame { w: i32, h: i32, px: Vec<u8>, image: *mut c_void, provider: *mut c_void, space: *mut c_void }
impl Frame {
    fn new(w: i32, h: i32) -> Frame { Frame { w, h, px: vec![0u8; (w.max(1) as usize) * (h.max(1) as usize) * 4], image: std::ptr::null_mut(), provider: std::ptr::null_mut(), space: std::ptr::null_mut() } }
    unsafe fn ensure(&mut self) {
        if !self.provider.is_null() { return; }
        self.space = CGColorSpaceCreateDeviceRGB();
        self.provider = CGDataProviderCreateWithData(std::ptr::null_mut(), self.px.as_ptr() as *const c_void, self.px.len(), std::ptr::null());
    }
    unsafe fn ensure_image(&mut self) {
        if !self.image.is_null() { return; }
        self.ensure();
        // RGBA in memory, alpha unused (always 0xff): 32-bit big-endian component order, last component skipped
        self.image = CGImageCreate(self.w as usize, self.h as usize, 8, 32, self.w as usize * 4, self.space, 0x4000 | 5, self.provider, std::ptr::null(), 0, 0);
    }
    /// A new image over the same pixels: the layer sees it as new contents, so it draws it again.
    unsafe fn fresh_image(&mut self) -> *mut c_void {
        self.ensure();
        if self.image.is_null() { self.ensure_image(); return self.image; }
        let old = self.image;
        self.image = CGImageCreate(self.w as usize, self.h as usize, 8, 32, self.w as usize * 4, self.space, 0x4000 | 5, self.provider, std::ptr::null(), 0, 0);
        CGImageRelease(old);
        self.image
    }
    unsafe fn release(&mut self) {
        if !self.image.is_null() { CGImageRelease(self.image); self.image = std::ptr::null_mut(); }
        if !self.provider.is_null() { CGDataProviderRelease(self.provider); self.provider = std::ptr::null_mut(); }
        if !self.space.is_null() { CGColorSpaceRelease(self.space); self.space = std::ptr::null_mut(); }
    }
}
impl Drop for Frame { fn drop(&mut self) { unsafe { self.release(); } } }

struct Inner {
    win: Id, view: Id, frame: Option<Frame>,
    inputs: Vec<In>, say: Option<String>, typing: bool, down: bool, held: Vec<(u16, i32)>,
    title: String, dirty: bool, full: bool, view_size: (f64, f64), rebuild: bool,
}
unsafe impl Send for Inner {}

static G: Mutex<Option<Inner>> = Mutex::new(None);

#[derive(Debug, PartialEq)]
pub enum In { Touch(i32, f32, f32), Wheel(f32, f32, f32, f32), Key(i32, i32, i32), Text(String), Turn, Meter, Full(bool), File(String), Pick, Close, Lost(IRect) }

/// Is there a WindowServer session that can show a window?
pub fn there() -> bool {
    unsafe {
        let d = CGSessionCopyCurrentDictionary();
        if d.is_null() { return false; }
        CFRelease(d);
        true
    }
}

/// The device size for the window (720x1280, as on a large phone).
pub fn fit() -> (i32, i32, i32) { (720, 1280, 320) }

/// Where the graphics card can draw straight into the window: the view it draws into, where the picture is (in points,
/// from the lower left), and its size in pixels. None: no window or no picture yet.
pub fn gl_place() -> Option<(Id, f64, f64, f64, f64, i32, i32)> {
    let g = G.lock().ok()?;
    let g = g.as_ref()?;
    let f = g.frame.as_ref()?;
    let (vw, vh) = g.view_size;
    let (dw, dh) = (f.w as f64, f.h as f64);
    if vw <= 0.0 || vh <= 0.0 || dw <= 0.0 || dh <= 0.0 { return None; }
    let k = (vw / dw).min(vh / dh);
    let (iw, ih) = (dw * k, dh * k);
    let (l, t) = ((vw - iw) / 2.0, (vh - ih) / 2.0);
    let scale: f64 = unsafe {
        let win: Id = msg0(g.view, sel("window"));
        let s: f64 = if win.is_null() { 1.0 } else { msg0(win, sel("backingScaleFactor")) };
        if s > 0.0 { s } else { 1.0 }
    };
    Some((g.view, l, t, iw, ih, (iw * scale).round() as i32, (ih * scale).round() as i32))
}

fn visible() -> (f64, f64) {
    unsafe {
        let s: Id = msg0(cls(c"NSScreen"), sel("mainScreen"));
        if s.is_null() { return (1280.0, 800.0); }
        let f: NSRect = ms0(s, sel("visibleFrame"));
        (f.size.w.max(320.0), f.size.h.max(240.0))
    }
}
fn content_size(w: i32, h: i32) -> (f64, f64) {
    let (vw, vh) = visible();
    let k = (vh * 0.82 / h as f64).min(vw * 0.62 / w as f64).min(1.0).max(0.15);
    (w as f64 * k, h as f64 * k)
}

unsafe fn toggle_full(win: Id, on: bool) {
    if win.is_null() { return; }
    let mask: u64 = msg0(win, sel("styleMask"));
    if (mask & MASK_FULLSCREEN != 0) != on { msg1::<(), Id>(win, sel("toggleFullScreen:"), std::ptr::null_mut()); }
}

pub struct Window { pub inputs: Vec<In>, pub say: Option<String>, pub gone: bool }
impl Window {
    pub fn new() -> Window { Window { inputs: vec![], say: None, gone: false } }
    pub fn open(&mut self, w: i32, h: i32) { open(w, h); }
    pub fn adopt(&mut self, w: i32, h: i32) { if G.lock().map_or(true, |g| g.is_none()) { open(w, h); } else { self.turned(w, h); } }
    pub fn keep(&mut self) -> String { hide(); "mac".into() }
    pub fn turned(&mut self, w: i32, h: i32) {
        let (win, cs) = {
            let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
            let Some(g) = g.as_mut() else { return };
            let view = g.view;
            unsafe {
                let layer: Id = msg0(view, sel("layer"));
                if !layer.is_null() {
                    let pool = objc_autoreleasePoolPush();
                    msg0::<()>(cls(c"CATransaction"), sel("begin"));
                    msg1::<(), i8>(cls(c"CATransaction"), sel("setDisableActions:"), 1);
                    msg1::<(), Id>(layer, sel("setContents:"), std::ptr::null_mut());
                    msg0::<()>(cls(c"CATransaction"), sel("commit"));
                    objc_autoreleasePoolPop(pool);
                }
            }
            if let Some(f) = g.frame.take() { drop(f); }
            g.frame = Some(Frame::new(w, h));
            g.dirty = true;
            let cs = content_size(w, h);
            g.view_size = cs;
            (g.win, cs)
        };
        unsafe {
            let pool = objc_autoreleasePoolPush();
            msg1::<(), CGSize>(win, sel("setContentAspectRatio:"), CGSize { w: cs.0, h: cs.1 });
            msg1::<(), CGSize>(win, sel("setContentSize:"), CGSize { w: cs.0, h: cs.1 });
            objc_autoreleasePoolPop(pool);
        }
    }
    pub fn show(&mut self, all: &IRect, part: &IRect, px: &[u8], stride: usize, more: bool) {
        let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
        let Some(g) = g.as_mut() else { return };
        let Some(f) = g.frame.as_mut() else { return };
        let (fw, fh) = (f.w as i64, f.h as i64);
        let x0 = (part.l - all.l).max(0) as i64;
        let y0 = (part.t - all.t).max(0) as i64;
        let pw = part.w().max(0) as i64;
        let short = stride < part.w() as usize * 4;
        let ph = part.h().max(0) as i64;
        // a whole-width band of an RGBA frame is one copy
        if !short && x0 == 0 && pw == fw && stride == fw as usize * 4 {
            let ybeg = y0.max(0);
            let yend = (y0 + ph).min(fh);
            if yend > ybeg {
                let src = (ybeg - y0) as usize * stride;
                let dst = ybeg as usize * fw as usize * 4;
                let len = (yend - ybeg) as usize * stride;
                let n = len.min(px.len().saturating_sub(src)).min(f.px.len().saturating_sub(dst));
                f.px[dst..dst + n].copy_from_slice(&px[src..src + n]);
            }
        } else {
            let mut row = 0i64;
            for line in px.chunks_exact(stride) {
                let y = y0 + row;
                row += 1;
                if y < 0 || y >= fh { continue; }
                let cnt = pw.min(fw - x0).max(0);
                if !short {
                    for x in 0..cnt {
                        let o = x as usize * 4;
                        let d = ((y * fw + x0 + x) * 4) as usize;
                        if d + 3 < f.px.len() && o + 3 < line.len() { f.px[d..d + 4].copy_from_slice(&line[o..o + 4]); }
                    }
                } else {
                    for x in 0..cnt {
                        let v = line[x as usize * 2] as u32 | (line[x as usize * 2 + 1] as u32) << 8;
                        let d = ((y * fw + x0 + x) * 4) as usize;
                        if d + 3 < f.px.len() {
                            f.px[d] = ((v >> 11) << 3 | (v >> 13)) as u8;
                            f.px[d + 1] = ((v >> 5 & 63) << 2 | (v >> 9 & 3)) as u8;
                            f.px[d + 2] = ((v & 31) << 3 | (v >> 2 & 7)) as u8;
                            f.px[d + 3] = 255;
                        }
                    }
                }
            }
        }
        if !more { g.dirty = true; }
        // the CPU picture is what is seen now: a picture of the graphics card on top of it goes away
        if !more { super::gl::hide(); }
    }
    pub fn pump(&mut self) {
        pump_cocoa();
        let (ev, dirty, view, rebuild) = {
            let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
            let Some(g) = g.as_mut() else { return };
            let ev = std::mem::take(&mut g.inputs);
            let dirty = std::mem::take(&mut g.dirty);
            let rebuild = std::mem::take(&mut g.rebuild);
            if rebuild { if let Some(f) = g.frame.as_mut() { unsafe { f.release(); } } }
            (ev, dirty, g.view, rebuild)
        };
        self.inputs.extend(ev);
        unsafe {
            if dirty && !view.is_null() {
                let layer: Id = msg0(view, sel("layer"));
                if !layer.is_null() {
                    let img = {
                        let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
                        match g.as_mut().and_then(|g| g.frame.as_mut()) { Some(f) => f.fresh_image(), None => std::ptr::null_mut() }
                    };
                    if !img.is_null() {
                        let pool = objc_autoreleasePoolPush();
                        msg0::<()>(cls(c"CATransaction"), sel("begin"));
                        msg1::<(), i8>(cls(c"CATransaction"), sel("setDisableActions:"), 1);
                        msg1::<(), Id>(layer, sel("setContents:"), img as Id);
                        msg0::<()>(cls(c"CATransaction"), sel("commit"));
                        objc_autoreleasePoolPop(pool);
                    }
                } else {
                    msg0::<()>(view, sel("display"));
                }
            }
        }
    }
    pub fn named(&mut self, t: &str) {
        let changed = {
            let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
            match g.as_mut() { Some(g) if g.title != t => { g.title = t.into(); true } _ => false }
        };
        if !changed { return; }
        let win = G.lock().ok().and_then(|g| g.as_ref().map(|g| g.win)).unwrap_or(std::ptr::null_mut());
        if win.is_null() { return; }
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let s = nsstr(t);
            msg1::<(), Id>(win, sel("setTitle:"), s);
            objc_autoreleasePoolPop(pool);
        }
    }
    pub fn typing(&mut self, on: bool) { if let Ok(mut g) = G.lock() { if let Some(g) = g.as_mut() { g.typing = on; } } }
    pub fn full(&mut self, on: bool) {
        let win = {
            let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
            let Some(g) = g.as_mut() else { return };
            if g.full == on { return; }
            g.full = on;
            g.inputs.push(In::Full(on));
            g.win
        };
        unsafe { toggle_full(win, on); }
    }
    pub fn pick(&mut self) -> bool {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let panel: Id = msg0(cls(c"NSOpenPanel"), sel("openPanel"));
            if panel.is_null() { objc_autoreleasePoolPop(pool); return false; }
            msg1::<(), i8>(panel, sel("setCanChooseFiles:"), 1);
            msg1::<(), i8>(panel, sel("setCanChooseDirectories:"), 0);
            msg1::<(), i8>(panel, sel("setAllowsMultipleSelection:"), 0);
            let r: i64 = msg0(panel, sel("runModal"));
            let mut out: Option<String> = None;
            if r == 1 {
                let url: Id = msg0(panel, sel("URL"));
                if !url.is_null() {
                    let p: Id = msg0(url, sel("path"));
                    if !p.is_null() {
                        let c: *const c_char = msg0(p, sel("UTF8String"));
                        if !c.is_null() { out = Some(CStr::from_ptr(c).to_string_lossy().into_owned()); }
                    }
                }
            }
            objc_autoreleasePoolPop(pool);
            if let Some(p) = out { self.inputs.push(In::File(p)); true } else { false }
        }
    }
}

pub fn hide() {
    let win = G.lock().ok().and_then(|g| g.as_ref().map(|g| g.win)).unwrap_or(std::ptr::null_mut());
    if win.is_null() { return; }
    unsafe { msg1::<(), Id>(win, sel("orderOut:"), std::ptr::null_mut()); }
}

pub fn show_outside(p: &str) { let _ = std::process::Command::new("/usr/bin/open").arg(p).spawn(); }
pub fn open_url(u: &str) { let _ = std::process::Command::new("/usr/bin/open").arg(u).spawn(); }

fn setup_menu(app: Id) {
    unsafe {
        let main: Id = msg0(msg0::<Id>(cls(c"NSMenu"), sel("alloc")), sel("init"));
        let appitem: Id = msg3::<Id, Id, Sel, Id>(msg0::<Id>(cls(c"NSMenuItem"), sel("alloc")), sel("initWithTitle:action:keyEquivalent:"), nsstr("Tinydroid"), std::ptr::null_mut(), nsstr(""));
        let menu: Id = msg0(msg0::<Id>(cls(c"NSMenu"), sel("alloc")), sel("init"));
        let quit: Id = msg3::<Id, Id, Sel, Id>(msg0::<Id>(cls(c"NSMenuItem"), sel("alloc")), sel("initWithTitle:action:keyEquivalent:"), nsstr("Quit Tinydroid"), sel("terminate:"), nsstr("q"));
        msg1::<(), Id>(menu, sel("addItem:"), quit);
        msg1::<(), Id>(appitem, sel("setSubmenu:"), menu);
        msg1::<(), Id>(main, sel("addItem:"), appitem);
        msg1::<(), Id>(app, sel("setMainMenu:"), main);
    }
}

fn open(w: i32, h: i32) {
    init();
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let app: Id = msg0(cls(c"NSApplication"), sel("sharedApplication"));
        msg1::<(), i64>(app, sel("setActivationPolicy:"), 0);
        msg0::<()>(app, sel("finishLaunching"));
        setup_menu(app);
        let cs = content_size(w, h);
        let content = NSRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { w: cs.0, h: cs.1 } };
        let alloc: Id = msg0(cls(c"NSWindow"), sel("alloc"));
        let style: u64 = 1 | 2 | 4 | 8;
        let win: Id = std::mem::transmute::<usize, extern "C" fn(Id, Sel, NSRect, u64, u64, i8) -> Id>(send_ptr())(alloc, sel("initWithContentRect:styleMask:backing:defer:"), content, style, 2, 0);
        let valloc: Id = msg0(cls(c"TinydroidView"), sel("alloc"));
        let view: Id = msg1::<Id, NSRect>(valloc, sel("initWithFrame:"), content);
        msg1::<(), Id>(win, sel("setContentView:"), view);
        msg1::<(), Id>(win, sel("makeFirstResponder:"), view);
        let black: Id = msg0(cls(c"NSColor"), sel("blackColor"));
        if !black.is_null() {
            msg1::<(), Id>(win, sel("setBackgroundColor:"), black);
            let cg: *mut c_void = msg0(black, sel("CGColor"));
            msg1::<(), i8>(view, sel("setWantsLayer:"), 1);
            let layer: Id = msg0(view, sel("layer"));
            if !layer.is_null() {
                msg1::<(), *mut c_void>(layer, sel("setBackgroundColor:"), cg);
                msg1::<(), Id>(layer, sel("setContentsGravity:"), nsstr("resizeAspect"));
            }
        }
        msg1::<(), Id>(win, sel("setDelegate:"), view);
        msg1::<(), i8>(win, sel("setReleasedWhenClosed:"), 0);
        msg1::<(), Id>(win, sel("setTitle:"), nsstr("Tinydroid"));
        msg1::<(), CGSize>(win, sel("setContentAspectRatio:"), CGSize { w: cs.0, h: cs.1 });
        msg1::<(), CGSize>(win, sel("setContentMinSize:"), CGSize { w: cs.0.min(240.0), h: cs.1.min(240.0) });
        msg0::<()>(win, sel("center"));
        msg1::<(), Id>(win, sel("makeKeyAndOrderFront:"), std::ptr::null_mut());
        msg1::<(), i8>(app, sel("activateIgnoringOtherApps:"), 1);
        if let Ok(mut g) = G.lock() {
            *g = Some(Inner { win, view, frame: Some(Frame::new(w, h)), inputs: vec![], say: None, typing: false, down: false, held: vec![], title: "Tinydroid".into(), dirty: true, full: false, view_size: cs, rebuild: false });
        }
        objc_autoreleasePoolPop(pool);
    }
}

fn view_class() {
    unsafe {
        let sup = cls(c"NSView");
        let name = c"TinydroidView";
        let new = objc_allocateClassPair(sup, name.as_ptr(), 0);
        if new.is_null() { return; }
        macro_rules! method { ($n:literal, $f:expr, $t:literal) => { class_addMethod(new, sel($n), $f as *const () as *const c_void, $t.as_ptr()); } }
        method!("drawRect:", draw_rect, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}");
        method!("acceptsFirstResponder", accepts, c"c@:");
        method!("isOpaque", is_opaque, c"c@:");
        method!("mouseDown:", mouse_down, c"v@:@");
        method!("mouseDragged:", mouse_dragged, c"v@:@");
        method!("mouseUp:", mouse_up, c"v@:@");
        method!("rightMouseDown:", right_down, c"v@:@");
        method!("rightMouseUp:", right_up, c"v@:@");
        method!("scrollWheel:", scroll, c"v@:@");
        method!("keyDown:", key_down, c"v@:@");
        method!("keyUp:", key_up, c"v@:@");
        method!("flagsChanged:", flags_changed, c"v@:@");
        method!("windowShouldClose:", should_close, c"c@:@");
        objc_registerClassPair(new);
    }
}

fn pump_cocoa() {
    unsafe {
        let app: Id = msg0(cls(c"NSApplication"), sel("sharedApplication"));
        if app.is_null() { return; }
        let mode: Id = NSDefaultRunLoopMode;
        let date: Id = msg0(cls(c"NSDate"), sel("distantPast"));
        for _ in 0..512 {
            let pool = objc_autoreleasePoolPush();
            let ev: Id = msg4::<Id, u64, Id, Id, i8>(app, sel("nextEventMatchingMask:untilDate:inMode:dequeue:"), !0u64, date, mode, 1);
            if ev.is_null() { objc_autoreleasePoolPop(pool); break; }
            msg1::<(), Id>(app, sel("sendEvent:"), ev);
            objc_autoreleasePoolPop(pool);
        }
    }
}

unsafe fn view_point(view: Id, ev: Id) -> CGPoint {
    let p: CGPoint = msg0(ev, sel("locationInWindow"));
    msg2::<CGPoint, CGPoint, Id>(view, sel("convertPoint:fromView:"), p, std::ptr::null_mut())
}
fn to_dev(g: &Inner, p: CGPoint) -> (f32, f32) {
    let (vw, vh) = g.view_size;
    let Some(f) = g.frame.as_ref() else { return (0.0, 0.0) };
    if vw <= 0.0 || vh <= 0.0 { return (0.0, 0.0); }
    let (dw, dh) = (f.w as f64, f.h as f64);
    let k = (vw / dw).min(vh / dh);
    let (iw, ih) = (dw * k, dh * k);
    let l = (vw - iw) / 2.0;
    let t = (vh - ih) / 2.0;
    let u = ((p.x - l) / iw).clamp(0.0, 1.0) * dw;
    let v = ((t + ih - p.y) / ih).clamp(0.0, 1.0) * dh;
    (u as f32, v as f32)
}

unsafe fn event_chars(ev: Id) -> String {
    let s: Id = msg0(ev, sel("characters"));
    if s.is_null() { return String::new(); }
    let p: *const c_char = msg0(s, sel("UTF8String"));
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}
fn meta_of(flags: u64) -> i32 {
    let mut m = 0;
    if flags & FLAG_SHIFT != 0 { m |= 0x41; }
    if flags & FLAG_CTRL != 0 { m |= 0x3000; }
    if flags & FLAG_ALT != 0 { m |= 0x12; }
    m
}
fn special_code(kc: u16) -> i32 {
    match kc {
        53 => 4, 36 | 76 => 66, 51 => 67, 117 => 112, 48 => 61,
        123 => 21, 124 => 22, 125 => 20, 126 => 19,
        115 => 122, 119 => 123, 116 => 92, 121 => 93,
        122 => 131, 120 => 132, 99 => 133, 118 => 134, 96 => 135, 97 => 136, 98 => 137, 100 => 138, 101 => 139, 109 => 140, 103 => 141, 111 => 142,
        _ => 0,
    }
}
fn android_code(kc: u16) -> i32 {
    match kc {
        0 => 29, 1 => 47, 2 => 32, 3 => 34, 4 => 36, 5 => 35, 6 => 54, 7 => 52, 8 => 31, 9 => 50,
        11 => 30, 12 => 45, 13 => 51, 14 => 33, 15 => 46, 16 => 53, 17 => 48,
        18 => 8, 19 => 9, 20 => 10, 21 => 11, 23 => 12, 22 => 13, 25 => 14, 28 => 15, 26 => 16, 29 => 7,
        24 => 70, 27 => 69, 30 => 72, 33 => 71, 39 => 75, 41 => 74, 42 => 73, 43 => 55, 47 => 56, 44 => 76, 50 => 68,
        49 => 62,
        _ => 0,
    }
}

unsafe extern "C" fn accepts(_: Id, _: Sel) -> i8 { 1 }
unsafe extern "C" fn is_opaque(_: Id, _: Sel) -> i8 { 1 }

unsafe extern "C" fn draw_rect(this: Id, _: Sel, _r: NSRect) {
    let (cg, image) = {
        let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
        let Some(g) = g.as_mut() else { return };
        let Some(f) = g.frame.as_mut() else { return };
        f.ensure_image();
        let b: NSRect = ms0(this, sel("bounds"));
        g.view_size = (b.size.w, b.size.h);
        let ns: Id = msg0(cls(c"NSGraphicsContext"), sel("currentContext"));
        if ns.is_null() { return; }
        let cg: *mut c_void = msg0(ns, sel("CGContext"));
        (cg, (f.image, f.w as f64, f.h as f64, b.size.w, b.size.h))
    };
    if cg.is_null() || image.0.is_null() { return; }
    let (img, dw, dh, vw, vh) = image;
    CGContextSetRGBFillColor(cg, 0.0, 0.0, 0.0, 1.0);
    CGContextFillRect(cg, CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { w: vw, h: vh } });
    if dw <= 0.0 || dh <= 0.0 { return; }
    let k = (vw / dw).min(vh / dh);
    let (w, h) = (dw * k, dh * k);
    let (x, y) = ((vw - w) / 2.0, (vh - h) / 2.0);
    let r = CGRect { origin: CGPoint { x, y }, size: CGSize { w, h } };
    CGContextDrawImage(cg, r, img);
}

unsafe extern "C" fn mouse_down(this: Id, _: Sel, ev: Id) {
    let p = view_point(this, ev);
    let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
    if let Some(g) = g.as_mut() {
        g.down = true;
        let (x, y) = to_dev(g, p);
        g.inputs.push(In::Touch(0, x, y));
    }
}
unsafe extern "C" fn mouse_dragged(this: Id, _: Sel, ev: Id) {
    let p = view_point(this, ev);
    let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
    if let Some(g) = g.as_mut() {
        if g.down { let (x, y) = to_dev(g, p); g.inputs.push(In::Touch(2, x, y)); }
    }
}
unsafe extern "C" fn mouse_up(this: Id, _: Sel, ev: Id) {
    let p = view_point(this, ev);
    let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
    if let Some(g) = g.as_mut() {
        if g.down { g.down = false; let (x, y) = to_dev(g, p); g.inputs.push(In::Touch(1, x, y)); }
    }
}
unsafe extern "C" fn right_down(_: Id, _: Sel, _ev: Id) {
    if let Ok(mut g) = G.lock() { if let Some(g) = g.as_mut() { g.inputs.push(In::Key(0, 4, 0)); } }
}
unsafe extern "C" fn right_up(_: Id, _: Sel, _ev: Id) {
    if let Ok(mut g) = G.lock() { if let Some(g) = g.as_mut() { g.inputs.push(In::Key(1, 4, 0)); } }
}
unsafe extern "C" fn scroll(this: Id, _: Sel, ev: Id) {
    let p = view_point(this, ev);
    let dx: f64 = msg0(ev, sel("scrollingDeltaX"));
    let dy: f64 = msg0(ev, sel("scrollingDeltaY"));
    let precise: i8 = msg0(ev, sel("hasPreciseScrollingDeltas"));
    let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
    let Some(g) = g.as_mut() else { return };
    let (x, y) = to_dev(g, p);
    let far = g.frame.as_ref().map_or(100.0, |f| f.w.min(f.h) as f64 * 0.2);
    let unit = if precise != 0 { far / 40.0 } else { far };
    g.inputs.push(In::Wheel(x, y, (dx * unit) as f32, (dy * unit) as f32));
}
unsafe extern "C" fn key_down(_: Id, _: Sel, ev: Id) {
    let kc: u16 = msg0(ev, sel("keyCode"));
    let flags: u64 = msg0(ev, sel("modifierFlags"));
    let repeat: i8 = msg0(ev, sel("isARepeat"));
    if flags & FLAG_CMD != 0 {
        let (win, full, toggle) = {
            let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
            let Some(g) = g.as_mut() else { return };
            let mut toggle = false;
            match kc {
                15 => g.inputs.push(In::Turn),
                4 => { g.inputs.push(In::Key(0, 3, 0)); g.inputs.push(In::Key(1, 3, 0)); }
                3 => { g.full = !g.full; toggle = true; g.inputs.push(In::Full(g.full)); }
                _ => {}
            }
            (g.win, g.full, toggle)
        };
        if toggle { toggle_full(win, full); }
        if kc == 9 {
            let t = paste();
            if let Some(t) = t {
                if let Ok(mut g) = G.lock() { if let Some(g) = g.as_mut() { g.inputs.push(In::Text(t)); } }
            }
        }
        return;
    }
    let chars = if flags & (FLAG_CTRL | FLAG_ALT) == 0 { event_chars(ev) } else { String::new() };
    let meta = meta_of(flags);
    let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
    let Some(g) = g.as_mut() else { return };
    let sp = special_code(kc);
    if sp != 0 {
        if !g.held.iter().any(|h| h.0 == kc) {
            g.held.push((kc, sp));
            g.inputs.push(In::Key(0, sp, meta));
        }
        return;
    }
    if g.typing || flags & (FLAG_CTRL | FLAG_ALT) != 0 {
        if flags & (FLAG_CTRL | FLAG_ALT) == 0 && !chars.is_empty() && chars.chars().all(|c| !c.is_control()) {
            if let Some(In::Text(t)) = g.inputs.last_mut() { t.push_str(&chars); } else { g.inputs.push(In::Text(chars)); }
        }
        return;
    }
    let c = android_code(kc);
    if c != 0 && !g.held.iter().any(|h| h.0 == kc) {
        let _ = repeat;
        g.held.push((kc, c));
        g.inputs.push(In::Key(0, c, meta));
    }
}
unsafe extern "C" fn key_up(_: Id, _: Sel, ev: Id) {
    let kc: u16 = msg0(ev, sel("keyCode"));
    let flags: u64 = msg0(ev, sel("modifierFlags"));
    let meta = meta_of(flags);
    let mut g = match G.lock() { Ok(g) => g, Err(_) => return };
    if let Some(g) = g.as_mut() {
        if let Some(i) = g.held.iter().position(|h| h.0 == kc) {
            let c = g.held.remove(i).1;
            g.inputs.push(In::Key(1, c, meta));
        }
    }
}
unsafe extern "C" fn flags_changed(_: Id, _: Sel, ev: Id) {
    let kc: u16 = msg0(ev, sel("keyCode"));
    let flags: u64 = msg0(ev, sel("modifierFlags"));
    let (code, bit) = match kc {
        56 => (59, FLAG_SHIFT), 60 => (60, FLAG_SHIFT),
        59 => (113, FLAG_CTRL), 62 => (114, FLAG_CTRL),
        58 => (57, FLAG_ALT), 61 => (58, FLAG_ALT),
        _ => return,
    };
    let meta = meta_of(flags);
    let down = flags & bit != 0;
    if let Ok(mut g) = G.lock() { if let Some(g) = g.as_mut() { g.inputs.push(In::Key(if down { 0 } else { 1 }, code, meta)); } }
}
unsafe extern "C" fn should_close(_: Id, _: Sel, _ev: Id) -> i8 {
    if let Ok(mut g) = G.lock() { if let Some(g) = g.as_mut() { g.inputs.push(In::Close); } }
    0
}
unsafe fn paste() -> Option<String> {
    let pb: Id = msg0(cls(c"NSPasteboard"), sel("generalPasteboard"));
    if pb.is_null() { return None; }
    let s: Id = msg0(pb, sel("string"));
    if s.is_null() { return None; }
    let p: *const c_char = msg0(s, sel("UTF8String"));
    if p.is_null() { None } else { Some(CStr::from_ptr(p).to_string_lossy().into_owned()) }
}

/// Register the NSView subclass once before any window is made.
pub fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(view_class);
}
