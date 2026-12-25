//! macOS microphone input. AudioQueue invokes the callback on its own thread.
//! No locks, network writes, file I/O, or UI operations in the callback.
use objc2::{class, msg_send, runtime::Bool};
use objc2_foundation::NSString;
use std::{
    ffi::c_void,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::sync::mpsc::Sender;

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Unrequested,
    Denied,
    Allowed,
}
pub fn access() -> Access {
    let state: isize = unsafe {
        msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio]
    };
    match state {
        0 => Access::Unrequested,
        3 => Access::Allowed,
        _ => Access::Denied,
    }
}
pub fn request() {
    // AVFoundation copies the completion block. The main run loop refreshes
    // permission status on its next health check, regardless of the answer.
    let done = block2::RcBlock::new(|_: Bool| {});
    unsafe {
        let _: () = msg_send![class!(AVCaptureDevice), requestAccessForMediaType: AVMediaTypeAudio, completionHandler: &*done];
    }
}

type Ptr = *mut c_void;
#[repr(C)]
struct Format {
    rate: f64,
    format: u32,
    flags: u32,
    packet_bytes: u32,
    packet_frames: u32,
    frame_bytes: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}
#[repr(C)]
struct Buffer {
    capacity: u32,
    data: *const u8,
    size: u32,
    user: Ptr,
    description_capacity: u32,
    descriptions: Ptr,
    description_count: u32,
}
type Callback = extern "C" fn(Ptr, Ptr, *mut Buffer, Ptr, u32, Ptr);
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewInput(
        format: *const Format,
        callback: Callback,
        context: Ptr,
        run_loop: Ptr,
        mode: Ptr,
        flags: u32,
        out: *mut Ptr,
    ) -> i32;
    fn AudioQueueAllocateBuffer(queue: Ptr, size: u32, out: *mut *mut Buffer) -> i32;
    fn AudioQueueEnqueueBuffer(
        queue: Ptr,
        buffer: *mut Buffer,
        count: u32,
        descriptions: Ptr,
    ) -> i32;
    fn AudioQueueStart(queue: Ptr, time: Ptr) -> i32;
    fn AudioQueueStop(queue: Ptr, immediate: u8) -> i32;
    fn AudioQueueDispose(queue: Ptr, immediate: u8) -> i32;
}

const BUFFER_BYTES: u32 = 3200;

/// One recording owns one meter. The UI gets four loudness values from the
/// latest buffer, never PCM or a history. No dispatches from the audio thread.
#[derive(Default)]
pub(super) struct Progress {
    pub started: OnceLock<Instant>,
    meter: AtomicU64,
}

impl Progress {
    fn update(&self, pcm: &[u8]) {
        let Some(start) = self.started.get() else {
            return;
        };
        let levels = u32::from_le_bytes(loudness(pcm));
        let ms = start.elapsed().as_millis() as u64;
        self.meter
            .store((ms << 32) | u64::from(levels), Ordering::Relaxed);
    }
    pub fn levels(&self) -> [u8; 4] {
        let frame = self.meter.load(Ordering::Relaxed);
        if self
            .started
            .get()
            .is_some_and(|t| t.elapsed().as_millis() as u64 <= (frame >> 32) + 240)
        {
            (frame as u32).to_le_bytes()
        } else {
            [0; 4]
        }
    }
}

fn loudness(pcm: &[u8]) -> [u8; 4] {
    // 16-bit mono. Map each quarter to a perceptual scale, suppressing
    // the noise floor and saturating at about -12 dBFS.
    let (samples, _) = pcm.as_chunks::<2>();
    std::array::from_fn(|i| {
        let group = &samples[samples.len() * i / 4..samples.len() * (i + 1) / 4];
        let power = group
            .iter()
            .map(|&sample| {
                let x = i64::from(i16::from_le_bytes(sample));
                (x * x) as u64
            })
            .sum::<u64>();
        if power == 0 {
            return 0;
        }
        let mean = power as f64 / group.len() as f64;
        ((mean.log10() - 4.0) * (255.0 / 3.83)).clamp(0., 255.) as u8
    })
}

struct Sink {
    pcm: Sender<Vec<u8>>,
    progress: Arc<Progress>,
    closed: AtomicBool,
    fault: AtomicBool,
    packets: AtomicUsize,
}

