//! One TLS connection over a transport: rustls's unbuffered server
//! connection driven through the transport's reads and writes, and offered
//! as a plain stream ([`embedded_io_async::Read`] and `Write`) to what
//! speaks HTTP over it.
//!
//! Its buffers come from the heap, as rustls's state does, so a connection
//! costs nothing once dropped: one for records coming in, the largest a
//! peer may send ([`INCOMING`]), one for records going out ([`OUTGOING`]),
//! and the plaintext of a record the reader has not taken yet.
//!
//! What a connection can take from the heap is bounded ([`WORST`]),
//! whatever the peer sends: a record is opened only once the plaintext
//! before it is taken, so at most a buffer of records, one record's
//! plaintext in rustls and one in [`TlsStream`] are held at once; and
//! rustls, which unpacks a message's lists into the heap before it checks
//! the message, is shown no handshake message a client has no reason to
//! send ([`hello`] in the clear, [`super::crypto`] encrypted).

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use embedded_io_async::{ErrorKind, ErrorType, Read, ReadReady, Write};
use rustls::server::UnbufferedServerConnection;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, InsufficientSizeError};
use rustls::{Error as TlsError, ServerConfig};

use super::hello;

/// The largest TLS 1.3 record a peer may send (RFC 8446 §5.2): a header of
/// 5, 2^14 bytes of plaintext, its content type and up to 255 of expansion.
pub const INCOMING: usize = 5 + (1 << 14) + 256;
/// Records going out: application data is sent in records of up to this,
/// less their 22 bytes of header, type and tag.
pub const OUTGOING: usize = 4096;
/// What a record adds to its plaintext: header 5, content type 1, tag 16.
const OVERHEAD: usize = 22;
/// The longest record rustls is to make, as it counts one: with its header,
/// without what encryption adds. Encrypted, it fills [`OUTGOING`].
pub(super) const FRAGMENT: usize = OUTGOING - OVERHEAD + 5;
/// The most a connection with an [`INCOMING`] buffer takes from the heap,
/// with a margin: measured 55 KB with a full record from the peer (bench,
/// 16.12.2026; another record behind it adds nothing), 31 KB with a hello at
/// every limit of [`hello`] (an emulated Cortex-M, 17.12.2026).
pub const WORST: usize = 58 * 1024;

/// Why a connection ended.
#[derive(Debug)]
pub enum Error<E> {
    /// The transport failed.
    Io(E),
    /// TLS failed: the handshake, a record, or an alert from the peer.
    Tls(TlsError),
    /// What the peer sent for a `ClientHello` was not shown to rustls.
    Hello(hello::Refused),
    /// The peer closed the transport in the middle of a record or the
    /// handshake.
    Closed,
}

impl<E: fmt::Debug> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "transport: {e:?}"),
            Error::Tls(e) => write!(f, "TLS: {e}"),
            Error::Hello(e) => write!(f, "refused: {e}"),
            Error::Closed => f.write_str("closed mid-record"),
        }
    }
}

impl<E: fmt::Debug> core::error::Error for Error<E> {}

impl<E: embedded_io_async::Error> embedded_io_async::Error for Error<E> {
    fn kind(&self) -> ErrorKind {
        match self {
            Error::Io(e) => e.kind(),
            Error::Tls(_) | Error::Hello(_) => ErrorKind::InvalidData,
            Error::Closed => ErrorKind::ConnectionReset,
        }
    }
}

/// A TLS connection over `T`, the server's end.
pub struct TlsStream<T> {
    io: T,
    conn: UnbufferedServerConnection,
    /// Records received, `incoming[..received]` not processed yet.
    incoming: Box<[u8]>,
    received: usize,
    /// Records to send, `outgoing[..queued]`.
    outgoing: Box<[u8]>,
    queued: usize,
    /// Plaintext received and not read yet, from `taken` on.
    plain: Vec<u8>,
    taken: usize,
    /// The peer sent `close_notify`: reads return 0 from here on.
    peer_closed: bool,
}

/// What [`TlsStream::advance`] stopped at.
enum Step {
    /// The handshake is done, and nothing is waiting to be read.
    Ready,
    /// Plaintext is waiting in `plain`.
    Data,
    /// The peer closed the connection.
    PeerClosed,
}

