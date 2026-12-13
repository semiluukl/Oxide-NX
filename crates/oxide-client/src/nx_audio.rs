//! Rodio mixer and sinks remain unchanged; libnx drives the output device.
use rodio::mixer::{self, Mixer};
use std::{io, sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc}, thread};
const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const SAMPLES: usize = 2048; // 1024 stereo frames (21.33 ms)
unsafe extern "C" {
    fn oxide_audio_open() -> u32;
    fn oxide_audio_write(pcm: *const i16) -> u32;
    fn oxide_audio_close();
}
fn status(code: u32) -> io::Result<()> {
    if code == 0 { Ok(()) } else { Err(io::Error::other(format!("libnx audout: 0x{code:08x}"))) }
}
// Oxide-NX audio resume recovery: an event-loop notification, never an audout call.
static RESUME_AUDIO: AtomicBool = AtomicBool::new(false);
pub(crate) fn request_resume() {
    RESUME_AUDIO.store(true, Ordering::Release);
}
pub struct OutputConfig;
impl OutputConfig {
    pub fn channel_count(&self) -> u16 { CHANNELS }
    pub fn sample_rate(&self) -> u32 { RATE }
}
pub struct OutputStream {
    mixer: Mixer,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    log_drop: bool,
    config: OutputConfig,
}
impl OutputStream {
    pub fn mixer(&self) -> &Mixer { &self.mixer }
    pub fn config(&self) -> &OutputConfig { &self.config }
    pub fn log_on_drop(&mut self, value: bool) { self.log_drop = value; }
}
impl Drop for OutputStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
        if self.log_drop { eprintln!("Oxide-NX: audio output closed"); }
    }
}
pub struct OutputStreamBuilder;
impl OutputStreamBuilder {
    pub fn open_default_stream() -> io::Result<OutputStream> {
        let (mixer, mut source) = mixer::mixer(CHANNELS, RATE);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("oxide-audio".into()).stack_size(512 * 1024).spawn(move || {
            let opened = status(unsafe { oxide_audio_open() });
            let ok = opened.is_ok();
            if ready_tx.send(opened).is_err() { if ok { unsafe { oxide_audio_close() }; } return; }
            if !ok { return; }
            // Oxide-NX audio resume recovery
            // Keep the mixer/source alive across native device failures. Only this
            // worker owns the audout session and the native PCM buffers.
            let mut pcm = [0i16; SAMPLES];
            let mut device_open = true;
            let mut recovering = false;
            let mut failures = 0u32;
            let mut last_progress = std::time::Instant::now();
            while !stopping.load(Ordering::Acquire) {
                let requested = RESUME_AUDIO.swap(false, Ordering::AcqRel);
                // The time-gap fallback also covers platforms which do not
                // deliver a focus event after HOME or sleep.
                if device_open && (requested || last_progress.elapsed() >= std::time::Duration::from_secs(1)) {
                    eprintln!("[NX AUDIO] reopening output after focus return or long pause");
                    unsafe { oxide_audio_close() };
                    device_open = false;
                    recovering = true;
                }
                if !device_open {
                    match status(unsafe { oxide_audio_open() }) {
                        Ok(()) => {
                            device_open = true;
                            last_progress = std::time::Instant::now();
                        }
                        Err(e) => {
                            failures = failures.saturating_add(1);
                            if failures == 1 || failures % 20 == 0 {
                                eprintln!("[NX AUDIO] reopen failed (attempt {failures}): {e}");
                            }
                            thread::sleep(std::time::Duration::from_millis(250));
                            continue;
                        }
                    }
                }
                if stopping.load(Ordering::Acquire) { break; }
                for sample in &mut pcm {
                    let value = source.next().unwrap_or(0.0);
                    *sample = (value.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
                match status(unsafe { oxide_audio_write(pcm.as_ptr()) }) {
                    Ok(()) => {
                        // Preserve the timestamp across a long successful write
                        // so the next iteration can refresh a suspended session.
                        if last_progress.elapsed() < std::time::Duration::from_secs(1) {
                            last_progress = std::time::Instant::now();
                        }
                        if recovering {
                            eprintln!("[NX AUDIO] output recovered; PCM submitted");
                            recovering = false;
                        }
                        failures = 0;
                    }
                    Err(e) => {
                        failures = failures.saturating_add(1);
                        if failures == 1 || failures % 20 == 0 {
                            eprintln!("[NX AUDIO] write failed (attempt {failures}): {e}; retrying");
                        }
                        unsafe { oxide_audio_close() };
                        device_open = false;
                        recovering = true;
                        // Do not spin or consume the mixer while audout is down.
                        thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
            }
            if device_open { unsafe { oxide_audio_close() }; }
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(OutputStream { mixer, stop, worker: Some(worker), log_drop: true, config: OutputConfig }),
            Ok(Err(e)) => { let _ = worker.join(); Err(e) },
            Err(e) => { let _ = worker.join(); Err(io::Error::other(e)) },
        }
    }
}
