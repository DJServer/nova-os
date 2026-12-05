use core::{
    net::SocketAddrV4,
    sync::atomic::{AtomicU32, Ordering},
};

use nova_abi::{
    net::{
        self, IPV4_HEADER, Ipv4,
        tcp::{self, ACK, FIN, Header, PSH, RST, SYN, Segment},
    },
    user::{
        TASK_BUFFER_TOO_SMALL, TASK_CONNECTION_RESET, TASK_NETWORK_TIMEOUT,
        TASK_NETWORK_UNAVAILABLE, TCP_MAX_PAYLOAD,
    },
};
use nova_hal::{
    virtio_net::{QueueError, Queues},
    x86,
};

use super::{
    Config,
    ipv4::{self, Lease},
};

mod stream;

pub(crate) use stream::Stream;

const ETHERNET: usize = 14;
const ATTEMPTS: usize = 3;
const EVENTS_PER_ATTEMPT: usize = 24;
const RECEIVE_WINDOW: u16 = TCP_MAX_PAYLOAD as u16 + 1;

// The synchronous BSP trap consumes one connection identifier at a time.
static NEXT_CONNECTION: AtomicU32 = AtomicU32::new(0);

pub(in crate::console) fn exchange(
    config: Config,
    physical: Option<u64>,
    input: &[u8],
    output: &mut [u8],
) -> Result<usize, u64> {
    super::with_peer(config, physical, |queues, mac, lease, peer| {
        conversation(queues, mac, lease, peer, input, output)
    })
}

fn conversation(
    queues: &mut Queues,
    mac: [u8; 6],
    lease: Lease,
    peer: SocketAddrV4,
    input: &[u8],
    output: &mut [u8],
) -> Result<Result<usize, u64>, QueueError> {
    let connected = match connect(queues, mac, lease, peer)? {
        Ok(connected) => connected,
        Err(status) => return Ok(Err(status)),
    };
    let Handshake {
        link,
        initial,
        reply,
    } = connected;
    let mut state = Connection {
        link,
        start: initial.wrapping_add(1),
        acked: 0,
        receive_next: reply.sequence.wrapping_add(1),
        received: 0,
        peer_closed: false,
    };
    state.acknowledge(queues, 0)?;
    let result = if input.len() > usize::from(reply.mss.unwrap_or(536).min(reply.window)) {
        Ok(Err(TASK_BUFFER_TOO_SMALL))
    } else {
        state.exchange(queues, input, output)
    };
    if !matches!(result, Ok(Ok(_)) | Ok(Err(TASK_CONNECTION_RESET))) {
        // Bound the lifetime of a peer connection when a call fails locally.
        let _ = state.link.send(
            queues,
            state.link.header(
                state.start.wrapping_add(state.acked as u32),
                state.receive_next,
                RST | ACK,
                0,
            ),
            &[],
        );
    }
    result
}

struct Handshake {
    link: Link,
    initial: u32,
    reply: Header,
}

fn connect(
    queues: &mut Queues,
    mac: [u8; 6],
    lease: Lease,
    peer: SocketAddrV4,
) -> Result<Result<Handshake, u64>, QueueError> {
    let Some(hop) = lease.next_hop(*peer.ip()) else {
        return Ok(Err(TASK_NETWORK_UNAVAILABLE));
    };
    let Some(peer_mac) = super::resolve(queues, mac, lease.address, hop)? else {
        return Ok(Err(TASK_NETWORK_TIMEOUT));
    };
    let id = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let link = Link {
        local: SocketAddrV4::new(lease.address, 49152 | (id as u16 & 0x3fff)),
        peer,
        mac,
        peer_mac,
    };
    let initial = x86::connection_nonce().wrapping_add(id.rotate_left(16));
    let Some(reply) = link.open(queues, initial)? else {
        return Ok(Err(TASK_NETWORK_TIMEOUT));
    };
    if reply.flags & RST != 0 {
        return Ok(Err(TASK_CONNECTION_RESET));
    }
    Ok(Ok(Handshake {
        link,
        initial,
        reply,
    }))
}

struct Connection {
    link: Link,
    start: u32,
    acked: usize,
    receive_next: u32,
    received: usize,
    peer_closed: bool,
}

impl Connection {
    fn acknowledge(&self, queues: &mut Queues, sent: usize) -> Result<(), QueueError> {
        self.link.send(
            queues,
            self.link.header(
                self.start.wrapping_add(sent as u32),
                self.receive_next,
                ACK,
                RECEIVE_WINDOW - self.received as u16,
            ),
            &[],
        )
    }

