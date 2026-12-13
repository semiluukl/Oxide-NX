//! The connection (port of the Java `SocketMultiplexer`) and the public stream handle.

use std::{
    collections::HashMap,
    fmt,
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant, SystemTime},
};

use crate::{
    codec,
    config::MultiplexerConfig,
    error::{Error, ErrorCode, Result},
    hello::Hello,
    lock,
    manager::StreamManager,
    reader::{self, READ_BUFFER_SIZE},
    scheduler::Scheduler,
    stream::{ALL_DONE, StreamCore},
};

/// How long termination waits for the peer to acknowledge before closing the socket.
const CLOSE_LINGER: Duration = Duration::from_millis(1000);

const READER: u8 = 1;
const WRITER: u8 = 2;

static CONNECTION_IDS: AtomicU64 = AtomicU64::new(0);

/// Connection states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The handshake is in progress (only observable from listener callbacks).
    Handshaking,
    /// Streams can be created and accepted.
    Open,
    /// `shutdown_gracefully` was called: existing streams continue, no new streams.
    Draining,
    /// The connection was terminated.
    Closed,
}

/// Optional lifecycle callbacks. They run on the multiplexer's internal threads (or on the
/// application thread whose call triggered the event), so they must be quick and must not block
/// on stream I/O. Panics in callbacks are caught and ignored.
pub trait MultiplexerListener: Send + Sync {
    /// A stream opened by the peer is ready to be accepted.
    fn on_incoming_stream(&self, _stream_id: u32) {}
    /// A stream finished (FIN exchanged both ways, or reset) and its slot was released.
    /// `reset_code` is `None` for a graceful finish.
    fn on_stream_closed(&self, _stream_id: u32, _reset_code: Option<ErrorCode>) {}
    /// The connection was terminated. Called exactly once; `cause` is `None` for a clean close.
    fn on_connection_closed(&self, _cause: Option<&Error>) {}
}

struct ConnState {
    state: State,
    close_cause: Option<Error>,
    version: u16,
}

struct PingWaiter {
    /// `Some(Ok(ack time))` or `Some(Err(()))` when the connection failed.
    result: Mutex<Option<std::result::Result<Instant, ()>>>,
    done: Condvar,
}

pub(crate) struct Inner {
    connection_id: u64,
    socket: TcpStream,
    pub config: MultiplexerConfig,
    listener: Option<Arc<dyn MultiplexerListener>>,
    local_hello: Hello,
    pub scheduler: Scheduler,
    pub manager: StreamManager,
    handshake_done: Mutex<bool>,
    handshake_cv: Condvar,
    terminated: AtomicBool,
    socket_closed: AtomicBool,
    conn: Mutex<ConnState>,
    remote_go_away: AtomicBool,
    pending_pings: Mutex<HashMap<u64, Arc<PingWaiter>>>,
    ping_ids: AtomicU64,
    threads: Mutex<(u8, [Option<ThreadId>; 2])>,
    threads_cv: Condvar,
}

/// Carries any number of independent [`VirtualStream`]s over one connected [`TcpStream`].
///
/// Both endpoints wrap their socket; there is no client or server role. The multiplexer owns
/// the socket: do not read from it, write to it or change its timeouts afterwards. Dropping the
/// multiplexer closes the connection, like [`close`](Self::close); share it between threads
/// with an `Arc`.
pub struct Multiplexer {
    inner: Arc<Inner>,
}

impl Multiplexer {
    /// Takes ownership of a connected socket and performs the handshake with defaults.
    pub fn new(socket: TcpStream) -> Result<Self> {
        Self::with_config(socket, MultiplexerConfig::default())
    }

    pub fn with_config(socket: TcpStream, config: MultiplexerConfig) -> Result<Self> {
        Self::build(socket, config, None)
    }

