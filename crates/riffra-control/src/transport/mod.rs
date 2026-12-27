use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::LocalControlEndpoint;

/// Maximum encoded payload accepted for one local control frame.
///
/// Canonical sessions travel whole in session reads, mutation results, and
/// state events, and they embed every opaque plugin state. Sessions with many
/// sample-based instruments reach tens of MiB, so the bound only rejects
/// corrupt length prefixes rather than real projects.
pub const MAX_FRAME_SIZE: usize = 256 * 1024 * 1024;

/// Bytes of the little-endian payload length that precedes every frame.
const LENGTH_PREFIX_SIZE: usize = size_of::<u32>();

/// A stream that can carry framed control messages.
pub trait ReadWrite: Read + Write + Send + Sync {
    /// Clones the underlying OS stream so a separate owner can close it.
    fn try_clone_stream(&self) -> io::Result<Box<dyn ReadWrite>>;

    /// Interrupts a blocked read on the underlying local connection.
    fn close_stream(&self);

    /// Waits until the stream has bytes to read or `timeout` elapses.
    fn wait_readable(&self, timeout: Duration) -> io::Result<bool>;
}

#[cfg(unix)]
impl ReadWrite for std::os::unix::net::UnixStream {
    fn try_clone_stream(&self) -> io::Result<Box<dyn ReadWrite>> {
        Ok(Box::new(std::os::unix::net::UnixStream::try_clone(self)?))
    }

    fn close_stream(&self) {
        let _ = self.shutdown(std::net::Shutdown::Both);
    }

    fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
        use std::os::unix::io::AsRawFd;

        let milliseconds = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        let mut descriptor = libc::pollfd {
            fd: self.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: the descriptor is valid for the lifetime of `self`, and
        // `poll` writes only to the local `descriptor`.
        let ready = unsafe { libc::poll(&mut descriptor, 1, milliseconds) };
        if ready < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ready > 0)
    }
}

#[cfg(windows)]
impl ReadWrite for std::fs::File {
    fn try_clone_stream(&self) -> io::Result<Box<dyn ReadWrite>> {
        Ok(Box::new(std::fs::File::try_clone(self)?))
    }

    fn close_stream(&self) {
        // Windows named pipe reads here are synchronous, so the stream handle
        // cannot interrupt them. A blocked reader is interrupted through
        // [`cancel_synchronous_io`] on its own thread instead.
    }

    fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
        use std::os::windows::io::AsRawHandle;
        use std::time::Instant;
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;

