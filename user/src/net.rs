use core::arch::asm;
use nova_abi::user::{
    TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_BUSY, TASK_CONNECTION_RESET,
    TASK_CONTROL_VECTOR, TASK_DENIED, TASK_NETWORK_ERROR, TASK_NETWORK_TIMEOUT,
    TASK_NETWORK_UNAVAILABLE, TASK_OK, TASK_TCP_CLOSE, TASK_TCP_CLOSED, TASK_TCP_EXCHANGE,
    TASK_TCP_FINISH, TASK_TCP_OPEN, TASK_TCP_READ, TASK_TCP_WRITE, TASK_UDP_EXCHANGE,
};

pub use nova_abi::user::{TCP_MAX_PAYLOAD, UDP_MAX_PAYLOAD};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkError {
    Denied,
    Unavailable,
    TimedOut,
    Device,
    Busy,
    BufferTooSmall,
    InvalidRequest,
    Unexpected(u64),
}

pub type UdpError = NetworkError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TcpError {
    Reset,
    Closed,
    Exchange(NetworkError),
}

/// Send a datagram to the boot console's configured peer and receive its reply.
/// The shell must grant access to this process at launch. On error the caller's
/// output buffer is left intact.
#[inline(never)]
pub fn exchange(input: &[u8], output: &mut [u8]) -> Result<usize, UdpError> {
    exchange_on_stack::<UDP_MAX_PAYLOAD>(TASK_UDP_EXCHANGE, input, output).map_err(exchange_error)
}

/// Exchange bytes with the selected TCP peer. This call half-closes the write
/// direction after the request and returns after the peer closes its reply.
#[inline(never)]
pub fn tcp_exchange(input: &[u8], output: &mut [u8]) -> Result<usize, TcpError> {
    exchange_on_stack::<TCP_MAX_PAYLOAD>(TASK_TCP_EXCHANGE, input, output).map_err(tcp_error)
}

fn tcp_error(status: u64) -> TcpError {
    match status {
        TASK_CONNECTION_RESET => TcpError::Reset,
        TASK_TCP_CLOSED => TcpError::Closed,
        _ => TcpError::Exchange(exchange_error(status)),
    }
}

fn exchange_error(status: u64) -> NetworkError {
    match status {
        TASK_BAD_ARGUMENT => NetworkError::InvalidRequest,
        TASK_DENIED => NetworkError::Denied,
        TASK_BUSY => NetworkError::Busy,
        TASK_NETWORK_UNAVAILABLE => NetworkError::Unavailable,
        TASK_NETWORK_TIMEOUT => NetworkError::TimedOut,
        TASK_NETWORK_ERROR => NetworkError::Device,
        TASK_BUFFER_TOO_SMALL => NetworkError::BufferTooSmall,
        other => NetworkError::Unexpected(other),
    }
}

fn exchange_on_stack<const LIMIT: usize>(
    operation: u64,
    input: &[u8],
    output: &mut [u8],
) -> Result<usize, u64> {
    if input.len() > LIMIT || output.len() > LIMIT {
        return Err(TASK_BAD_ARGUMENT);
    }
    let mut packet = [0; LIMIT];
    packet[..input.len()].copy_from_slice(input);
    let status: u64;
    let received: usize;
    // SAFETY: The bounded packet lives on the caller's stack. The interrupt
    // gate copies it synchronously and cannot access beyond the supplied extents.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") packet.as_mut_ptr(),
            in("rsi") input.len(),
            inlateout("rdx") output.len() => received,
            options(nostack, preserves_flags),
        );
    }
    match status {
        TASK_OK if received <= output.len() => {
            output[..received].copy_from_slice(&packet[..received]);
            Ok(received)
        }
        TASK_OK => Err(TASK_BAD_ARGUMENT),
        other => Err(other),
    }
}

/// One outgoing TCP connection to the endpoint chosen in the boot console.
/// The owning task must launch through `run-tcp`.
pub struct TcpStream {
    handle: u64,
}

impl TcpStream {
    pub fn connect() -> Result<Self, TcpError> {
        stream_call(TASK_TCP_OPEN, 0, &mut []).map(|handle| Self { handle })
    }

    /// Send a prefix of the supplied bytes and return the acknowledged count.
    pub fn write(&mut self, input: &[u8]) -> Result<usize, TcpError> {
        if input.is_empty() {
            return Ok(0);
        }
        let mut packet = [0; TCP_MAX_PAYLOAD];
        let count = input.len().min(packet.len());
        packet[..count].copy_from_slice(&input[..count]);
        let sent = self.write_packet(&mut packet[..count])?;
        if sent == 0 || sent > count {
            return Err(TcpError::Exchange(NetworkError::InvalidRequest));
        }
        Ok(sent)
    }

    /// Read a chunk into the caller's buffer. With a nonempty buffer zero
    /// marks peer EOF. A read timeout leaves the connection open for a retry.
    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, TcpError> {
        if output.is_empty() {
            return Ok(0);
        }
        let mut packet = [0; TCP_MAX_PAYLOAD];
        let capacity = output.len().min(packet.len());
        let received = self.read_packet(&mut packet[..capacity])?;
        if received > capacity {
            return Err(TcpError::Exchange(NetworkError::InvalidRequest));
        }
        output[..received].copy_from_slice(&packet[..received]);
        Ok(received)
    }

    /// Write directly from a nonempty buffer on the ABI stack.
    /// A caller running on a private application stack can use a reserved
    /// buffer in the initial ABI stack for this copy.
    pub fn write_packet(&mut self, packet: &mut [u8]) -> Result<usize, TcpError> {
        stream_call(TASK_TCP_WRITE, self.handle, packet).map(|count| count as usize)
    }

    /// Read directly into a nonempty buffer on the ABI stack.
    pub fn read_packet(&mut self, packet: &mut [u8]) -> Result<usize, TcpError> {
        stream_call(TASK_TCP_READ, self.handle, packet).map(|count| count as usize)
    }

    /// Send TCP FIN without closing the read direction.
    pub fn finish(&mut self) -> Result<(), TcpError> {
        stream_call(TASK_TCP_FINISH, self.handle, &mut []).map(|_| ())
    }

    pub fn close(mut self) -> Result<(), TcpError> {
        let handle = core::mem::replace(&mut self.handle, 0);
        stream_call(TASK_TCP_CLOSE, handle, &mut []).map(|_| ())
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        if self.handle != 0 {
            let _ = stream_call(TASK_TCP_CLOSE, self.handle, &mut []);
        }
    }
}

fn stream_call(operation: u64, handle: u64, packet: &mut [u8]) -> Result<u64, TcpError> {
    let status: u64;
    let value: u64;
    // SAFETY: The gate reads or writes only a validated extent in a private
    // stack buffer for data operations. Control operations ignore this pointer.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") packet.as_mut_ptr(),
            in("rsi") packet.len(),
            inlateout("rdx") handle => value,
            options(nostack, preserves_flags),
        );
    }
    if status == TASK_OK {
        Ok(value)
    } else {
        Err(tcp_error(status))
    }
}
