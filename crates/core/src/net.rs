//! Product-wide network error classification and TCP connect.
//!
//! Two platform traps this module exists to close:
//!
//! 1. **Windows loopback refusal is slow.** Connecting to a closed
//!    `127.0.0.1`/`::1` port, Windows retransmits the SYN twice
//!    before surfacing `WSAECONNREFUSED` — about two seconds. Any
//!    caller timeout shorter than that (scanner probes use
//!    200–500 ms) expires first, so a *closed* port was reported as
//!    *timed out / filtered* on Windows while Linux reported it
//!    refused instantly. [`connect_timeout`] disables SYN
//!    retransmissions for loopback targets on Windows
//!    (`SIO_TCP_INITIAL_RTO` with the
//!    `TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS` sentinel, 254 — note
//!    0 means *default*, not none — the same approach libuv uses),
//!    so refusal arrives immediately and
//!    the caller's timeout means the same thing on every platform.
//!    Non-loopback targets keep the OS retransmission behaviour: on
//!    a real network a lost SYN is a real possibility, and disabling
//!    retries there would manufacture false "filtered" results.
//!
//! 2. **Error kinds and message text differ per platform.** The same
//!    refusal is `ConnectionRefused` / "Connection refused (os error
//!    111)" on Linux and `WSAECONNREFUSED` / "No connection could be
//!    made because the target machine actively refused it. (os error
//!    10061)" on Windows; a read deadline is `WouldBlock` on Unix and
//!    `TimedOut` on Windows. [`classify_io_error`] maps kind *and*
//!    raw OS code, and [`classify_error_text`] recognises both
//!    platforms' phrasings and `(os error N)` codes, so a monitor
//!    string produced on either OS classifies identically.

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// `TCP_INITIAL_RTO_DEFAULT_RTT` (mstcpip.h): system default RTT.
/// (65535 is `TCP_INITIAL_RTO_UNSPECIFIED_RTT`.)
#[cfg(windows)]
const TCP_INITIAL_RTO_DEFAULT_RTT: u16 = 0;
/// `TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS` (mstcpip.h). This is a
/// sentinel, not a count: 0 = default retransmissions, 255 =
/// unspecified, 254 = none. Passing 0 leaves the ~2 s Windows
/// loopback refusal stall fully in place.
#[cfg(windows)]
const TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS: u8 = 254;

/// Platform-independent class of a network I/O failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetErrorClass {
    /// Peer actively refused (closed port): host reachable,
    /// nothing listening. Never a timeout, never "filtered".
    Refused,
    /// Deadline expired with no answer (filtered port, host down,
    /// or a read/write that outlived its budget).
    Timeout,
    /// Non-blocking operation would block. For a socket with a
    /// read/write deadline on Unix this is how a timeout surfaces;
    /// callers that set a deadline treat it as [`Self::Timeout`].
    WouldBlock,
    /// Network/host unreachable (no route).
    Unreachable,
    /// Connection reset by peer.
    Reset,
    /// Connection aborted (locally or by peer).
    Aborted,
    /// Broken pipe / connection closed while writing.
    BrokenPipe,
    /// Socket not connected.
    NotConnected,
    /// Address already in use.
    AddrInUse,
    /// Address not available (e.g. bind/connect to a non-local IP).
    AddrNotAvailable,
    /// Permission denied (firewall policy, privileged port, …).
    PermissionDenied,
    /// Anything else.
    Other,
}

impl NetErrorClass {
    /// True when this class means "no answer within the budget"
    /// for a caller that set a deadline (Unix surfaces that as
    /// `WouldBlock`, Windows as `TimedOut`).
    pub fn is_timeout_like(self) -> bool {
        matches!(self, NetErrorClass::Timeout | NetErrorClass::WouldBlock)
    }
}