impl<T: Read + Write> TlsStream<T> {
    /// A connection over `io`, which a client has just opened, taking
    /// records of up to `incoming` bytes: [`INCOMING`] for any a peer may
    /// send, or less for a connection that reads nothing after the
    /// handshake. The handshake runs with the first read or write, or
    /// [`TlsStream::handshake`].
    pub fn new(config: Arc<ServerConfig>, io: T, incoming: usize) -> Result<TlsStream<T>, TlsError> {
        Ok(TlsStream {
            io,
            conn: UnbufferedServerConnection::new(config)?,
            incoming: alloc::vec![0; incoming].into_boxed_slice(),
            received: 0,
            outgoing: alloc::vec![0; OUTGOING].into_boxed_slice(),
            queued: 0,
            plain: Vec::new(),
            taken: 0,
            peer_closed: false,
        })
    }

    /// Complete the handshake.
    pub async fn handshake(&mut self) -> Result<(), Error<T::Error>> {
        self.advance(false).await.map(drop)
    }

    /// The transport, to close or drop once done.
    pub fn into_inner(self) -> T {
        self.io
    }

    /// Process what has come in, sending what rustls has to send, until
    /// the handshake is done and either data is waiting or, where `wait`,
    /// more has been received for it.
    async fn advance(&mut self, wait: bool) -> Result<Step, Error<T::Error>> {
        loop {
            let shown = if self.conn.is_handshaking() {
                hello::checked(&self.incoming[..self.received]).map_err(Error::Hello)?
            } else {
                self.received
            };
            let status = self.conn.process_tls_records(&mut self.incoming[..shown]);
            let discard = status.discard;
            let mut need_input = false;
            let step = match status.state.map_err(Error::Tls)? {
                ConnectionState::ReadTraffic(mut traffic) => {
                    while let Some(record) = traffic.next_record() {
                        let record = record.map_err(Error::Tls)?;
                        if self.taken == self.plain.len() {
                            self.plain.clear();
                            self.taken = 0;
                        }
                        self.plain.extend_from_slice(record.payload);
                    }
                    Some(Step::Data)
                }
                ConnectionState::EncodeTlsData(mut encode) => {
                    loop {
                        match encode.encode(&mut self.outgoing[self.queued..]) {
                            Ok(n) => {
                                self.queued += n;
                                break;
                            }
                            Err(EncodeError::InsufficientSize(InsufficientSizeError { required_size })) => {
                                if self.queued == 0 || required_size > OUTGOING {
                                    return Err(Error::Tls(TlsError::General(
                                        "a record larger than the buffer".into(),
                                    )));
                                }
                                flush(&mut self.io, &self.outgoing[..self.queued]).await?;
                                self.queued = 0;
                            }
                            Err(EncodeError::AlreadyEncoded) => break,
                        }
                    }
                    None
                }
                ConnectionState::TransmitTlsData(transmit) => {
                    flush(&mut self.io, &self.outgoing[..self.queued]).await?;
                    self.queued = 0;
                    transmit.done();
                    None
                }
                ConnectionState::BlockedHandshake => {
                    need_input = true;
                    None
                }
                ConnectionState::WriteTraffic(_) => {
                    if wait && self.taken == self.plain.len() && !self.peer_closed {
                        need_input = true;
                        None
                    } else {
                        Some(Step::Ready)
                    }
                }
                ConnectionState::PeerClosed | ConnectionState::Closed => {
                    self.peer_closed = true;
                    Some(Step::PeerClosed)
                }
                // Early data is never accepted (no session tickets), nor
                // anything a later rustls may add.
                _ => return Err(Error::Tls(TlsError::General("unexpected state".into()))),
            };
            if discard > 0 {
                self.incoming.copy_within(discard..self.received, 0);
                self.received -= discard;
            }
            if let Some(step) = step {
                return Ok(step);
            }
            if need_input {
                if self.received == self.incoming.len() {
                    return Err(Error::Tls(TlsError::General("a record larger than the buffer".into())));
                }
                let n = self.io.read(&mut self.incoming[self.received..]).await.map_err(Error::Io)?;
                if n == 0 {
                    // A close at a record's boundary after the handshake
                    // without close_notify: taken as the end, as browsers do it.
                    if self.received == 0 && !self.conn.is_handshaking() {
                        self.peer_closed = true;
                        return Ok(Step::PeerClosed);
                    }
                    return Err(Error::Closed);
                }
                self.received += n;
            }
        }
    }