    pub fn with_listener(
        socket: TcpStream,
        config: MultiplexerConfig,
        listener: Arc<dyn MultiplexerListener>,
    ) -> Result<Self> {
        Self::build(socket, config, Some(listener))
    }

    /// Blocks until the handshake completes, fails, or the handshake timeout elapses. The socket
    /// is closed in every failure case.
    fn build(
        socket: TcpStream,
        config: MultiplexerConfig,
        listener: Option<Arc<dyn MultiplexerListener>>,
    ) -> Result<Self> {
        if socket.peer_addr().is_err() {
            return Err(Error::io(
                io::ErrorKind::InvalidInput,
                "The socket must be connected and open in both directions",
            ));
        }
        let setup = (|| -> io::Result<(Option<TcpStream>, Option<TcpStream>)> {
            socket.set_read_timeout(None)?;
            socket.set_write_timeout(None)?;
            if config.tcp_nodelay() {
                socket.set_nodelay(true)?;
            }
            // Oxide-NX shared Hydra socket
            #[cfg(target_os = "horizon")]
            { Ok((None, None)) }

            #[cfg(not(target_os = "horizon"))]
            { Ok((Some(socket.try_clone()?),
                  Some(socket.try_clone()?))) }
        })();
        let (read_half, write_half) = match setup {
            Ok(halves) => halves,
            Err(e) => {
                let _ = socket.shutdown(Shutdown::Both);
                return Err(e.into());
            }
        };
        let local_hello = Hello::local(&config, random_nonce());
        let inner = Arc::new(Inner {
            connection_id: CONNECTION_IDS.fetch_add(1, Ordering::Relaxed) + 1,
            socket,
            scheduler: Scheduler::new(&config),
            manager: StreamManager::new(&config),
            config,
            listener,
            local_hello,
            handshake_done: Mutex::new(false),
            handshake_cv: Condvar::new(),
            terminated: AtomicBool::new(false),
            socket_closed: AtomicBool::new(false),
            conn: Mutex::new(ConnState {
                state: State::Handshaking,
                close_cause: None,
                version: 0,
            }),
            remote_go_away: AtomicBool::new(false),
            pending_pings: Mutex::new(HashMap::new()),
            ping_ids: AtomicU64::new(0),
            threads: Mutex::new((0, [None, None])),
            threads_cv: Condvar::new(),
        });
        inner
            .scheduler
            .enqueue_hello(inner.local_hello.encode_frame());
        let id = inner.connection_id;
        let writer = {
            let inner = inner.clone();
            thread::Builder::new()
                .name(format!("tcpmodem-{id}-writer"))
                .spawn(move || writer_main(&inner, write_half))
        };
        if let Err(e) = writer {
            inner.close_socket_quietly();
            return Err(e.into());
        }
        let reader = {
            let inner = inner.clone();
            thread::Builder::new()
                .name(format!("tcpmodem-{id}-reader"))
                .spawn(move || reader_main(&inner, read_half))
        };
        if let Err(e) = reader {
            let error = Error::from(e);
            inner.terminate(
                Some(error.clone()),
                Some(ErrorCode::InternalError),
                "internal error",
            );
            inner.thread_exited(READER, None);
            inner.await_shutdown();
            return Err(error);
        }
        inner.await_handshake()?;
        Ok(Self { inner })
    }

    /// Opens a new stream to the peer. Never blocks; data may be written immediately.
    ///
    /// Fails with [`Error::StreamLimit`] at the concurrency limit, and with
    /// [`Error::ConnectionClosed`] once either endpoint is shutting down.
    pub fn create_stream(&self) -> Result<VirtualStream> {
        let inner = &self.inner;
        let core = {
            let mut st = inner.scheduler.lock();
            match inner.state() {
                State::Open => {}
                State::Closed => return Err(inner.closed_error()),
                _ => return Err(Error::closed("Multiplexer is shutting down")),
            }
            if inner.remote_go_away.load(Ordering::Acquire) {
                return Err(Error::closed(
                    "Peer is shutting down and accepts no new streams",
                ));
            }
            let core = inner.manager.open_local()?;
            inner
                .scheduler
                .enqueue_control_locked(&mut st, codec::open(core.id));
            core
        };
        Ok(VirtualStream::new(inner.clone(), core))
    }

