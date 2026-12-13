use crate::renderer::FrameStats;
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};
use web_time::Instant;

/// Rolling frame times. `observe` is O(1) every frame; percentiles are only
/// computed when something asks for a `summary` (the F3 panel, twice a second).
pub struct FrameMeter {
    /// Frame times in ms, oldest first, covering at most `WINDOW_MS`.
    samples: VecDeque<f32>,
    window_sum: f64,
    sorted: Vec<f32>,
    since_refresh: f64,
    frames_since_refresh: u32,
    /// Frames per second over the last half-second refresh, like Beta's counter.
    pub fps: f64,
    /// The most recent frame time.
    pub last_ms: f64,
}

/// The rolling window percentiles cover, and its sample cap (enough for 1600 fps).
pub const WINDOW_MS: f64 = 10_000.;
const WINDOW_CAP: usize = 16_384;

/// Statistics over the rolling window, so they describe the last `window_s` seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameSummary {
    pub frames: usize,
    pub window_s: f64,
    pub avg_ms: f64,
    pub min_ms: f64,
    pub median_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    /// 1000 / the mean of the slowest 1% of frames (at least one frame).
    pub low_1_fps: f64,
}
impl FrameSummary {
    pub fn avg_fps(&self) -> f64 {
        if self.avg_ms > 0. {
            1000. / self.avg_ms
        } else {
            0.
        }
    }
}

impl Default for FrameMeter {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(1024),
            window_sum: 0.,
            sorted: Vec::new(),
            since_refresh: 0.,
            frames_since_refresh: 0,
            fps: 0.,
            last_ms: 0.,
        }
    }
}
impl FrameMeter {
    pub fn observe(&mut self, seconds: f64) {
        if !seconds.is_finite() || seconds <= 0. {
            return;
        }
        let ms = seconds * 1000.;
        self.last_ms = ms;
        self.samples.push_back(ms as f32);
        self.window_sum += ms;
        while self.samples.len() > WINDOW_CAP
            || (self.samples.len() > 1 && self.window_sum > WINDOW_MS)
        {
            self.window_sum -= f64::from(self.samples.pop_front().unwrap_or_default());
        }
        self.since_refresh += seconds;
        self.frames_since_refresh += 1;
        if self.since_refresh + 1e-9 >= 0.5 || self.fps == 0. {
            self.fps = f64::from(self.frames_since_refresh) / self.since_refresh;
            self.since_refresh = 0.;
            self.frames_since_refresh = 0;
        }
    }

    /// Sorts a copy of the window into a reused buffer.
    pub fn summary(&mut self) -> FrameSummary {
        if self.samples.is_empty() {
            return FrameSummary::default();
        }
        self.sorted.clear();
        self.sorted.extend(self.samples.iter().copied());
        self.sorted.sort_unstable_by(f32::total_cmp);
        let sorted = &self.sorted;
        let n = sorted.len();
        // Re-sum exactly so the running sum cannot drift over a long session.
        self.window_sum = sorted.iter().map(|&v| f64::from(v)).sum();
        let at = |q: usize| f64::from(sorted[(n * q).div_ceil(100).saturating_sub(1)]);
        let slowest = n.div_ceil(100);
        let slow_mean = sorted[n - slowest..]
            .iter()
            .map(|&v| f64::from(v))
            .sum::<f64>()
            / slowest as f64;
        FrameSummary {
            frames: n,
            window_s: self.window_sum / 1000.,
            avg_ms: self.window_sum / n as f64,
            min_ms: f64::from(sorted[0]),
            median_ms: f64::from(sorted[(n - 1) / 2]),
            p99_ms: at(99),
            max_ms: f64::from(sorted[n - 1]),
            low_1_fps: 1000. / slow_mean,
        }
    }
}

