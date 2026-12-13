//! The reader thread (port of the Java `SocketDemultiplexer`): reads the socket, parses frames and
//! routes them. It never blocks on the application: flow control guarantees every accepted DATA
//! payload fits its stream's window, so it is buffered immediately.
//!
//! Connection-fatal: malformed headers, missing/duplicate/invalid HELLO, frames for idle stream
//! ids, OPEN with wrong parity or a non-increasing id, truncation at end of stream, control floods.
//! Stream-level (reset): window violations, DATA after FIN, bad WINDOW_UPDATE increments, refused
//! OPENs. Ignored: frames for streams that already finished.

use std::{io::Read, net::TcpStream, sync::Arc};

use crate::{
    codec::{self, MAX_SEND_WINDOW},
    decoder::{FrameDecoder, Handler},
    error::{Error, ErrorCode, Result},
    hello::Hello,
    mux::Inner,
    stream::{DataDisposition, StreamCore},
};

pub(crate) const READ_BUFFER_SIZE: usize = 64 * 1024;

struct Router<'a> {
    inner: &'a Inner,
    max_frame_payload: usize,
    hello_received: bool,
    /// Stream that receives the payload of the DATA frame in progress, or `None` to discard it.
    data_target: Option<Arc<StreamCore>>,
    data_length: usize,
    /// Holds a DATA payload that spans several socket reads, so a stream only ever observes
    /// complete frames. Allocated on first use.
    staging: Vec<u8>,
    /// Stream that receives the FIN of the DATA frame in progress (also set while discarding).
    fin_target: Option<Arc<StreamCore>>,
    last_lookup: Option<Arc<StreamCore>>,
}

/// Reads until termination; returns whether the peer closed the transport (EOF).
pub(crate) fn run(inner: &Inner, socket: &mut &TcpStream, buf: &mut [u8]) -> (bool, Result<()>) {
    let max_frame_payload = inner.config.max_frame_payload();
    let mut decoder = FrameDecoder::new(max_frame_payload);
    let mut router = Router {
        inner,
        max_frame_payload: max_frame_payload as usize,
        hello_received: false,
        data_target: None,
        data_length: 0,
        staging: Vec::new(),
        fin_target: None,
        last_lookup: None,
    };
    while !inner.is_terminated() {
        let n = match socket.read(buf) {
            Ok(0) => {
                if !inner.is_terminated() {
                    if let Err(e) = decoder.end_of_stream() {
                        return (true, Err(e));
                    }
                    inner.on_peer_end_of_stream();
                }
                return (true, Ok(()));
            }
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return (false, Err(e.into())),
        };
        if inner.is_terminated() {
            break;
        }
        if let Err(e) = decoder.feed(&mut router, &buf[..n]) {
            return (false, Err(e));
        }
    }
    (false, Ok(()))
}

impl Router<'_> {
    fn require_hello(&self) -> Result<()> {
        if !self.hello_received {
            return Err(Error::protocol(
                ErrorCode::ProtocolError,
                "The first frame must be HELLO",
            ));
        }
        Ok(())
    }

    /// Resolves a stream id: `None` for streams that were opened and have since finished; an error
    /// for ids that were never opened.
    fn lookup(&mut self, id: u32) -> Result<Option<Arc<StreamCore>>> {
        if let Some(s) = &self.last_lookup
            && s.id == id
            && !s.is_released()
        {
            return Ok(Some(s.clone()));
        }
        match self.inner.manager.get(id) {
            Some(s) => {
                self.last_lookup = Some(s.clone());
                Ok(Some(s))
            }
            None if self.inner.manager.is_idle(id) => Err(Error::protocol(
                ErrorCode::ProtocolError,
                format!("Frame for stream {id} which was never opened"),
            )),
            None => Ok(None),
        }
    }
}

