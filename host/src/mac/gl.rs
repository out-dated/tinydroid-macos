//! OpenGL on the graphics card of a Mac through CGL (OpenGL.framework): offscreen contexts, OpenGL 4.1 core.
//! The core's gl/host.rs batches and fetches frames as with any other desktop OpenGL driver.
use tinydroid_core::gl::host::Driver;
use std::ffi::{c_char, c_void, CStr};

type Pix = *mut c_void;
type Ctx = *mut c_void;

#[link(name = "OpenGL", kind = "framework")]
extern "C" {
    fn CGLChoosePixelFormat(attribs: *const i32, pix: *mut Pix, npix: *mut i32) -> i32;
    fn CGLDestroyPixelFormat(pix: Pix) -> i32;
    fn CGLCreateContext(pix: Pix, share: Ctx, ctx: *mut Ctx) -> i32;
    fn CGLDestroyContext(ctx: Ctx) -> i32;
    fn CGLSetCurrentContext(ctx: Ctx) -> i32;
}
extern "C" {
    fn dlopen(n: *const c_char, f: i32) -> *mut c_void;
    fn dlsym(h: *mut c_void, n: *const c_char) -> *mut c_void;
}

pub struct Cgl { pix: Pix, lib: *mut c_void }
/// macOS OpenGL 4.1 core lacks glInvalidateFramebuffer (OpenGL 4.3 / ES 3.0). It is a hint that a framebuffer's
/// contents may be discarded; doing nothing keeps the contents and is valid.
unsafe extern "C" fn invalidate_noop(_target: u32, _num: i32, _attachments: *const u32) {}
/// `big`: unused, macOS has no OpenGL ES here; the core always gets desktop OpenGL from this driver.
pub fn open(_big: bool) -> Result<Box<dyn Driver>, String> {
    unsafe {
        // OpenGL 4.1 core, 24-bit colour, 8-bit alpha, 24-bit depth, 8-bit stencil, accelerated
        let want: [i32; 12] = [99, 0x4100, 8, 24, 11, 8, 12, 24, 13, 8, 73, 0];
        let any: [i32; 10] = [99, 0x4100, 8, 24, 11, 8, 12, 24, 13, 8];
        let mut pix: Pix = std::ptr::null_mut();
        let mut n = 0i32;
        let mut r = CGLChoosePixelFormat(want.as_ptr(), &mut pix, &mut n);
        if r != 0 || pix.is_null() || n < 1 {
            pix = std::ptr::null_mut();
            r = CGLChoosePixelFormat(any.as_ptr(), &mut pix, &mut n);
        }
        if r != 0 || pix.is_null() || n < 1 { return Err("no OpenGL pixel format on this Mac".into()); }
        let lib = dlopen(c"/System/Library/Frameworks/OpenGL.framework/OpenGL".as_ptr(), 1 | 8);
        if lib.is_null() { CGLDestroyPixelFormat(pix); return Err("OpenGL.framework can't be loaded".into()); }
        Ok(Box::new(Cgl { pix, lib }))
    }
}
impl Driver for Cgl {
    fn create(&mut self, share: u64) -> u64 {
        let mut c: Ctx = std::ptr::null_mut();
        unsafe { if CGLCreateContext(self.pix, share as Ctx, &mut c) != 0 { 0 } else { c as u64 } }
    }
    fn destroy(&mut self, c: u64) { if c != 0 { unsafe { CGLDestroyContext(c as Ctx); } } }
    fn current(&mut self, c: u64) -> bool {
        unsafe { CGLSetCurrentContext(if c == 0 { std::ptr::null_mut() } else { c as Ctx }) == 0 }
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
    fn window(&mut self, _c: u64) -> Option<(i32, i32)> { None }
}
