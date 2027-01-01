//! The speaker for the native macOS window: CoreAudio's default output unit, 48 kHz stereo 16-bit.
//! It is opened with the first sound and goes after five seconds of silence.
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type OSStatus = i32;
#[repr(C)]
struct AudioComponentDescription { component_type: u32, component_sub_type: u32, component_manufacturer: u32, component_flags: u32, component_flags_mask: u32 }
#[repr(C)]
struct AudioStreamBasicDescription { sample_rate: f64, format_id: u32, format_flags: u32, bytes_per_packet: u32, frames_per_packet: u32, bytes_per_frame: u32, channels_per_frame: u32, bits_per_channel: u32, reserved: u32 }
#[repr(C)]
struct AudioBuffer { number_channels: u32, data_byte_size: u32, data: *mut c_void }
#[repr(C)]
struct AudioBufferList { number_buffers: u32, buffers: [AudioBuffer; 1] }
#[repr(C)]
struct AURenderCallbackStruct { input_proc: extern "C" fn(*mut c_void, *mut u32, *const c_void, u32, u32, *mut AudioBufferList) -> OSStatus, ref_con: *mut c_void }

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioComponentFindNext(in_component: *mut c_void, desc: *const AudioComponentDescription) -> *mut c_void;
    fn AudioComponentInstanceNew(comp: *mut c_void, out: *mut *mut c_void) -> OSStatus;
    fn AudioComponentInstanceDispose(unit: *mut c_void) -> OSStatus;
    fn AudioUnitSetProperty(unit: *mut c_void, id: u32, scope: u32, element: u32, data: *const c_void, size: u32) -> OSStatus;
    fn AudioUnitInitialize(unit: *mut c_void) -> OSStatus;
    fn AudioUnitUninitialize(unit: *mut c_void) -> OSStatus;
    fn AudioOutputUnitStart(unit: *mut c_void) -> OSStatus;
    fn AudioOutputUnitStop(unit: *mut c_void) -> OSStatus;
}

const TYPE_OUTPUT: u32 = 0x61756f20; // 'auou'
const SUB_DEFAULT_OUTPUT: u32 = 0x64656620; // 'def '
const MANUFACTURER_APPLE: u32 = 0x6170706c; // 'appl'
const PROP_SET_RENDER_CALLBACK: u32 = 23;
const PROP_STREAM_FORMAT: u32 = 8;
const SCOPE_INPUT: u32 = 1;
const FORMAT_LINEAR_PCM: u32 = 0x6c70636d; // 'lpcm'
const FLAG_SIGNED_INT: u32 = 4;
const FLAG_PACKED: u32 = 8;

type Queue = Arc<Mutex<VecDeque<i16>>>;

extern "C" fn render(ref_con: *mut c_void, _flags: *mut u32, _ts: *const c_void, _bus: u32, frames: u32, data: *mut AudioBufferList) -> OSStatus {
    unsafe {
        let q = &*(ref_con as *const Mutex<VecDeque<i16>>);
        let list = &mut *data;
        if list.number_buffers < 1 { return 0; }
        let buf = &mut list.buffers[0];
        let n = (frames as usize * 2).min(buf.data_byte_size as usize / 2);
        let out = std::slice::from_raw_parts_mut(buf.data as *mut i16, n);
        let mut q = match q.lock() { Ok(q) => q, Err(_) => { out.fill(0); return 0; } };
        let have = q.len().min(n);
        for v in out.iter_mut().take(have) { *v = q.pop_front().unwrap_or(0); }
        for v in out.iter_mut().skip(have) { *v = 0; }
        0
    }
}

#[derive(Default)]
pub struct Speaker { unit: usize, q: Option<Queue>, last: Option<Instant>, again: Option<Instant> }

impl Speaker {
    fn start(&mut self) -> bool {
        unsafe {
            let desc = AudioComponentDescription { component_type: TYPE_OUTPUT, component_sub_type: SUB_DEFAULT_OUTPUT, component_manufacturer: MANUFACTURER_APPLE, component_flags: 0, component_flags_mask: 0 };
            let comp = AudioComponentFindNext(std::ptr::null_mut(), &desc);
            if comp.is_null() { return false; }
            let mut unit: *mut c_void = std::ptr::null_mut();
            if AudioComponentInstanceNew(comp, &mut unit) != 0 || unit.is_null() { return false; }
            let asbd = AudioStreamBasicDescription {
                sample_rate: 48_000.0, format_id: FORMAT_LINEAR_PCM, format_flags: FLAG_SIGNED_INT | FLAG_PACKED,
                bytes_per_packet: 4, frames_per_packet: 1, bytes_per_frame: 4, channels_per_frame: 2, bits_per_channel: 16, reserved: 0,
            };
            if AudioUnitSetProperty(unit, PROP_STREAM_FORMAT, SCOPE_INPUT, 0, &asbd as *const _ as *const c_void, std::mem::size_of::<AudioStreamBasicDescription>() as u32) != 0 { AudioComponentInstanceDispose(unit); return false; }
            let q: Queue = Arc::new(Mutex::new(VecDeque::new()));
            let cb = AURenderCallbackStruct { input_proc: render, ref_con: Arc::as_ptr(&q) as *mut c_void };
            if AudioUnitSetProperty(unit, PROP_SET_RENDER_CALLBACK, SCOPE_INPUT, 0, &cb as *const _ as *const c_void, std::mem::size_of::<AURenderCallbackStruct>() as u32) != 0 { AudioComponentInstanceDispose(unit); return false; }
            if AudioUnitInitialize(unit) != 0 { AudioComponentInstanceDispose(unit); return false; }
            if AudioOutputUnitStart(unit) != 0 { AudioUnitUninitialize(unit); AudioComponentInstanceDispose(unit); return false; }
            self.q = Some(q);
            self.unit = unit as usize;
            true
        }
    }
    pub fn play(&mut self, pcm: &[i16]) {
        let now = Instant::now();
        if self.unit == 0 {
            if pcm.iter().all(|v| *v == 0) || self.again.is_some_and(|a| now < a) { return; }
            if !self.start() { self.again = Some(now + Duration::from_secs(5)); return; }
        }
        if pcm.iter().any(|v| *v != 0) { self.last = Some(now); }
        if let Some(q) = &self.q {
            if let Ok(mut q) = q.lock() {
                const MOST: usize = 48_000 * 2 / 2; // 0.5 s
                if q.len() < MOST { q.extend(pcm.iter().copied()); }
            }
        }
    }
    pub fn go_on(&mut self) {
        if self.unit != 0 && self.last.is_some_and(|l| l.elapsed() > Duration::from_secs(5)) { self.close(); }
    }
    pub fn waits(&self) -> bool { self.unit != 0 }
    pub fn close(&mut self) {
        if self.unit != 0 {
            unsafe {
                let u = self.unit as *mut c_void;
                AudioOutputUnitStop(u);
                AudioUnitUninitialize(u);
                AudioComponentInstanceDispose(u);
            }
        }
        self.unit = 0;
        self.q = None;
    }
}
