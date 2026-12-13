//! Outbound state and the writer thread (port of the Java `OutboundScheduler`).
//!
//! The writer is the only thread that writes to the socket. It encodes frames into a 64 KiB batch
//! under the scheduler lock and writes the batch after releasing it. Batches are filled in strict
//! priority order: control frames (FIFO), coalesced WINDOW_UPDATEs, then DATA by deficit round
//! robin (`weight * quantum` bytes per turn). Only streams that can make progress sit in the ready
//! queue. Each stream may always buffer a private reserve of `min(streamSendBuffer, quantum)`
//! even when the shared pool is full, so a stream with credit can never be starved by
//! flow-blocked streams.

use std::{
    collections::VecDeque,
    io::Write,
    net::TcpStream,
    sync::{Arc, Condvar, Mutex, MutexGuard, atomic::Ordering},
};

use crate::{
    codec::{self, HEADER_SIZE, MAX_SEND_WINDOW, MIN_FRAME_PAYLOAD},
    config::MultiplexerConfig,
    error::{Error, ErrorCode, Result},
    lock,
    mux::Inner,
    stream::{OUTPUT_DONE, Outbound, StreamCore},
};

pub(crate) const BATCH_SIZE: usize = 64 * 1024;
/// Do not cut DATA frames smaller than this to fill a nearly full batch.
const MIN_DATA_CHUNK: usize = 512;

struct Control {
    frame: Vec<u8>,
    hello: bool,
}

pub(crate) struct SchedState {
    control_queue: VecDeque<Control>,
    ready_queue: VecDeque<Arc<StreamCore>>,
    credit_queue: VecDeque<Arc<StreamCore>>,
    /// Streams whose writers wait for the connection-wide limit to fall.
    connection_waiters: VecDeque<Arc<StreamCore>>,
    peer_max_frame_payload: u32,
    hello_frame: Option<Vec<u8>>,
    total_buffered: u64,
    flush_waiters: u32,
    sealed_batch_seq: u64,
    written_batch_seq: u64,
    writer_waiting: bool,
    pub terminating: bool,
    failure: Option<Error>,
}

pub(crate) struct Scheduler {
    state: Mutex<SchedState>,
    work_available: Condvar,
    flushed: Condvar,
    stream_send_buffer: u64,
    connection_send_buffer: u64,
    stream_reserve: u64,
    quantum: u32,
    peer_induced_control_limit: usize,
}