    fn exchange(
        &mut self,
        queues: &mut Queues,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<Result<usize, u64>, QueueError> {
        let end = input.len() + 1; // The local FIN consumes one sequence number.
        for _ in 0..ATTEMPTS {
            if self.acked < end {
                self.link.send(
                    queues,
                    self.link.header(
                        self.start.wrapping_add(self.acked as u32),
                        self.receive_next,
                        ACK | PSH | FIN,
                        RECEIVE_WINDOW - self.received as u16,
                    ),
                    &input[self.acked..],
                )?;
            }
            for _ in 0..EVENTS_PER_ATTEMPT {
                let Some(segment) = self.link.receive(queues, |_, _| true)? else {
                    break;
                };
                let header = segment.header;
                if header.sequence != self.receive_next {
                    self.acknowledge(queues, end)?;
                    continue;
                }
                if header.flags & RST != 0 {
                    return Ok(Err(TASK_CONNECTION_RESET));
                }
                if header.flags & (ACK | SYN) != ACK {
                    continue;
                }
                let acknowledged = header.acknowledgment.wrapping_sub(self.start) as usize;
                if acknowledged > end {
                    self.acknowledge(queues, end)?;
                    continue;
                }
                self.acked = self.acked.max(acknowledged);
                let closing = header.flags & FIN != 0;
                if segment.length != 0 || closing {
                    if self.peer_closed {
                        self.acknowledge(queues, end)?;
                        continue;
                    }
                    let new_length = self.received + segment.length;
                    if new_length > output.len() {
                        return Ok(Err(TASK_BUFFER_TOO_SMALL));
                    }
                    output[self.received..new_length]
                        .copy_from_slice(&segment.bytes[..segment.length]);
                    self.received = new_length;
                    self.receive_next = self
                        .receive_next
                        .wrapping_add(segment.length as u32 + u32::from(closing));
                    self.peer_closed = closing;
                    self.acknowledge(queues, end)?;
                }
                if self.peer_closed && self.acked == end {
                    return Ok(Ok(self.received));
                }
            }
        }
        Ok(Err(TASK_NETWORK_TIMEOUT))
    }
}

struct Link {
    local: SocketAddrV4,
    peer: SocketAddrV4,
    mac: [u8; 6],
    peer_mac: [u8; 6],
}

struct Incoming {
    header: Header,
    length: usize,
    bytes: [u8; TCP_MAX_PAYLOAD],
}

impl Link {
    fn open(&self, queues: &mut Queues, initial: u32) -> Result<Option<Header>, QueueError> {
        let mut syn = self.header(initial, 0, SYN, RECEIVE_WINDOW);
        syn.mss = Some(TCP_MAX_PAYLOAD as u16);
        for _ in 0..ATTEMPTS {
            self.send(queues, syn, &[])?;
            if let Some(reply) = self.receive(queues, |header, length| {
                header.acknowledgment == initial.wrapping_add(1)
                    && length == 0
                    && (header.flags & (SYN | ACK | FIN | RST) == SYN | ACK
                        || header.flags & (SYN | ACK | FIN | RST) == RST | ACK)
            })? {
                return Ok(Some(reply.header));
            }
        }
        Ok(None)
    }

    fn header(&self, sequence: u32, acknowledgment: u32, flags: u8, window: u16) -> Header {
        Header {
            source: self.local.port(),
            destination: self.peer.port(),
            sequence,
            acknowledgment,
            flags,
            window,
            mss: None,
        }
    }

    fn send(&self, queues: &mut Queues, header: Header, payload: &[u8]) -> Result<(), QueueError> {
        let mut frame =
            [0; ETHERNET + IPV4_HEADER + tcp::HEADER + tcp::MSS_BYTES + TCP_MAX_PAYLOAD];
        let end = ETHERNET
            + IPV4_HEADER
            + tcp::HEADER
            + payload.len()
            + if header.mss.is_some() {
                tcp::MSS_BYTES
            } else {
                0
            };
        ipv4::ethernet_header(&mut frame, self.mac, self.peer_mac);
        let segment = net::ipv4_payload(
            &mut frame[ETHERNET..end],
            *self.local.ip(),
            *self.peer.ip(),
            tcp::PROTOCOL,
        )
        .expect("bounded TCP packet");
        header
            .encode(*self.local.ip(), *self.peer.ip(), payload, segment)
            .expect("bounded TCP segment");
        queues.transmit(&frame[..end.max(60)])
    }

    fn receive(
        &self,
        queues: &mut Queues,
        mut accept: impl FnMut(Header, usize) -> bool,
    ) -> Result<Option<Incoming>, QueueError> {
        super::wait_for(queues, Some((self.mac, *self.local.ip())), |frame| {
            let ethernet = frame.get(..ETHERNET)?;
            if ethernet[..6] != self.mac
                || ethernet[6..12] != self.peer_mac
                || ethernet[12..14] != [8, 0]
            {
                return None;
            }
            let ip = Ipv4::parse(&frame[ETHERNET..])?;
            let Segment { header, payload } = Segment::parse(&ip)?;
            if ip.source != *self.peer.ip()
                || ip.destination != *self.local.ip()
                || header.source != self.peer.port()
                || header.destination != self.local.port()
                || payload.len() > TCP_MAX_PAYLOAD
                || !accept(header, payload.len())
            {
                // A segment above the advertised MSS is dropped unacknowledged.
                return None;
            }
            let length = payload.len();
            let mut bytes = [0; TCP_MAX_PAYLOAD];
            bytes[..length].copy_from_slice(payload);
            Some(Incoming {
                header,
                bytes,
                length,
            })
        })
    }
}