extern "C" fn received(user: Ptr, queue: Ptr, raw: *mut Buffer, _: Ptr, _: u32, _: Ptr) {
    // The queue owns the buffer until we enqueue it again. The shared sink
    // remains at a stable address until synchronous disposal has finished.
    unsafe {
        let sink = &*user.cast::<Sink>();
        if sink.closed.load(Ordering::Acquire) {
            return;
        }
        let buf = &*raw;
        if buf.size > 0 {
            if buf.size > buf.capacity || buf.size > BUFFER_BYTES || buf.data.is_null() {
                sink.fault.store(true, Ordering::Release);
                return;
            }
            sink.packets.fetch_add(1, Ordering::Relaxed);
            let chunk = std::slice::from_raw_parts(buf.data, buf.size as usize);
            if sink.pcm.try_send(chunk.to_vec()).is_err() {
                sink.fault.store(true, Ordering::Release);
                return;
            }
            sink.progress.update(chunk);
        }
        if !sink.closed.load(Ordering::Acquire)
            && AudioQueueEnqueueBuffer(queue, raw, 0, null_mut()) != 0
        {
            sink.fault.store(true, Ordering::Release);
        }
    }
}

pub struct Recorder {
    queue: Ptr,
    sink: Arc<Sink>,
}
impl Recorder {
    pub(super) fn start(
        pcm: Sender<Vec<u8>>,
        progress: Arc<Progress>,
    ) -> Result<Self, &'static str> {
        let format = Format {
            rate: 16000.,
            format: u32::from_be_bytes(*b"lpcm"),
            flags: 4 | 8,
            packet_bytes: 2,
            packet_frames: 1,
            frame_bytes: 2,
            channels: 1,
            bits: 16,
            reserved: 0,
        };
        let sink = Arc::new(Sink {
            pcm,
            progress,
            closed: AtomicBool::new(false),
            fault: AtomicBool::new(false),
            packets: AtomicUsize::new(0),
        });
        let mut queue = null_mut();
        unsafe {
            if AudioQueueNewInput(
                &format,
                received,
                Arc::as_ptr(&sink).cast_mut().cast(),
                null_mut(),
                null_mut(),
                0,
                &mut queue,
            ) != 0
                || queue.is_null()
            {
                return Err("无法打开默认麦克风，请检查输入设备");
            }
            let recorder = Self { queue, sink };
            for _ in 0..4 {
                let mut buf = null_mut();
                if AudioQueueAllocateBuffer(queue, BUFFER_BYTES, &mut buf) != 0
                    || buf.is_null()
                    || AudioQueueEnqueueBuffer(queue, buf, 0, null_mut()) != 0
                {
                    return Err("无法准备录音缓冲区");
                }
            }
            if AudioQueueStart(queue, null_mut()) != 0 {
                return Err("录音启动失败，请检查麦克风授权");
            }
            Ok(recorder)
        }
    }
    pub fn count(&self) -> usize {
        self.sink.packets.load(Ordering::Relaxed)
    }
    pub fn failed(&self) -> bool {
        self.sink.fault.load(Ordering::Acquire)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.sink.closed.store(true, Ordering::Release);
        unsafe {
            AudioQueueStop(self.queue, 1);
            if AudioQueueDispose(self.queue, 1) != 0 {
                // An OS disposal failure cannot prove that callbacks have stopped.
                // Leave the closed sink alive in that case, never a dangling pointer.
                std::mem::forget(self.sink.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_follows_pcm_and_handles_silence_and_partial_buffers() {
        assert_eq!(loudness(&[]), [0; 4]);
        assert_eq!(loudness(&[0; 3200]), [0; 4]);
        assert_eq!(loudness(&[1, 0, 1]), [0; 4]);
        assert_eq!(loudness(&[0, 0x80, 0xff]), [0, 0, 0, 255]);
        let pcm: Vec<_> = [0_i16, 300, -2000, i16::MIN]
            .into_iter()
            .flat_map(|sample| sample.to_le_bytes().repeat(400))
            .collect();
        let [a, b, c, d] = loudness(&pcm);
        assert!(a == 0 && a < b && b < c && c < d && d == 255);
    }
}