/// Main-thread CPU work attributed to one frame, in ms. A frame's time (from one
/// redraw to the next) covers the previous redraw's work, recorded in
/// `FrameStats`, plus the update that ran between the two redraws.
pub const PHASE_NAMES: [&str; PHASE_COUNT] = [
    "update",
    "chunks",
    "local world",
    "entities",
    "particles",
    "signs",
    "textures",
    "water sort",
    "culling",
    "sky",
    "ui",
    "minimap",
    "encode",
    "acquire",
    "present",
];
pub const PHASE_COUNT: usize = 15;
/// Phases where the main thread mostly waits on the GPU or the display.
pub const WAIT_PHASES: [usize; 2] = [13, 14];

pub fn phase_times(stats: &FrameStats, update_ms: f64) -> [f32; PHASE_COUNT] {
    let local = stats.local.stream_ms + stats.local.tick_ms + stats.local.light_ms;
    [
        (update_ms - stats.chunk_ms - local).max(0.),
        stats.chunk_ms,
        local,
        stats.entity_mesh_ms,
        stats.particles_ms,
        stats.sign_text_ms,
        stats.texture_animation_ms,
        stats.water_prepare_ms,
        stats.visibility_ms,
        stats.atmosphere_ms,
        stats.ui_ms,
        stats.minimap_ms,
        stats.encode_ms,
        stats.surface_acquire_ms,
        stats.present_ms,
    ]
    .map(|ms| ms as f32)
}

/// The local world's work in the last update, and cumulative chunk generation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocalTiming {
    pub stream_ms: f64,
    pub tick_ms: f64,
    pub ticks: u32,
    pub light_ms: f64,
    /// Chunks the generation worker made, and its total time.
    pub generated_worker: (u64, f64),
    /// Chunks generated on the game thread because the worker had not made them.
    pub generated_main: (u64, f64),
}

/// Heap allocation counters, only with the `alloc-stats` feature.
pub fn allocations() -> Option<(u64, u64)> {
    #[cfg(all(feature = "alloc-stats", not(target_os = "horizon")))]
    {
        use std::sync::atomic::Ordering::Relaxed;
        Some((
            counting::ALLOCS.load(Relaxed),
            counting::BYTES.load(Relaxed),
        ))
    }
    #[cfg(any(not(feature = "alloc-stats"), target_os = "horizon"))]
    {
        None
    }
}

#[cfg(all(feature = "alloc-stats", not(target_os = "horizon")))]
mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub static ALLOCS: AtomicU64 = AtomicU64::new(0);
    pub static BYTES: AtomicU64 = AtomicU64::new(0);
    struct Counting;
    // Forwards to the system allocator; the counters are relaxed atomics.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size() as u64, Relaxed);
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size() as u64, Relaxed);
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size as u64, Relaxed);
            unsafe { System.realloc(ptr, layout, size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }
    #[global_allocator]
    static GLOBAL: Counting = Counting;
}

struct FrameRow {
    frame: u64,
    elapsed_ms: f64,
    frame_ms: f64,
    redraw_ms: f64,
    update_ms: f64,
    stats: FrameStats,
    position: glam::Vec3,
    heap: Option<(u64, u64)>,
    dropped: u64,
}

struct CsvSink {
    writer: BufWriter<File>,
    refreshed: Instant,
    rss_bytes: Option<u64>,
}

pub struct FrameLog {
    started: Instant,
    frame: u64,
    dropped: u64,
    #[cfg(any(target_os = "horizon", all(test, not(target_arch = "wasm32"))))]
    sender: Option<std::sync::mpsc::SyncSender<FrameRow>>,
    #[cfg(any(target_os = "horizon", all(test, not(target_arch = "wasm32"))))]
    worker: Option<std::thread::JoinHandle<std::io::Result<()>>>,
    #[cfg(not(any(target_os = "horizon", all(test, not(target_arch = "wasm32")))))]
    sink: CsvSink,
}

