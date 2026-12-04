use core::{
    fmt::{self, Write},
    hint::spin_loop,
    ops::Range,
};

use nova_hal::virtio_net::{self, DmaMemory, FRAME_CAPACITY, QueueError, Queues};

const GUEST: [u8; 4] = [10, 0, 2, 15];
const GATEWAY: [u8; 4] = [10, 0, 2, 2];
const ARP_ETHERNET_IPV4: [u8; 8] = [0x08, 0x06, 0, 1, 0x08, 0, 6, 4];
const REQUEST: [u8; 2] = [0, 1];
const REPLY: [u8; 2] = [0, 2];
const RECEIVE_BUDGET: usize = 2_000_000;

// Only the BSP's boot console hands this reserved storage to Virtio. It remains
// mapped and out of the general allocator even if the device cannot reset.
static mut DMA: DmaMemory = DmaMemory::ZEROED;

pub fn dma_physical(kernel: &Range<u64>) -> Option<u64> {
    crate::paging::kernel_data_physical(
        kernel,
        (&raw mut DMA).addr() as u64,
        size_of::<DmaMemory>(),
    )
}

pub(super) fn probe(terminal: &mut impl Write, physical: Option<u64>) -> fmt::Result {
    // SAFETY: This is the boot console on the BSP. It exclusively owns PC I/O
    // and DMA, with all tasks retired and interrupts masked.
    let adapter = match unsafe { virtio_net::probe() } {
        Ok(Some(adapter)) => adapter,
        Ok(None) => return terminal.write_str("Virtio net: adapter not found.\r\n"),
        Err(error) => return write!(terminal, "Virtio net: adapter unavailable ({error:?}).\r\n"),
    };
    let Some(physical) = physical else {
        return terminal.write_str("Virtio net: DMA memory unavailable.\r\n");
    };
    // SAFETY: The kernel mapping validated the same contiguous reserved region.
    // Only this synchronous console command can use it.
    let result = unsafe {
        adapter.with_queues(&raw mut DMA, physical, |queues| {
            // Exercise a second descriptor cycle while both queues are live.
            if exchange(queues, adapter.mac)?.is_none() {
                return Ok(None);
            }
            exchange(queues, adapter.mac)
        })
    };
    match result {
        Ok(Some([a, b, c, d, e, f])) => write!(
            terminal,
            "Virtio net: two ARP replies from 10.0.2.2 at {a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}.\r\n"
        ),
        Ok(None) => terminal.write_str("Virtio net: ARP reply timed out.\r\n"),
        Err(error) => write!(terminal, "Virtio net: queue error ({error:?}).\r\n"),
    }
}

fn exchange(queues: &mut Queues, mac: [u8; 6]) -> Result<Option<[u8; 6]>, QueueError> {
    let mut request = [0; 60];
    request[..6].fill(0xff);
    request[6..12].copy_from_slice(&mac);
    request[12..20].copy_from_slice(&ARP_ETHERNET_IPV4);
    request[20..22].copy_from_slice(&REQUEST);
    request[22..28].copy_from_slice(&mac);
    request[28..32].copy_from_slice(&GUEST);
    request[38..42].copy_from_slice(&GATEWAY);
    queues.transmit(&request)?;
    let mut response = [0; FRAME_CAPACITY];
    for _ in 0..RECEIVE_BUDGET {
        if let Some(length) = queues.receive(&mut response)?
            && let Some(peer) = gateway_reply(&response[..length], mac)
        {
            return Ok(Some(peer));
        }
        spin_loop();
    }
    Ok(None)
}

fn gateway_reply(frame: &[u8], mac: [u8; 6]) -> Option<[u8; 6]> {
    let frame = frame.get(..42)?;
    let sender: [u8; 6] = frame[22..28].try_into().ok()?;
    (frame[..6] == mac
        && frame[6..12] == sender
        && sender != [0; 6]
        && sender[0] & 1 == 0
        && frame[12..20] == ARP_ETHERNET_IPV4
        && frame[20..22] == REPLY
        && frame[28..32] == GATEWAY
        && frame[32..38] == mac
        && frame[38..42] == GUEST)
        .then_some(sender)
}
