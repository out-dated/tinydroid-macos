//! OpenGL ES on the graphics card of this computer. The macOS driver through CGL/NSOpenGL is not ported yet; the processor renderer in core/src/gl is the default.
//! This returns a clear error rather than pretending a context exists.
use tinydroid_core::gl::host::Driver;
pub fn open(_big: bool) -> Result<Box<dyn Driver>, String> { Err("OpenGL through the graphics card on macOS is not implemented yet; the processor renderer is used (--gl cpu)".into()) }