impl Handler for Router<'_> {
    fn on_data_begin(&mut self, stream_id: u32, length: u32, _fin: bool) -> Result<()> {
        self.require_hello()?;
        self.data_target = None;
        self.fin_target = None;
        self.data_length = length as usize;
        self.staging.clear();
        let Some(s) = self.lookup(stream_id)? else {
            return Ok(()); // closed stream: discard silently
        };
        match s.on_data_begin(length) {
            DataDisposition::Accept => {
                self.data_target = Some(s.clone());
                self.fin_target = Some(s);
            }
            DataDisposition::Discard => self.fin_target = Some(s),
            DataDisposition::FlowControlViolation => self
                .inner
                .reset_stream_for_peer_error(&s, ErrorCode::FlowControlError),
            DataDisposition::AfterFin => self
                .inner
                .reset_stream_for_peer_error(&s, ErrorCode::StreamClosed),
        }
        Ok(())
    }

    fn on_data_chunk(&mut self, chunk: &[u8]) {
        let Some(target) = &self.data_target else {
            return;
        };
        if self.staging.is_empty() && chunk.len() == self.data_length {
            target.on_data_chunk(chunk); // the whole frame arrived in one read
            return;
        }
        if self.staging.capacity() == 0 {
            self.staging.reserve_exact(self.max_frame_payload);
        }
        self.staging.extend_from_slice(chunk);
    }

    fn on_data_end(&mut self, _stream_id: u32, fin: bool) {
        if !self.staging.is_empty() {
            if let Some(target) = &self.data_target {
                target.on_data_chunk(&self.staging);
            }
            self.staging.clear();
        }
        if fin && let Some(target) = &self.fin_target {
            target.on_fin(self.inner);
        }
        self.data_target = None;
        self.fin_target = None;
    }

    fn on_control_frame(&mut self, ty: u8, flags: u8, stream_id: u32, p: &[u8]) -> Result<()> {
        if ty == codec::TYPE_HELLO {
            if self.hello_received {
                return Err(Error::protocol(
                    ErrorCode::ProtocolError,
                    "Duplicate HELLO frame",
                ));
            }
            self.hello_received = true;
            return self.inner.on_hello(&Hello::decode(p)?);
        }
        if ty == codec::TYPE_GOAWAY {
            // Permitted before HELLO so a peer can reject a connection during the handshake.
            self.inner
                .on_go_away(codec::get_u32(p, 0), codec::decode_go_away_message(p));
            return Ok(());
        }
        self.require_hello()?;
        match ty {
            codec::TYPE_OPEN => self.inner.on_remote_open(stream_id)?,
            codec::TYPE_WINDOW_UPDATE => {
                if let Some(s) = self.lookup(stream_id)? {
                    let increment = codec::get_u32(p, 0);
                    if increment == 0
                        || u64::from(increment) > MAX_SEND_WINDOW
                        || !self.inner.scheduler.on_window_update(&s, increment)
                    {
                        self.inner
                            .reset_stream_for_peer_error(&s, ErrorCode::FlowControlError);
                    }
                }
            }
            codec::TYPE_RESET => {
                if let Some(s) = self.lookup(stream_id)? {
                    self.inner.on_remote_reset(&s, codec::get_u32(p, 0));
                }
            }
            codec::TYPE_STOP_SENDING => {
                if let Some(s) = self.lookup(stream_id)? {
                    self.inner
                        .scheduler
                        .on_stop_sending(&s, ErrorCode::from_code(codec::get_u32(p, 0)));
                }
            }
            codec::TYPE_PING => {
                let opaque = codec::get_u64(p, 0);
                if flags & codec::FLAG_ACK != 0 {
                    self.inner.on_ping_ack(opaque);
                } else {
                    self.inner
                        .enqueue_peer_induced_control(codec::ping(true, opaque))?;
                }
            }
            _ => {
                return Err(Error::protocol(
                    ErrorCode::ProtocolError,
                    format!("Unexpected frame type {}", codec::type_name(ty)),
                ));
            }
        }
        Ok(())
    }
}