// Sample the kernel's resident-set counter, not virtual address space. Other
// platforms explicitly leave this CSV cell empty; chunk payload is portable.
fn resident_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let kib = status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?;
        kib.checked_mul(1024)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}
impl CsvSink {
    fn create(path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = BufWriter::with_capacity(64 * 1024, File::create(path)?);
        writeln!(
            writer,
            "frame,elapsed_ms,frame_ms,redraw_wall_ms,update_cpu_ms,water_prepare_ms,visible_chunks,total_chunks,water_index_bytes,x,y,z,entity_mesh_ms,entities,visible_entities,entity_mesh_bytes,chunk_pending,chunk_running,chunk_latency_ms,chunk_mesh_ms,chunk_accepted,chunk_discarded,chunk_payload_bytes,rss_bytes,sign_text_ms,sign_text_upload_bytes,texture_animation_ms,ui_ms,ui_upload_bytes,minimap_ms,atmosphere_ms,surface_acquire_ms,cloud_mesh_upload_bytes,chunk_ms,chunk_uploads,particles_ms,visibility_ms,encode_ms,present_ms,terrain_draws,terrain_triangles,water_triangles,local_tick_ms,local_ticks,local_stream_ms,local_light_ms,scene_encode_ms,queue_submit_ms,cull_nodes,cull_branches,cull_skipped_sections,greedy_faces,greedy_quads,nx_rust_heap_bytes,nx_rust_heap_peak_bytes,frame_log_dropped"
        )?;
        writer.flush()?; // Detect startup/path failures before spawning the worker.
        Ok(Self {
            writer,
            refreshed: Instant::now(),
            rss_bytes: resident_bytes(),
        })
    }
    fn flush_due(&mut self) -> std::io::Result<()> {
        if self.refreshed.elapsed().as_secs_f64() >= 1. {
            self.writer.flush()?;
            self.rss_bytes = resident_bytes();
            self.refreshed = Instant::now();
        }
        Ok(())
    }
    fn write_row(&mut self, row: FrameRow) -> std::io::Result<()> {
        let FrameRow { frame, elapsed_ms, frame_ms, redraw_ms, update_ms,
            stats, position, heap, dropped } = row;
        self.flush_due()?;
        writeln!(
            self.writer,
            "{},{:.3},{frame_ms:.3},{redraw_ms:.3},{update_ms:.3},{:.3},{},{},{},{:.3},{:.3},{:.3},{:.3},{},{},{},{},{},{:.3},{:.3},{},{},{},{},{:.3},{},{:.3},{:.3},{},{:.3},{:.3},{:.3},{},{:.3},{},{:.3},{:.3},{:.3},{:.3},{},{},{},{:.3},{},{:.3},{:.3},{:.3},{:.3},{},{},{},{},{},{},{},{}",
            frame,
            elapsed_ms,
            stats.water_prepare_ms,
            stats.visible_chunks,
            stats.total_chunks,
            stats.water_index_bytes,
            position.x,
            position.y,
            position.z,
            stats.entity_mesh_ms,
            stats.entities,
            stats.visible_entities,
            stats.entity_mesh_bytes,
            stats.stream.pending,
            stats.stream.running,
            stats.stream.latency_ms,
            stats.stream.mesh_ms,
            stats.stream.accepted,
            stats.stream.discarded,
            stats.chunk_payload_bytes,
            self.rss_bytes.map_or_else(String::new, |n| n.to_string()),
            stats.sign_text_ms,
            stats.sign_text_upload_bytes,
            stats.texture_animation_ms,
            stats.ui_ms,
            stats.ui_upload_bytes,
            stats.minimap_ms,
            stats.atmosphere_ms,
            stats.surface_acquire_ms,
            stats.cloud_mesh_upload_bytes,
            stats.chunk_ms,
            stats.chunk_uploads,
            stats.particles_ms,
            stats.visibility_ms,
            stats.encode_ms,
            stats.present_ms,
            stats.terrain_draws,
            stats.terrain_triangles,
            stats.water_triangles,
            stats.local.tick_ms,
            stats.local.ticks,
            stats.local.stream_ms,
            stats.local.light_ms,
            stats.scene_encode_ms,
            stats.queue_submit_ms,
            stats.culling.nodes,
            stats.culling.branches_culled,
            stats.culling.sections_skipped,
            stats.stream.greedy.faces,
            stats.stream.greedy.quads,
            heap.map_or_else(String::new, |v| v.0.to_string()),
            heap.map_or_else(String::new, |v| v.1.to_string()),
            dropped,
        )
    }
}