    /// Encrypt `data` as one record and send it.
    async fn send(&mut self, data: &[u8]) -> Result<(), Error<T::Error>> {
        loop {
            // rustls is shown no record: one waiting in `incoming` is opened
            // by the next read, when the plaintext before it is taken.
            let status = self.conn.process_tls_records(&mut []);
            let sent = match status.state.map_err(Error::Tls)? {
                ConnectionState::WriteTraffic(mut traffic) => {
                    let n = traffic.encrypt(data, &mut self.outgoing).map_err(|e| encrypt_error(&e))?;
                    flush(&mut self.io, &self.outgoing[..n]).await?;
                    true
                }
                _ => false,
            };
            if sent {
                return Ok(());
            }
            // Not ready to write: finish what the connection is doing first.
            match self.advance(false).await? {
                Step::PeerClosed => return Err(Error::Closed),
                Step::Ready | Step::Data => {}
            }
        }
    }

    /// Send `close_notify`, then flush the transport.
    pub async fn close(&mut self) -> Result<(), Error<T::Error>> {
        let status = self.conn.process_tls_records(&mut []);
        if let Ok(ConnectionState::WriteTraffic(mut traffic)) = status.state {
            let n = traffic.queue_close_notify(&mut self.outgoing).map_err(|e| encrypt_error(&e))?;
            flush(&mut self.io, &self.outgoing[..n]).await?;
        }
        Ok(())
    }
}

/// Write all of `bytes` to `io`, and flush it.
async fn flush<T: Write>(io: &mut T, bytes: &[u8]) -> Result<(), Error<T::Error>> {
    io.write_all(bytes).await.map_err(Error::Io)?;
    io.flush().await.map_err(Error::Io)
}

fn encrypt_error<E>(e: &EncryptError) -> Error<E> {
    Error::Tls(match e {
        EncryptError::EncryptExhausted => TlsError::EncryptError,
        EncryptError::InsufficientSize(_) => TlsError::General("a record larger than the buffer".into()),
    })
}

impl<T: ErrorType> ErrorType for TlsStream<T> {
    type Error = Error<T::Error>;
}

impl<T: Read + Write> Read for TlsStream<T> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.taken == self.plain.len() {
            if self.peer_closed {
                return Ok(0);
            }
            if let Step::PeerClosed = self.advance(true).await? {
                return Ok(0);
            }
        }
        let n = buf.len().min(self.plain.len() - self.taken);
        buf[..n].copy_from_slice(&self.plain[self.taken..self.taken + n]);
        self.taken += n;
        if self.taken == self.plain.len() {
            // Give the record's memory back while the connection idles.
            self.plain = Vec::new();
            self.taken = 0;
        }
        Ok(n)
    }
}

/// Whether a read would not wait on the transport: plaintext is waiting,
/// part of a record has come, the peer has closed, or the transport has
/// bytes. A read is not cancel-safe (it may be sending what rustls owes the
/// peer), so whoever waits for the peer while doing something else, as the
/// admin page's feed does, asks this rather than drop a read. A read after
/// `true` may still wait for the rest of a record.
impl<T: Read + Write + ReadReady> ReadReady for TlsStream<T> {
    fn read_ready(&mut self) -> Result<bool, Self::Error> {
        Ok(self.taken < self.plain.len()
            || self.received > 0
            || self.peer_closed
            || self.io.read_ready().map_err(Error::Io)?)
    }
}