    /// Waits for the next stream opened by the peer.
    pub fn accept_stream(&self) -> Result<VirtualStream> {
        let core = self
            .inner
            .manager
            .accept(&self.inner, None)?
            .expect("an untimed accept returns a stream or fails");
        Ok(VirtualStream::new(self.inner.clone(), core))
    }

    /// Waits up to `timeout` for the next stream opened by the peer; `None` if none arrived.
    pub fn accept_stream_timeout(&self, timeout: Duration) -> Result<Option<VirtualStream>> {
        Ok(self
            .inner
            .manager
            .accept(&self.inner, Some(timeout))?
            .map(|core| VirtualStream::new(self.inner.clone(), core)))
    }

    /// Streams that have not finished, including streams waiting to be accepted.
    pub fn active_stream_count(&self) -> usize {
        self.inner.manager.active_count()
    }

    /// Peer-initiated streams waiting in [`accept_stream`](Self::accept_stream).
    pub fn pending_accept_count(&self) -> usize {
        self.inner.manager.pending_accept_count()
    }

    pub fn state(&self) -> State {
        self.inner.state()
    }

    /// `true` until the connection is terminated.
    pub fn is_open(&self) -> bool {
        !self.inner.is_terminated()
    }

    /// `true` once the peer announced that it accepts no new streams.
    pub fn is_peer_shutting_down(&self) -> bool {
        self.inner.remote_go_away.load(Ordering::Acquire)
    }

    /// Why the connection terminated: `None` while open, after a local close, or after a graceful
    /// close by the peer.
    pub fn close_cause(&self) -> Option<Error> {
        lock(&self.inner.conn).close_cause.clone()
    }

    pub fn config(&self) -> &MultiplexerConfig {
        &self.inner.config
    }

    /// The protocol version agreed during the handshake.
    pub fn protocol_version(&self) -> u16 {
        lock(&self.inner.conn).version
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.inner.socket.peer_addr()
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.socket.local_addr()
    }