/// Raw OS error code → class. `windows` selects the Winsock table
/// (100xx) vs the Unix errno table; the tables are kept separate
/// because the same number means different things per platform.
/// Pure and platform-independent so both tables are unit-tested on
/// every CI OS.
fn class_from_raw_code(code: i32, windows: bool) -> Option<NetErrorClass> {
    use NetErrorClass as C;
    let class = if windows {
        match code {
            10061 => C::Refused,          // WSAECONNREFUSED
            10060 => C::Timeout,          // WSAETIMEDOUT
            10035 | 10036 | 10037 => C::WouldBlock, // WSAEWOULDBLOCK | WSAEINPROGRESS | WSAEALREADY
            10050 | 10051 | 10064 | 10065 => C::Unreachable, // WSAENETDOWN | WSAENETUNREACH | WSAEHOSTDOWN | WSAEHOSTUNREACH
            10052 | 10054 => C::Reset,    // WSAENETRESET | WSAECONNRESET
            10053 => C::Aborted,          // WSAECONNABORTED
            10058 => C::BrokenPipe,       // WSAESHUTDOWN (send after shutdown)
            10057 => C::NotConnected,     // WSAENOTCONN
            10048 => C::AddrInUse,        // WSAEADDRINUSE
            10049 => C::AddrNotAvailable, // WSAEADDRNOTAVAIL
            10013 => C::PermissionDenied, // WSAEACCES
            _ => return None,
        }
    } else {
        match code {
            111 | 61 => C::Refused,       // ECONNREFUSED (Linux | macOS/BSD)
            110 | 60 => C::Timeout,       // ETIMEDOUT (Linux | macOS/BSD)
            11 | 35 | 115 | 36 | 114 | 37 => C::WouldBlock, // EAGAIN/EWOULDBLOCK | EINPROGRESS | EALREADY
            100 | 50 | 101 | 51 | 112 | 64 | 113 | 65 => C::Unreachable, // ENETDOWN/ENETUNREACH/EHOSTDOWN/EHOSTUNREACH
            102 | 52 | 104 | 54 => C::Reset, // ENETRESET | ECONNRESET
            103 | 53 => C::Aborted,       // ECONNABORTED
            32 | 108 | 58 => C::BrokenPipe, // EPIPE | ESHUTDOWN
            107 | 57 => C::NotConnected,  // ENOTCONN
            98 | 48 => C::AddrInUse,      // EADDRINUSE
            99 | 49 => C::AddrNotAvailable, // EADDRNOTAVAIL
            13 | 1 => C::PermissionDenied, // EACCES | EPERM
            _ => return None,
        }
    };
    Some(class)
}

/// Classify an `io::Error` by raw OS code first (exact on both
/// platforms, including errors whose `ErrorKind` is a generic
/// bucket), then by `ErrorKind`.
/// Raw code table for *this* platform. The merged Unix table in
/// [`class_from_raw_code`] is only for reading recorded strings:
/// Linux and macOS reuse the same numbers for different errnos
/// (Linux 35=EDEADLK / 36=ENAMETOOLONG / 37=ENOLCK vs macOS
/// EAGAIN/EINPROGRESS/EALREADY), so classifying a live Linux error
/// through the merged table reported a deadlock as WouldBlock —
/// timeout-like — for deadline callers.
fn class_from_raw_code_platform(code: i32) -> Option<NetErrorClass> {
    use NetErrorClass as C;
    #[cfg(windows)]
    {
        return class_from_raw_code(code, true);
    }
    #[cfg(target_os = "linux")]
    {
        return Some(match code {
            111 => C::Refused,
            110 => C::Timeout,
            11 | 115 | 114 => C::WouldBlock,
            100 | 101 | 112 | 113 => C::Unreachable,
            102 | 104 => C::Reset,
            103 => C::Aborted,
            32 | 108 => C::BrokenPipe,
            107 => C::NotConnected,
            98 => C::AddrInUse,
            99 => C::AddrNotAvailable,
            13 | 1 => C::PermissionDenied,
            _ => return None,
        });
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        return Some(match code {
            61 => C::Refused,
            60 => C::Timeout,
            35 | 36 | 37 => C::WouldBlock,
            50 | 51 | 64 | 65 => C::Unreachable,
            52 | 54 => C::Reset,
            53 => C::Aborted,
            32 | 58 => C::BrokenPipe,
            57 => C::NotConnected,
            48 => C::AddrInUse,
            49 => C::AddrNotAvailable,
            13 | 1 => C::PermissionDenied,
            _ => return None,
        });
    }
    #[allow(unreachable_code)]
    class_from_raw_code(code, false)
}

