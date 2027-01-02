//! OpenGL on the graphics card of a Mac through AppKit's NSOpenGLContext (OpenGL.framework): offscreen contexts, OpenGL 4.1 core.
//! Objects are shared between contexts as on any desktop, and a game that fills the screen gets a view of its own on top of the
//! CPU picture, where the card draws without us: nobody reads the frame back and nobody waits for the card (like host/src/win/gl.rs).
//! TINYDROID_GL=direct: also for programs that only look like a card.
use tinydroid_core::gl::host::Driver;
use std::ffi::{c_char, c_void, CStr, CString};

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
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(cls: Id);
    fn class_addMethod(cls: Id, name: Sel, imp: *const c_void, types: *const c_char) -> u8;
    fn dlopen(n: *const c_char, f: i32) -> *mut c_void;
    fn dlsym(h: *mut c_void, n: *const c_char) -> *mut c_void;
}

#[inline]
unsafe fn send_ptr() -> usize { objc_msgSend as *const () as usize }
unsafe fn msg0<T>(o: Id, s: Sel) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel) -> T>(send_ptr())(o, s) }
unsafe fn msg1<T, A>(o: Id, s: Sel, a: A) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel, A) -> T>(send_ptr())(o, s, a) }
unsafe fn msg2<T, A, B>(o: Id, s: Sel, a: A, b: B) -> T { std::mem::transmute::<usize, extern "C" fn(Id, Sel, A, B) -> T>(send_ptr())(o, s, a, b) }
unsafe fn cls(n: &CStr) -> Id { objc_getClass(n.as_ptr()) }
fn sel(n: &str) -> Sel { let c = CString::new(n).unwrap(); unsafe { sel_registerName(c.as_ptr()) } }