    /// Measures the round-trip time with a PING frame.
    pub fn ping(&self, timeout: Duration) -> Result<Duration> {
        let inner = &self.inner;
        let id = inner.ping_ids.fetch_add(1, Ordering::Relaxed) + 1;
        let waiter = Arc::new(PingWaiter {
            result: Mutex::new(None),
            done: Condvar::new(),
        });
        lock(&inner.pending_pings).insert(id, waiter.clone());
        let start = Instant::now();
        if inner.is_terminated() || !inner.scheduler.enqueue_control(codec::ping(false, id)) {
            lock(&inner.pending_pings).remove(&id);
            return Err(inner.closed_error());
        }
        let deadline = start + timeout;
        let mut result = lock(&waiter.result);
        loop {
            match *result {
                Some(Ok(ack)) => return Ok(ack - start),
                Some(Err(())) => return Err(inner.closed_error()),
                None => {}
            }
            let now = Instant::now();
            if now >= deadline {
                lock(&inner.pending_pings).remove(&id);
                return Err(Error::TimedOut(format!(
                    "PING not acknowledged within {} ms",
                    timeout.as_millis()
                )));
            }
            result = waiter
                .done
                .wait_timeout(result, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Graceful shutdown: tells the peer that no new streams will be accepted, refuses streams
    /// that were not yet accepted, lets active streams finish for up to `timeout`, then closes.
    /// Returns `true` if all streams finished in time.
    pub fn shutdown_gracefully(&self, timeout: Duration) -> bool {
        let inner = &self.inner;
        let deadline = Instant::now() + timeout;
        let announce = {
            let mut conn = lock(&inner.conn);
            if conn.state == State::Open {
                conn.state = State::Draining;
                true
            } else {
                false
            }
        };
        if announce {
            inner
                .scheduler
                .enqueue_control(codec::go_away(ErrorCode::NoError, "shutting down"));
            while let Some(pending) = inner.manager.poll_pending_accept() {
                inner.reset_locally(&pending, ErrorCode::RefusedStream);
            }
        }
        let drained = inner.manager.await_no_active_streams(deadline);
        inner.close();
        drained
    }

    /// Terminates the connection now: sends GOAWAY, fails all unfinished streams and closes the
    /// socket. Blocks for at most about one second waiting for the peer. Idempotent.
    pub fn close(&self) {
        self.inner.close();
    }
}

impl Drop for Multiplexer {
    fn drop(&mut self) {
        self.inner.close();
    }
}

impl fmt::Debug for Multiplexer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Multiplexer")
            .field("id", &self.inner.connection_id)
            .field("remote", &self.inner.socket.peer_addr().ok())
            .field("state", &self.inner.state())
            .field("streams", &self.inner.manager.active_count())
            .finish()
    }
}

// ==================================================================== threads

fn writer_main(inner: &Arc<Inner>, owned: Option<TcpStream>) {
    let mut socket = owned.as_ref().unwrap_or(&inner.socket);
    inner.thread_exited(0, Some((WRITER, thread::current().id())));
    let result = catch_unwind(AssertUnwindSafe(|| inner.scheduler.run(inner, &mut socket)));
    match result {
        // FIN after GOAWAY: the peer reads everything, then EOF.
        Ok(Ok(())) => {
            let _ = socket.shutdown(Shutdown::Write);
        }
        Ok(Err(e)) => inner.on_writer_failure(e),
        Err(panic) => inner.on_internal_error(&panic_message(&*panic)),
    }
    inner.thread_exited(WRITER, None);
}

fn reader_main(inner: &Arc<Inner>, owned: Option<TcpStream>) {
    let mut socket = owned.as_ref().unwrap_or(&inner.socket);
    inner.thread_exited(0, Some((READER, thread::current().id())));
    let mut buf = vec![0u8; READ_BUFFER_SIZE];
    let (eof, result) = match catch_unwind(AssertUnwindSafe(|| {
        reader::run(inner, &mut socket, &mut buf)
    })) {
        Ok(outcome) => outcome,
        Err(panic) => {
            inner.on_internal_error(&panic_message(&*panic));
            (false, Ok(()))
        }
    };
    match result {
        Ok(()) => {}
        Err(e @ Error::Protocol { .. }) => inner.on_protocol_violation(e),
        Err(e) => inner.on_read_failure(e),
    }
    inner.on_reader_exit(&mut socket, &mut buf, eof);
    inner.thread_exited(READER, None);
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

fn random_nonce() -> i64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    if let Ok(now) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
        hasher.write_u128(now.as_nanos());
    }
    hasher.write_u64(std::process::id().into());
    hasher.finish() as i64
}

fn notify_listener(
    listener: &Option<Arc<dyn MultiplexerListener>>,
    f: impl FnOnce(&dyn MultiplexerListener),
) {
    if let Some(listener) = listener {
        // listener failures must not break the multiplexer
        let _ = catch_unwind(AssertUnwindSafe(|| f(&**listener)));
    }
}

// ==================================================================== connection internals

impl Inner {
    pub fn state(&self) -> State {
        lock(&self.conn).state
    }

    pub fn is_terminated(&self) -> bool {
        self.terminated.load(Ordering::Acquire)
    }