pub fn classify_io_error(err: &io::Error) -> NetErrorClass {
    if let Some(code) = err.raw_os_error() {
        if let Some(class) = class_from_raw_code_platform(code) {
            return class;
        }
    }
    use io::ErrorKind as K;
    use NetErrorClass as C;
    match err.kind() {
        K::ConnectionRefused => C::Refused,
        K::TimedOut => C::Timeout,
        K::WouldBlock => C::WouldBlock,
        K::ConnectionReset => C::Reset,
        K::ConnectionAborted => C::Aborted,
        K::BrokenPipe => C::BrokenPipe,
        K::NotConnected => C::NotConnected,
        K::AddrInUse => C::AddrInUse,
        K::AddrNotAvailable => C::AddrNotAvailable,
        K::PermissionDenied => C::PermissionDenied,
        // Newer std kinds (stable since 1.83): match by name via
        // the raw-code path above on platforms that produce them;
        // anything unrecognised stays Other, never guessed.
        _ => C::Other,
    }
}

/// Classify an error *string* (monitor particles, wrapped transport
/// errors) from either platform. Recognises `(os error N)` codes
/// from both tables (Winsock codes are ≥10000, Unix errnos are
/// small, so a recorded string classifies the same wherever it is
/// read back) and both platforms' message phrasings. Returns
/// `None` when the text carries no recognisable network cause —
/// callers must not guess.
pub fn classify_error_text(text: &str) -> Option<NetErrorClass> {
    let lower = text.to_ascii_lowercase();
    // "(os error 10061)" / "(os error 111)": exact code wins.
    // Scan every occurrence: a wrapper may embed a junk or
    // unknown "(os error ...)" before the real one, and stopping
    // at the first hid the recognisable code.
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("os error ") {
        let pos = search_from + rel + "os error ".len();
        let digits: String = lower[pos..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(code) = digits.parse::<i32>() {
            let windows = code >= 10_000;
            if let Some(class) = class_from_raw_code(code, windows) {
                return Some(class);
            }
        }
        search_from = pos;
    }
    // Word-bounded phrase check: "timeout_ms=5000" is config text
    // and "refused its" is not the Winsock refusal phrase.
    let bounded = |phrase: &str| -> bool {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(phrase) {
            let start = from + rel;
            let end = start + phrase.len();
            let before_ok = start == 0
                || !matches!(lower.as_bytes()[start - 1],
                    b'a'..=b'z' | b'0'..=b'9' | b'_');
            let after_ok = end >= lower.len()
                || !matches!(lower.as_bytes()[end],
                    b'a'..=b'z' | b'0'..=b'9' | b'_');
            if before_ok && after_ok {
                return true;
            }
            from = start + 1;
        }
        false
    };
    use NetErrorClass as C;
    // Refusal first: the Windows phrasing contains neither
    // "connection refused" nor "timed out", and must never fall
    // through to a generic bucket.
    if lower.contains("actively refused")
        || lower.contains("connection refused")
        || bounded("refused it")
    {
        return Some(C::Refused);
    }
    if lower.contains("timed out")
        || bounded("timeout")
        || lower.contains("did not properly respond")
        || lower.contains("failed to respond")
        || lower.contains("deadline exceeded")
    {
        return Some(C::Timeout);
    }
    if lower.contains("would block")
        || lower.contains("temporarily unavailable")
        || lower.contains("could not be completed immediately")
        || lower.contains("operation now in progress")
        || lower.contains("already in progress")
    {
        return Some(C::WouldBlock);
    }
    if lower.contains("network is unreachable")
        || lower.contains("no route to host")
        || lower.contains("host is unreachable")
        || lower.contains("network unreachable")
        || lower.contains("unreachable network")
        || lower.contains("unreachable host")
        || lower.contains("destination host was down")
        || lower.contains("encountered a dead network")
    {
        return Some(C::Unreachable);
    }
    if lower.contains("connection reset")
        || lower.contains("forcibly closed")
        || lower.contains("connection has been broken")
    {
        return Some(C::Reset);
    }
    if lower.contains("connection aborted") || lower.contains("software caused connection abort") {
        return Some(C::Aborted);
    }
    if lower.contains("broken pipe") || lower.contains("already been shut down") {
        return Some(C::BrokenPipe);
    }
    if lower.contains("socket is not connected")
        || lower.contains("transport endpoint is not connected")
    {
        return Some(C::NotConnected);
    }
    if lower.contains("only one usage of each socket address")
        || lower.contains("address already in use")
    {
        return Some(C::AddrInUse);
    }
    if lower.contains("requested address is not valid")
        || lower.contains("cannot assign requested address")
    {
        return Some(C::AddrNotAvailable);
    }
    if lower.contains("forbidden by its access permissions")
        || lower.contains("permission denied")
    {
        return Some(C::PermissionDenied);
    }
    None
}

/// True when an error *string* is a deadline expiry on either
/// platform — including the Windows `WSAETIMEDOUT` (os error
/// 10060) phrasing, which contains neither "timed out" nor
/// "timeout" ("…the connected party did not properly respond
/// after a period of time…"). String classifiers must use this
/// instead of hand-rolled `contains("timeout")` checks, which
/// misfile every Windows timeout as a generic network error.
pub fn is_timeout_error_text(text: &str) -> bool {
    classify_error_text(text).is_some_and(|class| class.is_timeout_like())
}

/// Connect with a timeout, with identical semantics on every
/// platform: a closed loopback port is `ConnectionRefused`
/// immediately (see module docs for the Windows SYN-retransmission
/// trap), a silent target is `TimedOut` after `timeout`.
pub fn connect_timeout(addr: &SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    #[cfg(windows)]
    {
        // Mapped/embedded loopback (::ffff:127.0.0.1) stalls the
        // same way; std is_loopback misses those spellings.
        if crate::egress::is_loopback_ip(addr.ip()) {
            return win::connect_loopback_no_syn_retries(addr, timeout);
        }
    }
    TcpStream::connect_timeout(addr, timeout)
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io;
    use std::net::{IpAddr, SocketAddr, TcpStream};
    use std::os::windows::io::FromRawSocket;
    use std::sync::Once;
    use std::time::Duration;

    type Socket = usize;
    const INVALID_SOCKET: Socket = !0;
    const AF_INET: i32 = 2;
    const AF_INET6: i32 = 23;
    const SOCK_STREAM: i32 = 1;
    const IPPROTO_TCP: i32 = 6;
    const SOL_SOCKET: i32 = 0xffff;
    const SO_ERROR: i32 = 0x1007;
    const FIONBIO: i32 = 0x8004_667e_u32 as i32;
    const SIO_TCP_INITIAL_RTO: u32 = 0x9800_0011;
    const WSAEWOULDBLOCK: i32 = 10035;

    #[repr(C)]
    struct TcpInitialRtoParameters {
        /// TCP_INITIAL_RTO_DEFAULT_RTT (0): keep the system RTO.
        rtt: u16,
        /// TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS (254, a sentinel;
        /// 0 would mean the default retransmission count).
        max_syn_retransmissions: u8,
        /// Explicit padding to the C struct's 4-byte size, zeroed
        /// like libuv's memset instead of left as garbage.
        reserved: u8,
    }

    #[repr(C)]
    struct FdSet {
        count: u32,
        array: [Socket; 64],
    }

    #[repr(C)]
    struct Timeval {
        sec: i32,
        usec: i32,
    }

    #[repr(C)]
    struct SockaddrIn {
        family: u16,
        port: u16, // network byte order
        addr: [u8; 4],
        zero: [u8; 8],
    }

    #[repr(C)]
    struct SockaddrIn6 {
        family: u16,
        port: u16, // network byte order
        flowinfo: u32,
        addr: [u8; 16],
        scope_id: u32,
    }

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAStartup(version: u16, data: *mut u8) -> i32;
        fn WSAGetLastError() -> i32;
        fn socket(af: i32, ty: i32, protocol: i32) -> Socket;
        fn closesocket(s: Socket) -> i32;
        fn connect(s: Socket, addr: *const c_void, len: i32) -> i32;
        fn ioctlsocket(s: Socket, cmd: i32, arg: *mut u32) -> i32;
        fn WSAIoctl(
            s: Socket,
            code: u32,
            in_buf: *const c_void,
            in_len: u32,
            out_buf: *mut c_void,
            out_len: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
            completion: *mut c_void,
        ) -> i32;
        fn select(
            nfds: i32,
            read: *mut FdSet,
            write: *mut FdSet,
            except: *mut FdSet,
            timeout: *const Timeval,
        ) -> i32;
        fn getsockopt(s: Socket, level: i32, name: i32, val: *mut c_void, len: *mut i32) -> i32;
    }

    fn ensure_winsock() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            // WSADATA is 408 bytes on 64-bit; over-allocate.
            let mut data = [0u8; 512];
            unsafe {
                let _ = WSAStartup(0x0202, data.as_mut_ptr());
            }
        });
    }

    fn last_error() -> io::Error {
        io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
    }

    pub fn connect_loopback_no_syn_retries(
        addr: &SocketAddr,
        timeout: Duration,
    ) -> io::Result<TcpStream> {
        ensure_winsock();
        let (family, sockaddr, sockaddr_len): (i32, Vec<u8>, i32) = match addr.ip() {
            IpAddr::V4(ip) => {
                let sa = SockaddrIn {
                    family: AF_INET as u16,
                    port: addr.port().to_be(),
                    addr: ip.octets(),
                    zero: [0; 8],
                };
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        &sa as *const SockaddrIn as *const u8,
                        std::mem::size_of::<SockaddrIn>(),
                    )
                }
                .to_vec();
                (AF_INET, bytes, std::mem::size_of::<SockaddrIn>() as i32)
            }
            IpAddr::V6(ip) => {
                let sa = SockaddrIn6 {
                    family: AF_INET6 as u16,
                    port: addr.port().to_be(),
                    flowinfo: 0,
                    addr: ip.octets(),
                    scope_id: 0,
                };
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        &sa as *const SockaddrIn6 as *const u8,
                        std::mem::size_of::<SockaddrIn6>(),
                    )
                }
                .to_vec();
                (AF_INET6, bytes, std::mem::size_of::<SockaddrIn6>() as i32)
            }
        };

        unsafe {
            let sock = socket(family, SOCK_STREAM, IPPROTO_TCP);
            if sock == INVALID_SOCKET {
                return Err(last_error());
            }
            // The whole point: no SYN retransmissions, so a closed
            // loopback port refuses at once instead of after ~2 s.
            // Best-effort (Windows 10 1703+): if the ioctl is
            // refused the connect still works, only slower.
            let params = TcpInitialRtoParameters {
                rtt: super::TCP_INITIAL_RTO_DEFAULT_RTT,
                max_syn_retransmissions:
                    super::TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS,
                reserved: 0,
            };
            let mut returned: u32 = 0;
            let _ = WSAIoctl(
                sock,
                SIO_TCP_INITIAL_RTO,
                &params as *const TcpInitialRtoParameters as *const c_void,
                std::mem::size_of::<TcpInitialRtoParameters>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            // Non-blocking connect + select so the caller timeout
            // bounds the wait exactly (std connect_timeout shape).
            let mut nonblocking: u32 = 1;
            if ioctlsocket(sock, FIONBIO, &mut nonblocking) != 0 {
                let e = last_error();
                closesocket(sock);
                return Err(e);
            }
            let rc = connect(sock, sockaddr.as_ptr() as *const c_void, sockaddr_len);
            if rc != 0 {
                let err = WSAGetLastError();
                if err != WSAEWOULDBLOCK {
                    closesocket(sock);
                    return Err(io::Error::from_raw_os_error(err));
                }
                let mut write_set = FdSet { count: 1, array: [0; 64] };
                write_set.array[0] = sock;
                let mut except_set = FdSet { count: 1, array: [0; 64] };
                except_set.array[0] = sock;
                let tv = Timeval {
                    sec: timeout.as_secs().min(i32::MAX as u64) as i32,
                    usec: timeout.subsec_micros() as i32,
                };
                let ready = select(
                    0,
                    std::ptr::null_mut(),
                    &mut write_set,
                    &mut except_set,
                    &tv,
                );
                if ready == 0 {
                    closesocket(sock);
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "connection timed out",
                    ));
                }
                if ready < 0 {
                    let e = last_error();
                    closesocket(sock);
                    return Err(e);
                }
                // Writable or exception: SO_ERROR carries the exact
                // outcome (0 = connected, 10061 = refused, …).
                let mut so_error: i32 = 0;
                let mut len: i32 = std::mem::size_of::<i32>() as i32;
                if getsockopt(
                    sock,
                    SOL_SOCKET,
                    SO_ERROR,
                    &mut so_error as *mut i32 as *mut c_void,
                    &mut len,
                ) != 0
                {
                    let e = last_error();
                    closesocket(sock);
                    return Err(e);
                }
                if so_error != 0 {
                    closesocket(sock);
                    return Err(io::Error::from_raw_os_error(so_error));
                }
            }
            // Back to blocking mode: callers set their own
            // read/write timeouts on the returned stream.
            let mut blocking: u32 = 0;
            if ioctlsocket(sock, FIONBIO, &mut blocking) != 0 {
                let e = last_error();
                closesocket(sock);
                return Err(e);
            }
            Ok(TcpStream::from_raw_socket(sock as std::os::windows::io::RawSocket))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    #[test]
    fn raw_code_tables_both_platforms() {
        use NetErrorClass as C;
        // Winsock.
        assert_eq!(class_from_raw_code(10061, true), Some(C::Refused));
        assert_eq!(class_from_raw_code(10060, true), Some(C::Timeout));
        assert_eq!(class_from_raw_code(10035, true), Some(C::WouldBlock));
        assert_eq!(class_from_raw_code(10051, true), Some(C::Unreachable));
        assert_eq!(class_from_raw_code(10065, true), Some(C::Unreachable));
        assert_eq!(class_from_raw_code(10054, true), Some(C::Reset));
        assert_eq!(class_from_raw_code(10053, true), Some(C::Aborted));
        assert_eq!(class_from_raw_code(10036, true), Some(C::WouldBlock));
        assert_eq!(class_from_raw_code(10037, true), Some(C::WouldBlock));
        assert_eq!(class_from_raw_code(10050, true), Some(C::Unreachable));
        assert_eq!(class_from_raw_code(10064, true), Some(C::Unreachable));
        assert_eq!(class_from_raw_code(10052, true), Some(C::Reset));
        assert_eq!(class_from_raw_code(10048, true), Some(C::AddrInUse));
        assert_eq!(class_from_raw_code(10049, true), Some(C::AddrNotAvailable));
        assert_eq!(class_from_raw_code(10057, true), Some(C::NotConnected));
        assert_eq!(class_from_raw_code(10058, true), Some(C::BrokenPipe));
        assert_eq!(class_from_raw_code(10013, true), Some(C::PermissionDenied));
        // Unix (Linux + macOS/BSD spellings).
        assert_eq!(class_from_raw_code(111, false), Some(C::Refused));
        assert_eq!(class_from_raw_code(61, false), Some(C::Refused));
        assert_eq!(class_from_raw_code(110, false), Some(C::Timeout));
        assert_eq!(class_from_raw_code(11, false), Some(C::WouldBlock));
        assert_eq!(class_from_raw_code(101, false), Some(C::Unreachable));
        assert_eq!(class_from_raw_code(104, false), Some(C::Reset));
        assert_eq!(class_from_raw_code(9999, true), None);
        assert_eq!(class_from_raw_code(9999, false), None);
    }

    #[test]
    fn error_text_both_platforms() {
        use NetErrorClass as C;
        // Windows phrasings (the exact strings Winsock produces).
        assert_eq!(
            classify_error_text(
                "connect 127.0.0.1:9: No connection could be made because the target \
                 machine actively refused it. (os error 10061)"
            ),
            Some(C::Refused)
        );
        assert_eq!(
            classify_error_text(
                "A connection attempt failed because the connected party did not \
                 properly respond after a period of time (os error 10060)"
            ),
            Some(C::Timeout)
        );
        assert_eq!(
            classify_error_text("An existing connection was forcibly closed by the remote host. (os error 10054)"),
            Some(C::Reset)
        );
        // Unix phrasings.
        assert_eq!(
            classify_error_text("connect 127.0.0.1:9: Connection refused (os error 111)"),
            Some(C::Refused)
        );
        assert_eq!(
            classify_error_text("Connection timed out (os error 110)"),
            Some(C::Timeout)
        );
        assert_eq!(
            classify_error_text("Resource temporarily unavailable (os error 11)"),
            Some(C::WouldBlock)
        );
        assert_eq!(classify_error_text("dns example.af: no addresses"), None);
        // Windows phrasings with the "(os error N)" suffix stripped
        // by a wrapper: the phrase alone must still classify. The
        // WSAETIMEDOUT sentence contains neither "timed out" nor
        // "timeout" — the exact trap that filed a Windows DNS UDP
        // recv deadline as a generic network error.
        let wsaetimedout = "recv 127.0.0.1:53: A connection attempt failed because the \
             connected party did not properly respond after a period of time, or \
             established connection failed because connected host has failed to respond.";
        assert_eq!(classify_error_text(wsaetimedout), Some(C::Timeout));
        assert!(is_timeout_error_text(wsaetimedout));
        assert!(is_timeout_error_text(&format!("{wsaetimedout} (os error 10060)")));
        assert!(!is_timeout_error_text(
            "No connection could be made because the target machine actively refused it. (os error 10061)"
        ));
        assert_eq!(
            classify_error_text(
                "A non-blocking socket operation could not be completed immediately."
            ),
            Some(C::WouldBlock)
        );
        assert_eq!(
            classify_error_text("A socket operation was attempted to an unreachable network."),
            Some(C::Unreachable)
        );
        assert_eq!(
            classify_error_text("A socket operation was attempted to an unreachable host."),
            Some(C::Unreachable)
        );
        assert_eq!(
            classify_error_text(
                "A socket operation failed because the destination host was down."
            ),
            Some(C::Unreachable)
        );
        assert_eq!(
            classify_error_text(
                "The connection has been broken due to keep-alive activity detecting \
                 a failure while the operation was in progress."
            ),
            Some(C::Reset)
        );
        assert_eq!(
            classify_error_text(
                "Only one usage of each socket address (protocol/network address/port) \
                 is normally permitted."
            ),
            Some(C::AddrInUse)
        );
        assert_eq!(
            classify_error_text("The requested address is not valid in its context."),
            Some(C::AddrNotAvailable)
        );
        assert_eq!(
            classify_error_text(
                "An attempt was made to access a socket in a way forbidden by its \
                 access permissions."
            ),
            Some(C::PermissionDenied)
        );
    }

    #[test]
    fn io_error_kinds() {
        use NetErrorClass as C;
        assert_eq!(
            classify_io_error(&io::Error::new(io::ErrorKind::ConnectionRefused, "x")),
            C::Refused
        );
        assert_eq!(
            classify_io_error(&io::Error::new(io::ErrorKind::TimedOut, "x")),
            C::Timeout
        );
        assert!(C::WouldBlock.is_timeout_like() && C::Timeout.is_timeout_like());
        assert!(!C::Refused.is_timeout_like());
    }

    #[test]
    fn closed_loopback_is_refused_within_short_timeout() {
        // The Windows CI failure this fixes: a 500 ms probe of a
        // closed localhost port must classify Refused, not Timeout,
        // on every platform.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let started = Instant::now();
        let err = connect_timeout(&addr, Duration::from_millis(500)).unwrap_err();
        assert_eq!(classify_io_error(&err), NetErrorClass::Refused, "{err}");
        assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused, "{err}");
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn open_loopback_connects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stream = connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), addr);
    }
}