impl<T: Read + Write> Write for TlsStream<T> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        let n = buf.len().min(OUTGOING - OVERHEAD);
        self.send(&buf[..n]).await?;
        Ok(n)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        // Each write sends its record at once.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::server::tests::{client_config, server_config};
    use rustls::pki_types::ServerName;
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};

    /// A blocking socket as an async transport: enough on a thread of its own.
    struct Blocking(TcpStream);

    impl ErrorType for Blocking {
        type Error = ErrorKind;
    }

    impl Read for Blocking {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
            self.0.read(buf).map_err(|_| ErrorKind::Other)
        }
    }

    impl ReadReady for Blocking {
        fn read_ready(&mut self) -> Result<bool, ErrorKind> {
            self.0.set_nonblocking(true).map_err(|_| ErrorKind::Other)?;
            let ready = match self.0.peek(&mut [0]) {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => false,
                Err(_) => return Err(ErrorKind::Other),
            };
            self.0.set_nonblocking(false).map_err(|_| ErrorKind::Other)?;
            Ok(ready)
        }
    }

    impl Write for Blocking {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
            self.0.write(buf).map_err(|_| ErrorKind::Other)
        }

        async fn flush(&mut self) -> Result<(), ErrorKind> {
            self.0.flush().map_err(|_| ErrorKind::Other)
        }
    }

    /// A server on a thread answering each line with its length, until the
    /// client closes; a client from rustls's `ring` provider talks to it.
    #[test]
    fn a_stock_client_and_the_stream_talk_both_ways_and_close_cleanly() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut tls = TlsStream::new(Arc::new(server_config()), Blocking(socket), INCOMING).unwrap();
            embassy_futures::block_on(async {
                tls.handshake().await.unwrap();
                let mut got = Vec::new();
                let mut buf = [0; 700];
                loop {
                    let n = tls.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                    while let Some(end) = got.iter().position(|&b| b == b'\n') {
                        let reply = std::format!("{end}\n");
                        tls.write_all(reply.as_bytes()).await.unwrap();
                        // And a large reply, several records long.
                        tls.write_all(&alloc::vec![b'x'; 10_000]).await.unwrap();
                        got.drain(..=end);
                    }
                }
                tls.close().await.unwrap();
            });
        });

        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let conn = rustls::ClientConnection::new(Arc::new(client_config()), name).unwrap();
        let mut c = rustls::StreamOwned::new(conn, TcpStream::connect(addr).unwrap());
        for len in [0usize, 5, 3000, 20_000] {
            let mut line = alloc::vec![b'a'; len];
            line.push(b'\n');
            c.write_all(&line).unwrap();
            let mut reply = alloc::vec![0; std::format!("{len}\n").len() + 10_000];
            c.read_exact(&mut reply).unwrap();
            assert_eq!(&reply[..reply.len() - 10_000], std::format!("{len}\n").as_bytes());
        }
        c.conn.send_close_notify();
        c.flush().unwrap();
        let mut rest = Vec::new();
        c.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
        server.join().unwrap();
    }

    /// A chain as long as a public CA's, three certificates of 1.2 KB: the
    /// handshake's flight is longer than [`OUTGOING`], and goes out in
    /// several records.
    #[test]
    fn a_chain_longer_than_a_record_going_out_still_shakes_hands() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let config = Arc::new(crate::server::tests::server_config_padded(3 * 1200));
            let mut tls = TlsStream::new(config, Blocking(socket), INCOMING).unwrap();
            embassy_futures::block_on(async {
                tls.handshake().await.unwrap();
                tls.write_all(&alloc::vec![b'x'; 10_000]).await.unwrap();
                tls.close().await.unwrap();
            });
        });
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let conn = rustls::ClientConnection::new(Arc::new(client_config()), name).unwrap();
        let mut c = rustls::StreamOwned::new(conn, TcpStream::connect(addr).unwrap());
        let mut got = Vec::new();
        c.read_to_end(&mut got).unwrap();
        assert_eq!(got.len(), 10_000);
        server.join().unwrap();
    }

    /// The stream says when a read would not wait: not while the client is
    /// quiet, and once it has sent.
    #[test]
    fn the_stream_says_when_the_peer_has_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (quiet_tx, quiet_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut tls = TlsStream::new(Arc::new(server_config()), Blocking(socket), INCOMING).unwrap();
            embassy_futures::block_on(async {
                tls.handshake().await.unwrap();
                // The client's Finished may still be on its way: read it in.
                std::thread::sleep(std::time::Duration::from_millis(100));
                let quiet = !tls.read_ready().unwrap();
                quiet_tx.send(quiet).unwrap();
                while !tls.read_ready().unwrap() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                let mut buf = [0; 16];
                let n = tls.read(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], b"ping");
                tls.close().await.unwrap();
            });
        });
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let conn = rustls::ClientConnection::new(Arc::new(client_config()), name).unwrap();
        let mut c = rustls::StreamOwned::new(conn, TcpStream::connect(addr).unwrap());
        c.flush().unwrap();
        while c.conn.is_handshaking() {
            c.conn.complete_io(&mut c.sock).unwrap();
        }
        let quiet = quiet_rx.recv().unwrap();
        c.write_all(b"ping").unwrap();
        c.flush().unwrap();
        let mut rest = Vec::new();
        let _ = c.read_to_end(&mut rest);
        server.join().unwrap();
        assert!(quiet, "nothing sent yet, yet ready");
    }

    /// Half a record makes the stream ready, and a read then waits for the
    /// rest: whoever reads after `read_ready` bounds the read's time.
    #[test]
    fn half_a_record_is_ready_and_a_read_then_waits_for_the_rest() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut tls = TlsStream::new(Arc::new(server_config()), Blocking(socket), INCOMING).unwrap();
            embassy_futures::block_on(async {
                tls.handshake().await.unwrap();
                while !tls.read_ready().unwrap() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                tx.send("ready").unwrap();
                let mut buf = [0; 16];
                let read = tls.read(&mut buf).await;
                tx.send(if read.is_err() { "read failed" } else { "read returned" }).unwrap();
            });
        });
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let conn = rustls::ClientConnection::new(Arc::new(client_config()), name).unwrap();
        let mut c = rustls::StreamOwned::new(conn, TcpStream::connect(addr).unwrap());
        while c.conn.is_handshaking() {
            c.conn.complete_io(&mut c.sock).unwrap();
        }
        // An application record's header and a few of its bytes, no more.
        c.sock.write_all(&[0x17, 0x03, 0x03, 0x00, 0x40, 1, 2, 3]).unwrap();
        assert_eq!(rx.recv().unwrap(), "ready");
        let waited = rx.recv_timeout(std::time::Duration::from_millis(300));
        assert!(waited.is_err(), "the read came back on half a record: {waited:?}");
        c.sock.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(rx.recv().unwrap(), "read failed");
        server.join().unwrap();
    }

    /// A transport that gives `input`, at most 1000 bytes at a time, and
    /// keeps nothing of what it is sent.
    struct Given<'a>(&'a [u8]);

    impl ErrorType for Given<'_> {
        type Error = ErrorKind;
    }

    impl Read for Given<'_> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
            let n = buf.len().min(1000);
            std::io::Read::read(&mut self.0, &mut buf[..n]).map_err(|_| ErrorKind::Other)
        }
    }

    impl Write for Given<'_> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
            Ok(buf.len())
        }

        async fn flush(&mut self) -> Result<(), ErrorKind> {
            Ok(())
        }
    }

    #[test]
    fn a_hello_that_would_fill_the_heap_is_refused_before_rustls_sees_it() {
        use crate::server::hello::tests::{hello, names};
        for (n, refused) in [(5000, hello::Refused::TooLong), (1900, hello::Refused::TooMany)] {
            let input = hello(1, &[names(n)]);
            let mut tls = TlsStream::new(Arc::new(server_config()), Given(&input), INCOMING).unwrap();
            let ended = embassy_futures::block_on(tls.handshake());
            assert!(matches!(ended, Err(Error::Hello(r)) if r == refused), "{n} names: {ended:?}");
        }
    }

    #[test]
    fn a_record_behind_one_not_read_yet_waits_and_both_arrive_around_a_write() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut tls = TlsStream::new(Arc::new(server_config()), Blocking(socket), INCOMING).unwrap();
            embassy_futures::block_on(async {
                let mut got = alloc::vec![0; 5];
                tls.read_exact(&mut got).await.unwrap();
                for _ in 0..4 {
                    // Most of the first record is still held, the second
                    // received: a write opens no other record.
                    tls.write_all(b"reply").await.unwrap();
                    assert!(tls.plain.len() <= 1 << 14 && tls.plain.capacity() <= 1 << 14);
                }
                got.resize(16_384 + 200, 0);
                tls.read_exact(&mut got[5..]).await.unwrap();
                tls.write_all(b"done!").await.unwrap();
                got
            })
        });
        let name = ServerName::try_from("heatbus.example.test").unwrap();
        let conn = rustls::ClientConnection::new(Arc::new(client_config()), name).unwrap();
        let mut c = rustls::StreamOwned::new(conn, TcpStream::connect(addr).unwrap());
        let sent: Vec<u8> = (0..16_384 + 200).map(|i| u8::try_from(i % 251).unwrap()).collect();
        c.write_all(&sent[..16_384]).unwrap();
        c.write_all(&sent[16_384..]).unwrap();
        let mut replies = [0; 25];
        c.read_exact(&mut replies).unwrap();
        assert_eq!(&replies, b"replyreplyreplyreplydone!");
        assert_eq!(server.join().unwrap(), sent);
    }

    #[test]
    fn a_client_that_is_not_tls_ends_the_handshake_with_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut tls = TlsStream::new(Arc::new(server_config()), Blocking(socket), INCOMING).unwrap();
            embassy_futures::block_on(tls.handshake())
        });
        let mut plain = TcpStream::connect(addr).unwrap();
        plain.write_all(b"GET / HTTP/1.1\r\nHost: heatbus\r\n\r\n").unwrap();
        assert!(matches!(server.join().unwrap(), Err(Error::Tls(_))));
    }
}