    fn await_handshake(&self) -> Result<()> {
        let timeout = self.config.handshake_timeout();
        let deadline = Instant::now() + timeout;
        let mut done = lock(&self.handshake_done);
        while !*done {
            let now = Instant::now();
            if now >= deadline {
                drop(done);
                let error = Error::TimedOut(format!(
                    "Peer did not complete the multiplexer handshake within {} ms",
                    timeout.as_millis()
                ));
                self.terminate(
                    Some(error.clone()),
                    Some(ErrorCode::Cancel),
                    &error.to_string(),
                );
                self.await_shutdown();
                return Err(error);
            }
            done = self
                .handshake_cv
                .wait_timeout(done, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        drop(done);
        if self.state() != State::Open {
            let cause = lock(&self.conn).close_cause.clone();
            self.await_shutdown();
            return Err(
                cause.unwrap_or_else(|| Error::closed("Connection closed during the handshake"))
            );
        }
        Ok(())
    }

    fn release_handshake(&self) {
        *lock(&self.handshake_done) = true;
        self.handshake_cv.notify_all();
    }

    pub fn closed_error(&self) -> Error {
        let cause = lock(&self.conn).close_cause.clone();
        match cause {
            None => Error::closed("Connection is closed"),
            Some(cause) => Error::ConnectionClosed {
                message: format!("Connection terminated: {cause}"),
                code: error_code_of(&cause),
            },
        }
    }

    fn close(&self) {
        self.terminate(None, Some(ErrorCode::NoError), "closed");
        self.await_shutdown();
    }

    // ================================================================ stream events

    /// Resets a stream on behalf of the application (or because it was abandoned).
    pub fn reset_locally(&self, s: &Arc<StreamCore>, code: ErrorCode) {
        if s.is_fully_done() {
            return;
        }
        self.abort(s, stream_reset(s, code.wire(), false), code, Some(code));
    }

    /// Resets a stream because the peer violated a stream-level rule; the connection survives.
    pub fn reset_stream_for_peer_error(&self, s: &Arc<StreamCore>, code: ErrorCode) {
        self.abort(s, stream_reset(s, code.wire(), false), code, Some(code));
    }

    pub fn on_remote_reset(&self, s: &Arc<StreamCore>, raw_code: u32) {
        self.abort(
            s,
            stream_reset(s, raw_code, true),
            ErrorCode::from_code(raw_code),
            None,
        );
    }

    fn abort(
        &self,
        s: &Arc<StreamCore>,
        error: Error,
        recorded: ErrorCode,
        send: Option<ErrorCode>,
    ) {
        if !self.scheduler.abort_stream(s, error.clone(), send) {
            return; // already reset
        }
        s.set_reset_code(recorded);
        s.fail_inbound(self, error, true);
        s.mark_done(self, ALL_DONE);
    }

    /// The handle was dropped. If the output was shut down, the data written is still delivered
    /// and only the input is shut down; otherwise the stream is reset with CANCEL.
    fn on_handle_abandoned(&self, s: &Arc<StreamCore>) {
        if self.is_terminated() {
            return;
        }
        if s.is_fully_done() || s.output_shutdown.load(Ordering::Acquire) {
            // finished streams may still buffer unread data that holds receive memory
            s.shutdown_input(self);
        } else {
            self.reset_locally(s, ErrorCode::Cancel);
        }
    }

    /// Called exactly once per stream when both directions are done.
    pub fn on_stream_finished(&self, s: &Arc<StreamCore>) {
        if !s.mark_released() {
            return;
        }
        self.manager.release(s);
        let code = s.reset_code();
        notify_listener(&self.listener, |l| l.on_stream_closed(s.id, code));
    }

    // ================================================================ events from the reader

    pub fn on_hello(&self, peer: &Hello) -> Result<()> {
        let version = Hello::negotiate(&self.local_hello, peer)?;
        if peer.nonce == self.local_hello.nonce {
            return Err(Error::protocol(
                ErrorCode::ProtocolError,
                "Peer HELLO nonce equals the local one (is the socket connected to itself?)",
            ));
        }
        let local_odd = self.local_hello.nonce > peer.nonce;
        self.scheduler.on_handshake(peer.max_frame_payload);
        self.manager.on_handshake(
            local_odd,
            peer.initial_stream_window,
            peer.max_concurrent_streams,
        );
        {
            let mut conn = lock(&self.conn);
            if conn.state == State::Handshaking {
                conn.version = version;
                conn.state = State::Open;
            }
        }
        self.release_handshake();
        Ok(())
    }

    pub fn on_go_away(&self, raw_code: u32, message: String) {
        let code = ErrorCode::from_code(raw_code);
        if code == ErrorCode::NoError {
            // the peer accepts no new streams; it closes once its streams finish
            self.remote_go_away.store(true, Ordering::Release);
            return;
        }
        let name = if code == ErrorCode::Unknown {
            format!("error code {raw_code}")
        } else {
            code.name().to_owned()
        };
        let suffix = if message.is_empty() {
            String::new()
        } else {
            format!(": {message}")
        };
        let detail = format!("Peer terminated the connection with {name}{suffix}");
        let cause = if code == ErrorCode::IncompatibleVersion {
            Error::protocol(code, detail)
        } else {
            Error::ConnectionClosed {
                message: detail,
                code,
            }
        };
        self.terminate(Some(cause), None, "");
    }

    pub fn on_remote_open(&self, stream_id: u32) -> Result<()> {
        self.manager.check_remote_open(stream_id)?;
        let opened = if self.state() == State::Open {
            self.manager.open_remote(stream_id)
        } else {
            None
        };
        if opened.is_none() {
            return self
                .enqueue_peer_induced_control(codec::reset(stream_id, ErrorCode::RefusedStream));
        }
        notify_listener(&self.listener, |l| l.on_incoming_stream(stream_id));
        Ok(())
    }

    pub fn enqueue_peer_induced_control(&self, frame: Vec<u8>) -> Result<()> {
        if !self.scheduler.enqueue_peer_induced_control(frame) {
            return Err(Error::protocol(
                ErrorCode::ExcessiveLoad,
                "Peer induced too many pending control frames",
            ));
        }
        Ok(())
    }

    pub fn on_ping_ack(&self, opaque: u64) {
        let waiter = lock(&self.pending_pings).remove(&opaque);
        if let Some(waiter) = waiter {
            *lock(&waiter.result) = Some(Ok(Instant::now()));
            waiter.done.notify_all();
        }
    }

    pub fn on_peer_end_of_stream(&self) {
        let cause = if self.remote_go_away.load(Ordering::Acquire) {
            None
        } else {
            Some(Error::closed("Peer closed the connection without GOAWAY"))
        };
        self.terminate(cause, None, "");
    }

    fn on_protocol_violation(&self, e: Error) {
        let code = e.error_code();
        let message = e.to_string();
        self.terminate(Some(e), Some(code), &message);
    }

    fn on_read_failure(&self, e: Error) {
        self.terminate(Some(e), None, "");
    }

    fn on_writer_failure(&self, e: Error) {
        self.terminate(Some(e), None, "");
        self.close_socket_quietly(); // unblocks the reader
    }

    fn on_internal_error(&self, what: &str) {
        self.terminate(
            Some(Error::io(
                io::ErrorKind::Other,
                format!("Internal multiplexer failure: {what}"),
            )),
            Some(ErrorCode::InternalError),
            "internal error",
        );
        self.close_socket_quietly();
    }

    /// Reader epilogue: drain until the peer closes (bounded), then close the socket.
    fn on_reader_exit(&self, socket: &mut &TcpStream, buf: &mut [u8], eof: bool) {
        if !eof && !self.socket_closed.load(Ordering::Acquire) {
            let deadline = Instant::now() + CLOSE_LINGER;
            if socket.set_read_timeout(Some(CLOSE_LINGER)).is_ok() {
                while Instant::now() < deadline {
                    match socket.read(buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {} // discard: the connection is terminated
                    }
                }
            }
        }
        self.join_until(WRITER, Instant::now() + CLOSE_LINGER);
        self.close_socket_quietly();
    }

    // ================================================================ termination

    /// Terminates the connection exactly once: fails all streams, discards queued data, and lets
    /// the writer send GOAWAY(`go_away`) before shutting down its side.
    fn terminate(&self, cause: Option<Error>, go_away: Option<ErrorCode>, message: &str) -> bool {
        if self.terminated.swap(true, Ordering::AcqRel) {
            return false;
        }
        {
            let mut conn = lock(&self.conn);
            conn.state = State::Closed;
            conn.close_cause = cause.clone();
        }
        let stream_error = Error::ConnectionClosed {
            message: match &cause {
                None => "Connection closed".into(),
                Some(cause) => format!("Connection terminated: {cause}"),
            },
            code: cause.as_ref().map_or(ErrorCode::NoError, error_code_of),
        };
        let streams = self.manager.terminate();
        self.scheduler.terminate(
            stream_error.clone(),
            go_away.map(|code| codec::go_away(code, message)),
            &streams,
        );
        for s in &streams {
            s.mark_released();
            s.fail_inbound(self, stream_error.clone(), false);
        }
        let waiters: Vec<_> = lock(&self.pending_pings).drain().map(|(_, w)| w).collect();
        for waiter in waiters {
            *lock(&waiter.result) = Some(Err(()));
            waiter.done.notify_all();
        }
        self.release_handshake();
        notify_listener(&self.listener, |l| l.on_connection_closed(cause.as_ref()));
        true
    }

    fn await_shutdown(&self) {
        let deadline = Instant::now() + CLOSE_LINGER;
        self.join_until(WRITER, deadline);
        self.join_until(READER, deadline);
        self.close_socket_quietly();
    }

    /// Records a thread's exit (`bit`) and/or its id, and wakes joiners.
    fn thread_exited(&self, bit: u8, started: Option<(u8, ThreadId)>) {
        let mut threads = lock(&self.threads);
        threads.0 |= bit;
        if let Some((which, id)) = started {
            threads.1[usize::from(which == READER)] = Some(id);
        }
        self.threads_cv.notify_all();
    }

    fn join_until(&self, bit: u8, deadline: Instant) {
        let mut threads = lock(&self.threads);
        let own = threads.1[usize::from(bit == READER)];
        if own == Some(thread::current().id()) {
            return;
        }
        while threads.0 & bit == 0 {
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            threads = self
                .threads_cv
                .wait_timeout(threads, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn close_socket_quietly(&self) {
        if !self.socket_closed.swap(true, Ordering::AcqRel) {
            let _ = self.socket.shutdown(Shutdown::Both);
        }
    }
}

fn stream_reset(s: &StreamCore, raw_code: u32, remote: bool) -> Error {
    Error::StreamReset {
        stream_id: s.id,
        raw_code,
        remote,
    }
}

fn error_code_of(cause: &Error) -> ErrorCode {
    match cause {
        Error::Protocol { code, .. } | Error::ConnectionClosed { code, .. } => *code,
        _ => ErrorCode::NoError,
    }
}

// ==================================================================== the stream handle

/// One logical, bidirectional, ordered byte stream carried over a [`Multiplexer`].
///
/// Read and write through [`std::io::Read`] / [`std::io::Write`], implemented for both
/// `VirtualStream` and `&VirtualStream` (so one handle can be shared between a reading and a
/// writing thread, like `TcpStream`). A single `write` call is atomic with respect to concurrent
/// writes. `flush` blocks until everything written so far was handed to the socket.
///
/// Dropping the handle behaves like the Java reaper: if the output was shut down (or the stream
/// finished), written data is still delivered and only the input is shut down; otherwise the
/// stream is reset with [`ErrorCode::Cancel`]. Call [`close`](Self::close) for a graceful end.
pub struct VirtualStream {
    inner: Arc<Inner>,
    core: Arc<StreamCore>,
}

impl VirtualStream {
    fn new(inner: Arc<Inner>, core: Arc<StreamCore>) -> Self {
        Self { inner, core }
    }

    /// The stream identifier, unique within the connection for its whole lifetime.
    pub fn id(&self) -> u32 {
        self.core.id
    }

    /// `true` if this endpoint created the stream, `false` if it was accepted.
    pub fn is_locally_initiated(&self) -> bool {
        self.core.locally_initiated
    }

    /// Bytes that can be read without blocking.
    pub fn available(&self) -> usize {
        self.core.available()
    }

    /// Half-closes the outbound direction after all buffered data was sent. Idempotent.
    pub fn shutdown_output(&self) {
        self.inner.scheduler.shutdown_output(&self.core);
    }

    /// Closes the inbound direction: buffered and future data is discarded, and the peer is asked
    /// to stop sending. Idempotent.
    pub fn shutdown_input(&self) {
        self.core.shutdown_input(&self.inner);
    }

    /// Gracefully closes both directions. Idempotent and non-blocking.
    pub fn close(&self) {
        self.shutdown_output();
        self.shutdown_input();
    }

    /// Aborts both directions immediately with [`ErrorCode::Cancel`].
    pub fn reset(&self) {
        self.inner.reset_locally(&self.core, ErrorCode::Cancel);
    }

    /// `true` until the stream finished, was reset, or the connection terminated.
    pub fn is_open(&self) -> bool {
        !self.core.is_fully_done()
            && self.core.reset_code().is_none()
            && !self.inner.is_terminated()
    }

    pub fn is_input_shutdown(&self) -> bool {
        self.core.is_input_shutdown()
    }

    /// `true` once the output was shut down locally or stopped by the peer.
    pub fn is_output_shutdown(&self) -> bool {
        self.core.output_shutdown.load(Ordering::Acquire)
    }

    /// `true` once the peer closed its outbound direction.
    pub fn is_remote_output_closed(&self) -> bool {
        self.core.is_fin_received()
    }

    pub fn is_reset(&self) -> bool {
        self.core.reset_code().is_some()
    }

    /// The reset reason, or `None` if the stream was not reset.
    pub fn reset_code(&self) -> Option<ErrorCode> {
        self.core.reset_code()
    }

    /// Read timeout; `None` (the default) waits indefinitely. A timed-out read fails with
    /// [`std::io::ErrorKind::TimedOut`] and leaves the stream usable.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) {
        self.core.set_read_timeout(timeout);
    }

    pub fn read_timeout(&self) -> Option<Duration> {
        self.core.read_timeout()
    }

    /// Scheduling weight in `1..=256` (default 1): bandwidth share among streams with data ready.
    pub fn set_weight(&self, weight: u16) -> Result<()> {
        if !(1..=256).contains(&weight) {
            return Err(Error::io(
                io::ErrorKind::InvalidInput,
                format!("weight must be in [1, 256]: {weight}"),
            ));
        }
        self.inner.scheduler.set_weight(&self.core, weight.into());
        Ok(())
    }
}

impl Read for &VirtualStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(self.core.read(&self.inner, buf)?)
    }
}

impl Read for VirtualStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buf)
    }
}

impl Write for &VirtualStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.scheduler.write(&self.core, buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(self.inner.scheduler.flush(&self.core)?)
    }
}

impl Write for VirtualStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self).flush()
    }
}

impl Drop for VirtualStream {
    fn drop(&mut self) {
        self.inner.on_handle_abandoned(&self.core);
    }
}

impl fmt::Debug for VirtualStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match self.reset_code() {
            Some(code) => format!("reset={code}"),
            None if self.is_open() => "open".into(),
            None => "closed".into(),
        };
        f.debug_struct("VirtualStream")
            .field("id", &self.core.id)
            .field("local", &self.core.locally_initiated)
            .field("status", &status)
            .finish()
    }
}
