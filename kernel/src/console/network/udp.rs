use core::net::SocketAddrV4;

use nova_abi::{
    net::{self, IPV4_HEADER, Ipv4, UDP, UDP_HEADER, dns},
    user::{TASK_BUFFER_TOO_SMALL, TASK_NETWORK_TIMEOUT, TASK_NETWORK_UNAVAILABLE},
};
use nova_hal::{
    virtio_net::{QueueError, Queues},
    x86,
};

use super::{
    Config,
    ipv4::{self, Lease},
};

const ETHERNET: usize = 14;
const EPHEMERAL_START: u16 = 49152;

pub(in crate::console) fn exchange(
    config: Config,
    physical: Option<u64>,
    input: &[u8],
    output: &mut [u8],
) -> Result<usize, u64> {
    super::with_peer(config, physical, |queues, mac, lease, peer| {
        datagram(queues, mac, lease, peer, input, output, |_| true)
    })
}

/// Send one datagram from a random ephemeral port and wait for the reply.
///
/// Replies from the peer that `accept` rejects are skipped, so the caller can
/// require protocol-level identity, such as a DNS query ID, before a datagram
/// ends the wait.
pub(super) fn datagram(
    queues: &mut Queues,
    mac: [u8; 6],
    lease: Lease,
    peer: SocketAddrV4,
    input: &[u8],
    output: &mut [u8],
    accept: impl Fn(&[u8]) -> bool,
) -> Result<Result<usize, u64>, QueueError> {
    let Some(next_hop) = lease.next_hop(*peer.ip()) else {
        return Ok(Err(TASK_NETWORK_UNAVAILABLE));
    };
    let Some(peer_mac) = super::resolve(queues, mac, lease.address, next_hop)? else {
        return Ok(Err(TASK_NETWORK_TIMEOUT));
    };
    // An off-path sender must guess the port to inject a reply.
    let source_port = EPHEMERAL_START | (x86::connection_nonce() as u16 & 0x3fff);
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

    let reply = super::wait_for(queues, Some((mac, lease.address)), |frame| {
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
            || !accept(datagram.payload)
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
