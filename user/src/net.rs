use core::arch::asm;
use nova_abi::user::{
    TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_CONNECTION_RESET, TASK_CONTROL_VECTOR,
    TASK_DENIED, TASK_NETWORK_ERROR, TASK_NETWORK_TIMEOUT, TASK_NETWORK_UNAVAILABLE, TASK_OK,
    TASK_TCP_EXCHANGE, TASK_UDP_EXCHANGE,
};

pub use nova_abi::user::{TCP_MAX_PAYLOAD, UDP_MAX_PAYLOAD};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkError {
    Denied,
    Unavailable,
    TimedOut,
    Device,
    BufferTooSmall,
    InvalidRequest,
    Unexpected(u64),
}

pub type UdpError = NetworkError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TcpError {
    Reset,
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
    exchange_on_stack::<TCP_MAX_PAYLOAD>(TASK_TCP_EXCHANGE, input, output).map_err(|status| {
        match status {
            TASK_CONNECTION_RESET => TcpError::Reset,
            _ => TcpError::Exchange(exchange_error(status)),
        }
    })
}

fn exchange_error(status: u64) -> NetworkError {
    match status {
        TASK_BAD_ARGUMENT => NetworkError::InvalidRequest,
        TASK_DENIED => NetworkError::Denied,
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
