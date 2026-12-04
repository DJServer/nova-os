use core::arch::asm;
use nova_abi::user::{
    TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_CONTROL_VECTOR, TASK_DENIED, TASK_NETWORK_ERROR,
    TASK_NETWORK_TIMEOUT, TASK_NETWORK_UNAVAILABLE, TASK_OK, TASK_UDP_EXCHANGE,
};

pub use nova_abi::user::UDP_MAX_PAYLOAD;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UdpError {
    Denied,
    Unavailable,
    TimedOut,
    Device,
    BufferTooSmall,
    InvalidRequest,
    Unexpected(u64),
}

/// Send a datagram to the boot console's configured peer and receive its reply.
/// The shell must grant access to this process at launch. On error the caller's
/// output buffer is left intact.
#[inline(never)]
pub fn exchange(input: &[u8], output: &mut [u8]) -> Result<usize, UdpError> {
    if input.len() > UDP_MAX_PAYLOAD || output.len() > UDP_MAX_PAYLOAD {
        return Err(UdpError::InvalidRequest);
    }
    let mut packet = [0; UDP_MAX_PAYLOAD];
    packet[..input.len()].copy_from_slice(input);
    let status: u64;
    let received: usize;
    // SAFETY: The bounded packet lives on the caller's stack. The interrupt
    // gate copies it synchronously and cannot access beyond the supplied extents.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_UDP_EXCHANGE => status,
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
        TASK_OK | TASK_BAD_ARGUMENT => Err(UdpError::InvalidRequest),
        TASK_DENIED => Err(UdpError::Denied),
        TASK_NETWORK_UNAVAILABLE => Err(UdpError::Unavailable),
        TASK_NETWORK_TIMEOUT => Err(UdpError::TimedOut),
        TASK_NETWORK_ERROR => Err(UdpError::Device),
        TASK_BUFFER_TOO_SMALL => Err(UdpError::BufferTooSmall),
        other => Err(UdpError::Unexpected(other)),
    }
}
