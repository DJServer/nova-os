use core::{
    net::SocketAddrV4,
    sync::atomic::{AtomicU16, Ordering},
};

use nova_abi::{
    net::{self, IPV4_HEADER, Ipv4, UDP, UDP_HEADER, dns},
    user::{
        TASK_BUFFER_TOO_SMALL, TASK_NETWORK_ERROR, TASK_NETWORK_TIMEOUT, TASK_NETWORK_UNAVAILABLE,
    },
};
use nova_hal::virtio_net::{QueueError, Queues};

use super::{
    Config,
    ipv4::{self, Lease},
};

const ETHERNET: usize = 14;
const EPHEMERAL_START: u16 = 49152;

// The synchronous BSP gate allocates one source port per exchange. The
// counter has no associated data to synchronize.
static NEXT_PORT: AtomicU16 = AtomicU16::new(0);

pub(in crate::console) fn exchange(
    config: Config,
    physical: Option<u64>,
    input: &[u8],
    output: &mut [u8],
) -> Result<usize, u64> {
    let lease = config.lease.ok_or(TASK_NETWORK_UNAVAILABLE)?;
    let peer = config
        .peer
        .filter(|peer| lease.next_hop(*peer.ip()).is_some())
        .ok_or(TASK_NETWORK_UNAVAILABLE)?;
    super::with_adapter(physical, |queues, mac| {
        // An old displayed lease is never enough to send UDP. Reacquire and
        // require the same binding before using the saved configuration.
        if ipv4::acquire(queues, mac)?.ok() != Some(lease) {
            return Ok(Err(TASK_NETWORK_UNAVAILABLE));
        }
        datagram(queues, mac, lease, peer, input, output)
    })
    .map_err(|_| TASK_NETWORK_ERROR)?
}

pub(super) fn datagram(
    queues: &mut Queues,
    mac: [u8; 6],
    lease: Lease,
    peer: SocketAddrV4,
    input: &[u8],
    output: &mut [u8],
) -> Result<Result<usize, u64>, QueueError> {
    let Some(next_hop) = lease.next_hop(*peer.ip()) else {
        return Ok(Err(TASK_NETWORK_UNAVAILABLE));
    };
    let Some(peer_mac) = super::resolve(queues, mac, lease.address, next_hop)? else {
        return Ok(Err(TASK_NETWORK_TIMEOUT));
    };
    let source_port = EPHEMERAL_START | (NEXT_PORT.fetch_add(1, Ordering::Relaxed) & 0x3fff);
    let mut frame = [0; ETHERNET + IPV4_HEADER + UDP_HEADER + dns::MAX_PACKET];
    let end = ETHERNET + IPV4_HEADER + UDP_HEADER + input.len();
    ipv4::ethernet_header(&mut frame, mac, peer_mac);
    let segment = net::ipv4_payload(&mut frame[ETHERNET..end], lease.address, *peer.ip(), UDP)
        .expect("bounded UDP message");
    segment[..2].copy_from_slice(&source_port.to_be_bytes());
    segment[2..4].copy_from_slice(&peer.port().to_be_bytes());
    let length = segment.len() as u16;
    segment[4..6].copy_from_slice(&length.to_be_bytes());
    segment[UDP_HEADER..].copy_from_slice(input);
    let sum = net::udp_checksum(lease.address, *peer.ip(), segment).expect("bounded UDP segment");
    let sum = if sum == 0 { u16::MAX } else { sum };
    segment[6..8].copy_from_slice(&sum.to_be_bytes());
    queues.transmit(&frame[..end.max(60)])?;

    let reply = super::wait_for(queues, |frame| {
        let header = frame.get(..ETHERNET)?;
        if header[..6] != mac || header[6..12] != peer_mac || header[12..14] != [8, 0] {
            return None;
        }
        let packet = Ipv4::parse(&frame[ETHERNET..])?;
        let datagram = packet.udp()?;
        if packet.source != *peer.ip()
            || packet.destination != lease.address
            || datagram.source != peer.port()
            || datagram.destination != source_port
        {
            return None;
        }
        let count = datagram.payload.len();
        if count > output.len() {
            return Some(Err(TASK_BUFFER_TOO_SMALL));
        }
        output[..count].copy_from_slice(datagram.payload);
        Some(Ok(count))
    })?;
    Ok(reply.unwrap_or(Err(TASK_NETWORK_TIMEOUT)))
}