        let deadline = Instant::now() + timeout;
        let mut interval = Duration::from_millis(1);
        loop {
            let mut available = 0_u32;
            // SAFETY: the handle is valid for the lifetime of `self`; a null
            // buffer with zero size only asks for the available byte count.
            let success = unsafe {
                PeekNamedPipe(
                    self.as_raw_handle() as _,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if success == 0 {
                return Err(io::Error::last_os_error());
            }
            if available > 0 {
                return Ok(true);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(remaining.min(interval));
            interval = (interval * 2).min(Duration::from_millis(10));
        }
    }
}

/// Errors raised by framing or local transport.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("control transport I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("control frame exceeds the {limit}-byte limit: {size} bytes")]
    FrameTooLarge { size: usize, limit: usize },
    #[error("control frame is not valid JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),
    #[error("control transport is unavailable on this platform")]
    UnsupportedPlatform,
}

/// Fills the length prefix reserved at the start of `frame` and sends it in one write.
fn write_prefixed_frame<W>(writer: &mut W, mut frame: Vec<u8>) -> Result<(), TransportError>
where
    W: Write + ?Sized,
{
    let payload_size = frame.len() - LENGTH_PREFIX_SIZE;
    check_frame_size(payload_size)?;
    frame[..LENGTH_PREFIX_SIZE].copy_from_slice(&(payload_size as u32).to_le_bytes());
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

/// Writes one length-prefixed raw payload frame.
///
/// # Errors
/// Returns the size limit or I/O error of the frame. Nothing is written
/// unless the payload fits within the frame size limit.
pub fn write_frame_payload<W>(writer: &mut W, payload: &[u8]) -> Result<(), TransportError>
where
    W: Write + ?Sized,
{
    let mut frame = vec![0; LENGTH_PREFIX_SIZE];
    frame.extend_from_slice(payload);
    write_prefixed_frame(writer, frame)
}

/// Writes one length-prefixed JSON frame.
///
/// # Errors
/// Returns the encoding, size limit, or I/O error of the frame. Nothing is
/// written unless the whole frame was encoded within the size limit.
pub fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<(), TransportError>
where
    W: Write + ?Sized,
    T: Serialize,
{
    let mut frame = vec![0; LENGTH_PREFIX_SIZE];
    serde_json::to_writer(&mut frame, value)?;
    write_prefixed_frame(writer, frame)
}

/// Reads the undecoded payload of one length-prefixed frame.
pub fn read_frame_payload<R>(reader: &mut R) -> Result<Vec<u8>, TransportError>
where
    R: Read + ?Sized,
{
    let mut length_bytes = [0; LENGTH_PREFIX_SIZE];
    reader.read_exact(&mut length_bytes)?;
    let size = u32::from_le_bytes(length_bytes) as usize;
    check_frame_size(size)?;
    let mut payload = vec![0; size];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

/// Reads one length-prefixed JSON frame.
pub fn read_frame<R, T>(reader: &mut R) -> Result<T, TransportError>
where
    R: Read + ?Sized,
    T: DeserializeOwned,
{
    Ok(serde_json::from_slice(&read_frame_payload(reader)?)?)
}

fn check_frame_size(size: usize) -> Result<(), TransportError> {
    if size > MAX_FRAME_SIZE {
        return Err(TransportError::FrameTooLarge {
            size,
            limit: MAX_FRAME_SIZE,
        });
    }
    Ok(())
}

/// Reads one length-prefixed JSON frame, giving up after `timeout`.
///
/// The stream is waited on for readability before the frame is read, so a
/// silent peer times out without a per-frame worker thread. A timed-out
/// connection is closed and must not be reused.
///
/// # Errors
/// Returns the framing error of the stream, or a timed-out I/O error when the
/// frame did not arrive within `timeout`.
pub fn read_frame_within<R, T>(stream: &mut R, timeout: Duration) -> Result<T, TransportError>
where
    R: ReadWrite + ?Sized,
    T: DeserializeOwned,
{
    let deadline = Instant::now() + timeout;
    let mut length_bytes = [0; LENGTH_PREFIX_SIZE];
    read_exact_before(stream, &mut length_bytes, deadline)?;
    let size = u32::from_le_bytes(length_bytes) as usize;
    check_frame_size(size)?;
    let mut payload = vec![0; size];
    read_exact_before(stream, &mut payload, deadline)?;
    Ok(serde_json::from_slice(&payload)?)
}

fn read_exact_before<R>(
    reader: &mut R,
    mut buffer: &mut [u8],
    deadline: Instant,
) -> Result<(), TransportError>
where
    R: ReadWrite + ?Sized,
{
    while !buffer.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !reader.wait_readable(remaining)? {
            reader.close_stream();
            return Err(TransportError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "control frame did not arrive within the command timeout",
            )));
        }
        let read = reader.read(buffer)?;
        if read == 0 {
            return Err(TransportError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "control stream ended inside a frame",
            )));
        }
        buffer = &mut buffer[read..];
    }
    Ok(())
}

/// Cancels the pending synchronous I/O of one reader thread.
#[cfg(windows)]
pub(crate) fn cancel_synchronous_io(thread: &std::thread::JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::CancelSynchronousIo;

    // SAFETY: the joinable thread keeps its handle valid, and cancelling that
    // thread's synchronous I/O has no preconditions beyond the handle.
    unsafe {
        let _ = CancelSynchronousIo(thread.as_raw_handle() as _);
    }
}

/// Connects to a host-local endpoint.
pub fn connect(endpoint: &LocalControlEndpoint) -> Result<Box<dyn ReadWrite>, TransportError> {
    match endpoint {
        #[cfg(windows)]
        LocalControlEndpoint::WindowsNamedPipe { name } => Ok(Box::new(windows::connect(name)?)),
        #[cfg(unix)]
        LocalControlEndpoint::UnixSocket { path } => {
            Ok(Box::new(std::os::unix::net::UnixStream::connect(path)?))
        }
        _ => Err(TransportError::UnsupportedPlatform),
    }
}

/// A platform-neutral listener for the local Host control endpoint.
pub enum LocalControlListener {
    #[cfg(windows)]
    Windows(NamedPipeListener),
    #[cfg(unix)]
    Unix(UnixDomainListener),
}

impl LocalControlListener {
    /// Binds the endpoint and removes an inactive stale Unix socket.
    pub fn bind(endpoint: &LocalControlEndpoint) -> Result<Self, TransportError> {
        match endpoint {
            #[cfg(windows)]
            LocalControlEndpoint::WindowsNamedPipe { name } => {
                Ok(Self::Windows(NamedPipeListener::bind(name)?))
            }
            #[cfg(unix)]
            LocalControlEndpoint::UnixSocket { path } => {
                Ok(Self::Unix(UnixDomainListener::bind(path)?))
            }
            _ => Err(TransportError::UnsupportedPlatform),
        }
    }

    /// Accepts the next local client.
    pub fn accept(&mut self) -> Result<Box<dyn ReadWrite>, TransportError> {
        match self {
            #[cfg(windows)]
            Self::Windows(listener) => Ok(Box::new(listener.accept()?)),
            #[cfg(unix)]
            Self::Unix(listener) => Ok(Box::new(listener.accept()?)),
        }
    }
}

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::NamedPipeListener;