pub struct Cgl { fmt: Id, lib: *mut c_void, /* since when a picture is on its way into the window, and the one before */ since: [std::time::Instant; 2] }
/// macOS OpenGL 4.1 core lacks glInvalidateFramebuffer (OpenGL 4.3 / ES 3.0). It is a hint that a framebuffer's
/// contents may be discarded; doing nothing keeps the contents and is valid.
unsafe extern "C" fn invalidate_noop(_target: u32, _num: i32, _attachments: *const u32) {}
/// `big`: unused, macOS has no OpenGL ES here; the core always gets desktop OpenGL from this driver.
pub fn open(_big: bool) -> Result<Box<dyn Driver>, String> {
    unsafe {
        // OpenGL 4.1 core, double buffered, 24-bit colour, 8-bit alpha, 24-bit depth, 8-bit stencil, accelerated
        let want: [u32; 13] = [99, 0x4100, 5, 8, 24, 11, 8, 12, 24, 13, 8, 73, 0];
        let any: [u32; 12] = [99, 0x4100, 5, 8, 24, 11, 8, 12, 24, 13, 8, 0];
        let mut fmt: Id = std::ptr::null_mut();
        for a in [&want[..], &any[..]] {
            let alloc: Id = msg0(cls(c"NSOpenGLPixelFormat"), sel("alloc"));
            if alloc.is_null() { continue; }
            fmt = msg1::<Id, *const u32>(alloc, sel("initWithAttributes:"), a.as_ptr());
            if !fmt.is_null() { break; }
        }
        if fmt.is_null() { return Err("no OpenGL pixel format on this Mac".into()); }
        let lib = dlopen(c"/System/Library/Frameworks/OpenGL.framework/OpenGL".as_ptr(), 1 | 8);
        if lib.is_null() { msg0::<()>(fmt, sel("release")); return Err("OpenGL.framework can't be loaded".into()); }
        Ok(Box::new(Cgl { fmt, lib, since: [std::time::Instant::now(); 2] }))
    }
}
impl Driver for Cgl {
    fn create(&mut self, share: u64) -> u64 {
        unsafe {
            let sctx = if share == 0 { std::ptr::null_mut() } else { share as Id };
            let alloc: Id = msg0(cls(c"NSOpenGLContext"), sel("alloc"));
            if alloc.is_null() { return 0; }
            let c = msg2::<Id, Id, Id>(alloc, sel("initWithFormat:shareContext:"), self.fmt, sctx);
            if c.is_null() { 0 } else { c as u64 }
        }
    }
    fn destroy(&mut self, c: u64) {
        if c == 0 { return; }
        unsafe { let id = c as Id; msg0::<()>(id, sel("clearDrawable")); msg0::<()>(id, sel("release")); }
    }
    fn current(&mut self, c: u64) -> bool {
        unsafe {
            if c == 0 { msg0::<()>(cls(c"NSOpenGLContext"), sel("clearCurrentContext")); }
            else { msg0::<()>(c as Id, sel("makeCurrentContext")); }
            true
        }
    }
    fn address(&mut self, n: &CStr) -> usize {
        unsafe {
            let p = dlsym(self.lib, n.as_ptr()) as usize;
            if p != 0 { return p; }
            if n.to_bytes() == b"glInvalidateFramebuffer" { return invalidate_noop as *const () as usize; }
            if n.to_bytes() == b"glInvalidateSubFramebuffer" { return 0; }
            0
        }
    }
    // desktop OpenGL (4.1 core); the core adapts shaders and calls for a non-ES driver
    fn es(&self) -> bool { false }
    fn begin(&mut self) { self.since = [std::time::Instant::now(), self.since[0]]; }
    fn window(&mut self, c: u64) -> Option<(i32, i32)> {
        if !tinydroid_core::gl::host::direct() { return None; }
        let (parent, x, y, w, h, pxw, pxh) = super::window::gl_place()?;
        if w <= 0.0 || h <= 0.0 || pxw <= 0 || pxh <= 0 { return None; }
        unsafe {
            let f = &mut *std::ptr::addr_of_mut!(FRONT);
            if f.view.is_null() {
                front_class();
                let alloc: Id = msg0(cls(c"TinyGLView"), sel("alloc"));
                if alloc.is_null() { return None; }
                let v: Id = msg1::<Id, NSRect>(alloc, sel("initWithFrame:"), NSRect { origin: CGPoint { x, y }, size: CGSize { w, h } });
                if v.is_null() { return None; }
                msg1::<(), i8>(v, sel("setWantsBestResolutionOpenGLSurface:"), 1);
                msg1::<(), u64>(v, sel("setAutoresizingMask:"), 0);
                f.view = v;
                f.parent = std::ptr::null_mut();
            }
            if f.parent != parent {
                if !f.parent.is_null() { msg0::<()>(f.view, sel("removeFromSuperview")); }
                msg1::<(), Id>(parent, sel("addSubview:"), f.view);
                f.parent = parent;
            }
            let r = NSRect { origin: CGPoint { x, y }, size: CGSize { w, h } };
            if f.at != (x, y, w, h) {
                msg1::<(), NSRect>(f.view, sel("setFrame:"), r);
                f.at = (x, y, w, h);
            }
            msg1::<(), i8>(f.view, sel("setHidden:"), 0);
            let ctx = c as Id;
            if f.ctx != ctx {
                if !f.ctx.is_null() { msg0::<()>(f.ctx, sel("clearDrawable")); }
                msg1::<(), Id>(ctx, sel("setView:"), f.view);
                // when a picture is due we know ourselves
                let interval: i32 = 0;
                msg2::<(), *const i32, i64>(ctx, sel("setValues:forParameter:"), &interval, 222);
                f.ctx = ctx;
                f.note = true;
            }
            msg0::<()>(ctx, sel("makeCurrentContext"));
            msg0::<()>(ctx, sel("update"));
            Some((pxw, pxh))
        }
    }
    fn show(&mut self, _look: &dyn Fn(i32, i32) -> u32) -> bool {
        unsafe {
            let f = &mut *std::ptr::addr_of_mut!(FRONT);
            if f.ctx.is_null() { return false; }
            let t = self.since[0].elapsed();
            let s = std::time::Instant::now();
            msg0::<()>(f.ctx, sel("flushBuffer"));
            // it does not wait for the monitor, `window` has said so: for the card, then
            (t + s.elapsed()) * 4 >= self.since[0] - self.since[1]
        }
    }
    fn note(&mut self) -> Option<&'static str> {
        unsafe {
            let f = &mut *std::ptr::addr_of_mut!(FRONT);
            if f.note {
                f.note = false;
                Some("the picture of the graphics card goes straight into the window")
            } else { None }
        }
    }
}
/// The view the card draws into, and where it is: itself, the window it is in, the rectangle in points, the context that uses it
struct Front { view: Id, parent: Id, at: (f64, f64, f64, f64), ctx: Id, note: bool }
static mut FRONT: Front = Front { view: std::ptr::null_mut(), parent: std::ptr::null_mut(), at: (0.0, 0.0, 0.0, 0.0), ctx: std::ptr::null_mut(), note: false };

/// Somebody else draws again: the CPU picture is what is seen.
pub fn hide() {
    unsafe {
        let f = &mut *std::ptr::addr_of_mut!(FRONT);
        if !f.view.is_null() { msg1::<(), i8>(f.view, sel("setHidden:"), 1); }
    }
}

unsafe extern "C" fn front_opaque(_: Id, _: Sel) -> i8 { 1 }
// clicks and fingers go to the window it lies in
unsafe extern "C" fn front_hit(_: Id, _: Sel, _p: CGPoint) -> Id { std::ptr::null_mut() }
fn front_class() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let new = objc_allocateClassPair(cls(c"NSView"), c"TinyGLView".as_ptr(), 0);
        if new.is_null() { return; }
        class_addMethod(new, sel("isOpaque"), front_opaque as *const () as *const c_void, c"c@:".as_ptr());
        class_addMethod(new, sel("hitTest:"), front_hit as *const () as *const c_void, c"@@:{CGPoint=dd}".as_ptr());
        objc_registerClassPair(new);
    });
}