impl Scheduler {
    pub fn new(config: &MultiplexerConfig) -> Self {
        Self {
            state: Mutex::new(SchedState {
                control_queue: VecDeque::new(),
                ready_queue: VecDeque::new(),
                credit_queue: VecDeque::new(),
                connection_waiters: VecDeque::new(),
                peer_max_frame_payload: MIN_FRAME_PAYLOAD,
                hello_frame: None,
                total_buffered: 0,
                flush_waiters: 0,
                sealed_batch_seq: 0,
                written_batch_seq: 0,
                writer_waiting: false,
                terminating: false,
                failure: None,
            }),
            work_available: Condvar::new(),
            flushed: Condvar::new(),
            stream_send_buffer: config.stream_send_buffer().into(),
            connection_send_buffer: config.connection_send_buffer(),
            stream_reserve: config
                .stream_send_buffer()
                .min(config.scheduling_quantum())
                .into(),
            quantum: config.scheduling_quantum(),
            // Locally generated control frames are bounded by the stream population; frames the
            // peer can induce (PING acks, refusals, error resets) are capped against floods.
            peer_induced_control_limit: 1024 + 4 * config.max_concurrent_streams() as usize,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, SchedState> {
        lock(&self.state)
    }

    // ============================================================ setup

    pub fn enqueue_hello(&self, frame: Vec<u8>) {
        let mut st = self.lock();
        st.hello_frame = Some(frame.clone());
        st.control_queue.push_front(Control { frame, hello: true });
        self.wake_writer(&st);
    }

    pub fn on_handshake(&self, peer_max_frame_payload: u32) {
        self.lock().peer_max_frame_payload = peer_max_frame_payload;
    }

    // ============================================================ control frames

    /// Enqueues a locally generated control frame; `false` if the connection is terminating.
    pub fn enqueue_control(&self, frame: Vec<u8>) -> bool {
        let mut st = self.lock();
        self.enqueue_control_locked(&mut st, frame)
    }

    pub fn enqueue_control_locked(&self, st: &mut SchedState, frame: Vec<u8>) -> bool {
        if st.terminating {
            return false;
        }
        st.control_queue.push_back(Control {
            frame,
            hello: false,
        });
        self.wake_writer(st);
        true
    }

    /// Enqueues a control frame produced in response to the peer; `false` if the peer has induced
    /// more pending control frames than allowed (the connection must then fail).
    pub fn enqueue_peer_induced_control(&self, frame: Vec<u8>) -> bool {
        let mut st = self.lock();
        if st.terminating {
            return true;
        }
        if st.control_queue.len() >= self.peer_induced_control_limit {
            return false;
        }
        st.control_queue.push_back(Control {
            frame,
            hello: false,
        });
        self.wake_writer(&st);
        true
    }

    pub fn enqueue_stop_sending(&self, s: &StreamCore) {
        let mut st = self.lock();
        let has_error = lock(&s.out).error.is_some();
        if !has_error {
            self.enqueue_control_locked(&mut st, codec::stop_sending(s.id, ErrorCode::NoError));
        }
    }

    pub fn queue_credit(&self, s: &Arc<StreamCore>, credit: u64) {
        let mut st = self.lock();
        if st.terminating {
            return;
        }
        let mut o = lock(&s.out);
        if o.error.is_some() {
            return;
        }
        o.pending_credit += credit;
        if !o.in_credit_queue {
            o.in_credit_queue = true;
            st.credit_queue.push_back(s.clone());
            self.wake_writer(&st);
        }
    }

    // ============================================================ application operations

    /// Copies all of `data` into the stream's send buffer, blocking while the buffers are full.
    pub fn write(&self, s: &Arc<StreamCore>, data: &[u8]) -> Result<()> {
        let _serialised = lock(&s.write_mutex);
        let mut st = self.lock();
        let mut off = 0;
        while off < data.len() {
            let mut o = lock(&s.out);
            check_writable(&st, s, &o)?;
            let buffered = o.buf.len() as i64;
            let stream_room = self.stream_send_buffer as i64 - buffered;
            let shared_room = (self.connection_send_buffer as i64 - st.total_buffered as i64)
                .max(self.stream_reserve as i64 - buffered);
            let space = stream_room.min(shared_room);
            if space <= 0 {
                if stream_room > 0 && !s.waiting_for_connection_space.load(Ordering::Relaxed) {
                    // limited by the shared pool, not by the stream
                    s.waiting_for_connection_space
                        .store(true, Ordering::Relaxed);
                    st.connection_waiters.push_back(s.clone());
                }
                drop(o);
                s.blocked_writers.fetch_add(1, Ordering::Relaxed);
                st = s.writable.wait(st).unwrap_or_else(|e| e.into_inner());
                s.blocked_writers.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            let n = (space as usize).min(data.len() - off);
            o.buf.extend(&data[off..off + n]);
            st.total_buffered += n as u64;
            off += n;
            self.make_ready(&mut st, s, &mut o);
        }
        Ok(())
    }

    /// Blocks until all data written to the stream so far has been handed to the socket.
    pub fn flush(&self, s: &StreamCore) -> Result<()> {
        let mut st = self.lock();
        loop {
            if let Some(failure) = &st.failure {
                return Err(failure.clone());
            }
            {
                let o = lock(&s.out);
                if let Some(error) = &o.error {
                    return Err(error.clone());
                }
                if o.stop_code.is_some() {
                    return Err(stopped_error(s));
                }
                if o.buf.is_empty() && o.last_batch_seq <= st.written_batch_seq {
                    return Ok(());
                }
            }
            st.flush_waiters += 1;
            st = self.flushed.wait(st).unwrap_or_else(|e| e.into_inner());
            st.flush_waiters -= 1;
        }
    }

    /// Queues a FIN after all buffered data. Non-blocking and idempotent.
    pub fn shutdown_output(&self, s: &Arc<StreamCore>) {
        let mut st = self.lock();
        let mut o = lock(&s.out);
        if s.output_shutdown.load(Ordering::Acquire) || o.error.is_some() || st.terminating {
            return;
        }
        s.output_shutdown.store(true, Ordering::Release);
        if s.blocked_writers.load(Ordering::Relaxed) > 0 {
            s.writable.notify_all();
        }
        self.make_ready(&mut st, s, &mut o);
    }

    pub fn set_weight(&self, s: &StreamCore, weight: u32) {
        let _st = self.lock();
        lock(&s.out).weight = weight;
    }

    /// Terminates the outbound direction abruptly, discarding buffered data, and sends a RESET
    /// with `send_code` unless it is `None`. `false` if the stream had already been aborted.
    pub fn abort_stream(&self, s: &StreamCore, error: Error, send_code: Option<ErrorCode>) -> bool {
        let mut st = self.lock();
        {
            let mut o = lock(&s.out);
            if o.error.is_some() {
                return false;
            }
            o.error = Some(error);
            st.total_buffered -= o.buf.len() as u64;
            o.buf = VecDeque::new();
            o.pending_credit = 0;
        }
        self.signal_stream_waiters(&mut st, s);
        if let Some(code) = send_code {
            self.enqueue_control_locked(&mut st, codec::reset(s.id, code));
        }
        true
    }

    // ============================================================ events from the reader thread

    /// Applies a WINDOW_UPDATE; `false` if it would overflow the window.
    pub fn on_window_update(&self, s: &Arc<StreamCore>, increment: u32) -> bool {
        let mut st = self.lock();
        let mut o = lock(&s.out);
        if o.fin_sent || o.error.is_some() || st.terminating {
            return true;
        }
        let w = o.send_window + u64::from(increment);
        if w > MAX_SEND_WINDOW {
            return false;
        }
        o.send_window = w;
        self.make_ready(&mut st, s, &mut o);
        true
    }

    /// The peer no longer reads: drop buffered data, fail further writes, and send FIN.
    pub fn on_stop_sending(&self, s: &Arc<StreamCore>, code: ErrorCode) {
        let mut st = self.lock();
        {
            let mut o = lock(&s.out);
            if o.fin_sent || o.error.is_some() || o.stop_code.is_some() || st.terminating {
                return;
            }
            o.stop_code = Some(code);
            st.total_buffered -= o.buf.len() as u64;
            o.buf = VecDeque::new();
            s.output_shutdown.store(true, Ordering::Release);
            self.make_ready(&mut st, s, &mut o);
        }
        self.signal_stream_waiters(&mut st, s);
    }

    /// Connection termination: discard all data, keep an unsent HELLO, then send only GOAWAY.
    pub fn terminate(&self, failure: Error, go_away: Option<Vec<u8>>, streams: &[Arc<StreamCore>]) {
        let mut st = self.lock();
        if st.failure.is_some() {
            return;
        }
        st.failure = Some(failure);
        st.terminating = true;
        st.control_queue.clear();
        if let Some(hello) = st.hello_frame.clone() {
            st.control_queue.push_back(Control {
                frame: hello,
                hello: true,
            });
        }
        if let Some(frame) = go_away {
            st.control_queue.push_back(Control {
                frame,
                hello: false,
            });
        }
        st.ready_queue.clear();
        st.credit_queue.clear();
        for s in streams {
            let mut o = lock(&s.out);
            o.buf = VecDeque::new();
            o.in_ready_queue = false;
            o.in_credit_queue = false;
            s.waiting_for_connection_space
                .store(false, Ordering::Relaxed);
            s.writable.notify_all();
        }
        st.connection_waiters.clear();
        st.total_buffered = 0;
        self.flushed.notify_all();
        self.work_available.notify_all();
    }

    fn signal_stream_waiters(&self, st: &mut SchedState, s: &StreamCore) {
        if s.blocked_writers.load(Ordering::Relaxed) > 0 {
            s.writable.notify_all();
        }
        self.wake_connection_waiters(st);
        if st.flush_waiters > 0 {
            self.flushed.notify_all();
        }
    }

    /// Wakes writers that wait for the shared pool once it has room again.
    fn wake_connection_waiters(&self, st: &mut SchedState) {
        if st.connection_waiters.is_empty() || st.total_buffered >= self.connection_send_buffer {
            return;
        }
        while let Some(w) = st.connection_waiters.pop_front() {
            w.waiting_for_connection_space
                .store(false, Ordering::Relaxed);
            if w.blocked_writers.load(Ordering::Relaxed) > 0 {
                w.writable.notify_all();
            }
        }
    }

    // ============================================================ writer thread

    /// Runs the writer loop until termination. `Ok(true)` on a graceful exit.
    pub fn run(&self, inner: &Inner, out: &mut &TcpStream) -> Result<()> {
        let mut batch = vec![0u8; BATCH_SIZE];
        let mut finished = Vec::new();
        loop {
            let len;
            {
                let mut st = self.lock();
                st.written_batch_seq = st.sealed_batch_seq;
                if st.flush_waiters > 0 {
                    self.flushed.notify_all();
                }
                while !has_work(&st) {
                    if st.terminating {
                        return Ok(());
                    }
                    st.writer_waiting = true;
                    st = self
                        .work_available
                        .wait(st)
                        .unwrap_or_else(|e| e.into_inner());
                    st.writer_waiting = false;
                }
                len = self.fill_batch(&mut st, &mut batch, &mut finished);
            }
            // The FIN of these streams is in the batch about to be written.
            for s in finished.drain(..) {
                s.mark_done(inner, OUTPUT_DONE);
            }
            if len > 0 {
                out.write_all(&batch[..len])?;
            }
        }
    }

    fn wake_writer(&self, st: &SchedState) {
        if st.writer_waiting {
            self.work_available.notify_one();
        }
    }

    fn make_ready(&self, st: &mut SchedState, s: &Arc<StreamCore>, o: &mut Outbound) {
        if !o.in_ready_queue && !st.terminating && is_sendable(s, o) {
            o.in_ready_queue = true;
            st.ready_queue.push_back(s.clone());
            self.wake_writer(st);
        }
    }

    /// Encodes as many frames as fit into the batch; returns the number of bytes encoded.
    fn fill_batch(
        &self,
        st: &mut SchedState,
        batch: &mut [u8],
        finished: &mut Vec<Arc<StreamCore>>,
    ) -> usize {
        let mut pos = 0;
        let seq = st.sealed_batch_seq + 1;
        loop {
            if let Some(ctl) = st.control_queue.front() {
                let len = ctl.frame.len();
                if pos + len > batch.len() {
                    break;
                }
                let ctl = st.control_queue.pop_front().expect("peeked");
                if ctl.hello {
                    st.hello_frame = None;
                }
                batch[pos..pos + len].copy_from_slice(&ctl.frame);
                pos += len;
                continue;
            }
            if st.terminating {
                break;
            }
            if st.credit_queue.front().is_some() {
                if pos + HEADER_SIZE + 4 > batch.len() {
                    break;
                }
                let s = st.credit_queue.pop_front().expect("peeked");
                let mut o = lock(&s.out);
                o.in_credit_queue = false;
                if o.pending_credit > 0 && o.error.is_none() {
                    let increment = o.pending_credit.min(MAX_SEND_WINDOW) as u32;
                    pos += codec::write_window_update(&mut batch[pos..], s.id, increment);
                }
                o.pending_credit = 0;
                continue;
            }
            let Some(s) = st.ready_queue.front().cloned() else {
                break;
            };
            match self.encode_data(st, &s, batch, pos, seq, finished) {
                Some(next) => pos = next,
                None => break,
            }
        }
        if pos > 0 {
            st.sealed_batch_seq = seq;
        }
        pos
    }

    /// Encodes one DATA frame for the head of the ready queue; `None` if the batch is full.
    fn encode_data(
        &self,
        st: &mut SchedState,
        s: &Arc<StreamCore>,
        batch: &mut [u8],
        pos: usize,
        seq: u64,
        finished: &mut Vec<Arc<StreamCore>>,
    ) -> Option<usize> {
        let mut o = lock(&s.out);
        if !is_sendable(s, &o) {
            dequeue_head(st, &mut o); // stale entry (reset, or window consumed elsewhere)
            return Some(pos);
        }
        let avail = o.buf.len();
        let mut n = 0;
        if avail > 0 {
            if o.turn_remaining <= 0 {
                o.turn_remaining =
                    (i64::from(o.weight) * i64::from(self.quantum)).min(i64::from(i32::MAX));
            }
            n = (avail as u64)
                .min(o.send_window)
                .min(st.peer_max_frame_payload.into())
                .min(o.turn_remaining as u64) as usize;
            let room = batch.len() as i64 - pos as i64 - HEADER_SIZE as i64;
            if room < n as i64 {
                if room < MIN_DATA_CHUNK as i64 {
                    return None;
                }
                n = room as usize;
            }
        } else if batch.len() - pos < HEADER_SIZE {
            return None;
        }
        let fin = s.output_shutdown.load(Ordering::Acquire) && n == avail;
        let flags = if fin { codec::FLAG_FIN } else { 0 };
        codec::write_header(&mut batch[pos..], codec::TYPE_DATA, flags, s.id, n as u32);
        let body = &mut batch[pos + HEADER_SIZE..pos + HEADER_SIZE + n];
        let (a, b) = o.buf.as_slices();
        let first = n.min(a.len());
        body[..first].copy_from_slice(&a[..first]);
        body[first..].copy_from_slice(&b[..n - first]);
        o.buf.drain(..n);
        let pos = pos + HEADER_SIZE + n;
        let mut wake_waiters = false;
        if n > 0 {
            o.send_window -= n as u64;
            o.turn_remaining -= n as i64;
            o.last_batch_seq = seq;
            st.total_buffered -= n as u64;
            if s.blocked_writers.load(Ordering::Relaxed) > 0 {
                s.writable.notify_all();
            }
            wake_waiters = true;
        }
        if fin {
            o.fin_sent = true;
            o.buf = VecDeque::new();
            finished.push(s.clone());
        }
        if !is_sendable(s, &o) {
            dequeue_head(st, &mut o);
        } else if o.turn_remaining <= 0 {
            st.ready_queue.pop_front();
            st.ready_queue.push_back(s.clone()); // turn used up: round robin
        }
        drop(o);
        if wake_waiters {
            self.wake_connection_waiters(st);
        }
        Some(pos)
    }
}

fn has_work(st: &SchedState) -> bool {
    !st.control_queue.is_empty()
        || (!st.terminating && (!st.credit_queue.is_empty() || !st.ready_queue.is_empty()))
}

fn is_sendable(s: &StreamCore, o: &Outbound) -> bool {
    if o.fin_sent || o.error.is_some() {
        return false;
    }
    if o.buf.is_empty() {
        s.output_shutdown.load(Ordering::Acquire)
    } else {
        o.send_window > 0
    }
}

fn dequeue_head(st: &mut SchedState, o: &mut Outbound) {
    st.ready_queue.pop_front();
    o.in_ready_queue = false;
    o.turn_remaining = 0;
}

fn check_writable(st: &SchedState, s: &StreamCore, o: &Outbound) -> Result<()> {
    if let Some(failure) = &st.failure {
        return Err(failure.clone());
    }
    if let Some(error) = &o.error {
        return Err(error.clone());
    }
    if o.stop_code.is_some() {
        return Err(stopped_error(s));
    }
    if s.output_shutdown.load(Ordering::Acquire) {
        return Err(Error::io(
            std::io::ErrorKind::BrokenPipe,
            format!("Stream {} output is shut down", s.id),
        ));
    }
    Ok(())
}

/// Writes after the peer's STOP_SENDING fail like a reset with STREAM_CLOSED.
fn stopped_error(s: &StreamCore) -> Error {
    Error::StreamReset {
        stream_id: s.id,
        raw_code: ErrorCode::StreamClosed.wire(),
        remote: true,
    }
}