#[cfg(unix)]
pub struct UnixDomainListener {
    listener: std::os::unix::net::UnixListener,
    path: PathBuf,
}

#[cfg(unix)]
impl UnixDomainListener {
    fn bind(path: &std::path::Path) -> io::Result<Self> {
        if path.exists() {
            match std::os::unix::net::UnixStream::connect(path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "Riffra Host control socket is already in use",
                    ));
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    std::fs::remove_file(path)?;
                }
                Err(error) => return Err(error),
            }
        }
        Self::prepare_socket_parent(path)?;
        let listener = std::os::unix::net::UnixListener::bind(path)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            listener,
            path: path.to_path_buf(),
        })
    }

    fn accept(&self) -> io::Result<std::os::unix::net::UnixStream> {
        self.listener.accept().map(|(stream, _)| stream)
    }

    fn prepare_socket_parent(path: &std::path::Path) -> io::Result<()> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Unix socket has no parent")
        })?;
        let existed = parent.exists();
        std::fs::create_dir_all(parent)?;
        use std::os::unix::fs::PermissionsExt;
        let private_name = parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name == "control" || name == "riffra" || name.starts_with("riffra-")
            });
        if !existed || private_name {
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for UnixDomainListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Instant;

    #[test]
    fn partial_reads_round_trip_one_frame() {
        let mut encoded = Cursor::new(Vec::new());
        write_frame(&mut encoded, &serde_json::json!({"request": 1})).unwrap();
        let mut bytes = encoded.into_inner();
        let split = bytes.len() / 2;
        let second = bytes.split_off(split);
        let mut reader = Chunks::new(vec![bytes, second]);

        let value: serde_json::Value = read_frame(&mut reader).unwrap();
        assert_eq!(value["request"], 1);
    }

    #[test]
    fn sequential_frames_are_read_in_order() {
        let mut encoded = Cursor::new(Vec::new());
        write_frame(&mut encoded, &serde_json::json!({"request": 1})).unwrap();
        write_frame(&mut encoded, &serde_json::json!({"request": 2})).unwrap();
        let mut reader = Cursor::new(encoded.into_inner());

        let first: serde_json::Value = read_frame(&mut reader).unwrap();
        let second: serde_json::Value = read_frame(&mut reader).unwrap();

        assert_eq!(first["request"], 1);
        assert_eq!(second["request"], 2);
    }

    #[test]
    fn frame_limit_is_inclusive() {
        assert!(check_frame_size(MAX_FRAME_SIZE).is_ok());
        assert!(matches!(
            check_frame_size(MAX_FRAME_SIZE + 1),
            Err(TransportError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn oversized_frame_is_rejected_before_allocation() {
        let size = (MAX_FRAME_SIZE as u32 + 1).to_le_bytes();
        let mut reader = Cursor::new(size);

        let error = read_frame::<_, serde_json::Value>(&mut reader).unwrap_err();
        assert!(matches!(error, TransportError::FrameTooLarge { .. }));
    }

    #[test]
    fn invalid_json_frame_is_rejected() {
        let mut reader = Cursor::new([1, 0, 0, 0, b'{']);

        let error = read_frame::<_, serde_json::Value>(&mut reader).unwrap_err();

        assert!(matches!(error, TransportError::InvalidJson(_)));
    }

    /// A stream whose reads block until [`Self::close_stream`] is called.
    struct GateStream {
        closed: Arc<(Mutex<bool>, Condvar)>,
    }

    impl GateStream {
        fn new() -> Self {
            Self {
                closed: Arc::new((Mutex::new(false), Condvar::new())),
            }
        }
    }

    impl Read for GateStream {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            let (lock, signal) = &*self.closed;
            let mut closed = lock.lock().expect("gate lock was poisoned");
            while !*closed {
                closed = signal.wait(closed).expect("gate lock was poisoned");
            }
            Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "stream was closed",
            ))
        }
    }

    impl Write for GateStream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl ReadWrite for GateStream {
        fn try_clone_stream(&self) -> io::Result<Box<dyn ReadWrite>> {
            Ok(Box::new(Self {
                closed: Arc::clone(&self.closed),
            }))
        }

        fn close_stream(&self) {
            let (lock, signal) = &*self.closed;
            *lock.lock().expect("gate lock was poisoned") = true;
            signal.notify_all();
        }

        fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
            std::thread::sleep(timeout);
            Ok(false)
        }
    }

    #[test]
    fn a_silent_peer_times_out_within_a_finite_deadline() {
        let mut stream = GateStream::new();
        let started = Instant::now();

        let error =
            read_frame_within::<_, serde_json::Value>(&mut stream, Duration::from_millis(200))
                .expect_err("must time out");

        assert!(
            matches!(&error, TransportError::Io(error) if error.kind() == io::ErrorKind::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    struct PartialFrameStream {
        bytes: Arc<Mutex<Vec<u8>>>,
        closed: Arc<(Mutex<bool>, Condvar)>,
    }

    impl PartialFrameStream {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                bytes: Arc::new(Mutex::new(bytes)),
                closed: Arc::new((Mutex::new(false), Condvar::new())),
            }
        }
    }

    impl Read for PartialFrameStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut bytes = self.bytes.lock().expect("partial bytes lock was poisoned");
            let amount = buffer.len().min(bytes.len());
            buffer[..amount].copy_from_slice(&bytes[..amount]);
            bytes.drain(..amount);
            Ok(amount)
        }
    }

    impl Write for PartialFrameStream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl ReadWrite for PartialFrameStream {
        fn try_clone_stream(&self) -> io::Result<Box<dyn ReadWrite>> {
            Ok(Box::new(Self {
                bytes: Arc::clone(&self.bytes),
                closed: Arc::clone(&self.closed),
            }))
        }

        fn close_stream(&self) {
            let (lock, signal) = &*self.closed;
            *lock.lock().expect("partial close lock was poisoned") = true;
            signal.notify_all();
        }

        fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
            let bytes = self.bytes.lock().expect("partial bytes lock was poisoned");
            if !bytes.is_empty() {
                return Ok(true);
            }
            let (lock, signal) = &*self.closed;
            let closed = lock.lock().expect("partial close lock was poisoned");
            let (closed, _) = signal
                .wait_timeout_while(closed, timeout, |closed| !*closed)
                .expect("partial close lock was poisoned");
            Ok(*closed)
        }
    }

    #[test]
    fn a_stalled_partial_frame_times_out_within_a_finite_deadline() {
        let mut stream = PartialFrameStream::new(vec![1, 0]);
        let started = Instant::now();

        let error =
            read_frame_within::<_, serde_json::Value>(&mut stream, Duration::from_millis(200))
                .expect_err("must time out");

        assert!(
            matches!(&error, TransportError::Io(error) if error.kind() == io::ErrorKind::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn unix_domain_socket_round_trips_and_reconnects() {
        let path = std::env::temp_dir().join(format!(
            "riffra-control-test-{}-{}.sock",
            std::process::id(),
            crate::new_instance_id()
        ));
        let endpoint = crate::LocalControlEndpoint::UnixSocket { path: path.clone() };
        let mut listener = LocalControlListener::bind(&endpoint).unwrap();
        let server = std::thread::spawn(move || {
            for expected in [1, 2] {
                let mut stream = listener.accept().unwrap();
                let request: serde_json::Value = read_frame(&mut stream).unwrap();
                assert_eq!(request["request"], expected);
                write_frame(&mut stream, &serde_json::json!({"request": expected})).unwrap();
            }
        });
        for expected in [1, 2] {
            let mut stream = connect(&endpoint).unwrap();
            write_frame(&mut stream, &serde_json::json!({"request": expected})).unwrap();
            let response: serde_json::Value = read_frame(&mut stream).unwrap();
            assert_eq!(response["request"], expected);
        }
        server.join().unwrap();
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn unix_domain_socket_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!(
            "riffra-control-permissions-{}-{}.sock",
            std::process::id(),
            crate::new_instance_id()
        ));
        let endpoint = crate::LocalControlEndpoint::UnixSocket { path: path.clone() };
        let listener = LocalControlListener::bind(&endpoint).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(listener);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn stale_unix_domain_socket_is_replaced() {
        let path = std::env::temp_dir().join(format!(
            "riffra-control-stale-{}-{}.sock",
            std::process::id(),
            crate::new_instance_id()
        ));
        let endpoint = crate::LocalControlEndpoint::UnixSocket { path: path.clone() };
        let stale = std::os::unix::net::UnixListener::bind(&path).unwrap();
        drop(stale);
        let second = LocalControlListener::bind(&endpoint).unwrap();
        drop(second);
    }

    struct Chunks {
        chunks: Vec<Vec<u8>>,
        offset: usize,
    }

    impl Chunks {
        fn new(chunks: Vec<Vec<u8>>) -> Self {
            Self { chunks, offset: 0 }
        }
    }

    impl Read for Chunks {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            while self.offset >= self.chunks.first().map_or(0, Vec::len) {
                if self.chunks.is_empty() {
                    return Ok(0);
                }
                self.chunks.remove(0);
                self.offset = 0;
            }
            let chunk = &self.chunks[0];
            let amount = buffer.len().min(chunk.len() - self.offset);
            buffer[..amount].copy_from_slice(&chunk[self.offset..self.offset + amount]);
            self.offset += amount;
            Ok(amount)
        }
    }
}