impl FrameLog {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let sink = CsvSink::create(path)?;
        #[cfg(any(target_os = "horizon", all(test, not(target_arch = "wasm32"))))]
        {
            // Fixed capacity: no unbounded growth during a slow SD-card write.
            let (sender, receiver) = std::sync::mpsc::sync_channel(256);
            let worker = std::thread::Builder::new()
                .name("nx-frame-log".into())
                .stack_size(512 * 1024)
                .spawn(move || csv_worker(sink, receiver))?;
            Ok(Self { started: Instant::now(), frame: 0, dropped: 0,
                sender: Some(sender), worker: Some(worker) })
        }
        #[cfg(not(any(target_os = "horizon", all(test, not(target_arch = "wasm32")))))]
        {
            Ok(Self { started: Instant::now(), frame: 0, dropped: 0, sink })
        }
    }
    pub fn record(&mut self, frame_ms: f64, redraw_ms: f64, update_ms: f64,
        stats: FrameStats, position: glam::Vec3) -> std::io::Result<()> {
        self.frame += 1;
        #[cfg(target_os = "horizon")]
        let heap = Some(crate::nx_heap::sample());
        #[cfg(not(target_os = "horizon"))]
        let heap = None;
        let row = FrameRow { frame: self.frame,
            elapsed_ms: self.started.elapsed().as_secs_f64() * 1000.,
            frame_ms, redraw_ms, update_ms, stats, position, heap,
            dropped: self.dropped };
        #[cfg(any(target_os = "horizon", all(test, not(target_arch = "wasm32"))))]
        {
            use std::sync::mpsc::TrySendError;
            match self.sender.as_ref().expect("live frame log").try_send(row) {
                Ok(()) => Ok(()),
                Err(TrySendError::Full(_)) => {
                    self.dropped = self.dropped.saturating_add(1);
                    Ok(()) // Never wait for the storage worker during gameplay.
                }
                Err(TrySendError::Disconnected(_)) => Err(std::io::Error::other(
                    "Frame log worker stopped")),
            }
        }
        #[cfg(not(any(target_os = "horizon", all(test, not(target_arch = "wasm32")))))]
        { self.sink.write_row(row) }
    }
}

#[cfg(any(target_os = "horizon", all(test, not(target_arch = "wasm32"))))]
fn csv_worker(mut sink: CsvSink, receiver: std::sync::mpsc::Receiver<FrameRow>) -> std::io::Result<()> {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;
    loop {
        match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(row) => sink.write_row(row)?,
            Err(RecvTimeoutError::Timeout) => sink.flush_due()?,
            Err(RecvTimeoutError::Disconnected) => return sink.writer.flush(),
        }
    }
}

#[cfg(any(target_os = "horizon", all(test, not(target_arch = "wasm32"))))]
impl Drop for FrameLog {
    fn drop(&mut self) {
        // Disconnect first, then drain the accepted rows and flush on clean exit.
        drop(self.sender.take());
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(err)) => eprintln!("[NX LOG] writer failed: {err}"),
                Err(_) => eprintln!("[NX LOG] writer panicked"),
            }
        }
        if self.dropped != 0 {
            eprintln!("[NX LOG] dropped {} frame samples", self.dropped);
        }
    }
}

#[cfg(test)]
mod tests;
