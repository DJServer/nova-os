use core::{
    fmt::{self, Write},
    hint::spin_loop,
    net::{Ipv4Addr, SocketAddrV4},
    ops::Range,
};

use nova_hal::virtio_net::{self, DmaMemory, FRAME_CAPACITY, QueueError, QueueSession, Queues};

mod dns;
mod ipv4;
mod tcp;
mod udp;

pub(super) use dns::{lookup_command, peer_command};
pub(crate) use tcp::Stream;
pub(super) use tcp::exchange as tcp_exchange;
pub(super) use udp::exchange;

pub(super) use ipv4::diagnose as ipv4;

#[derive(Clone, Copy)]
pub(super) struct Config {
    lease: Option<ipv4::Lease>,
    peer: Option<SocketAddrV4>,
}

impl Config {
    pub const EMPTY: Self = Self {
        lease: None,
        peer: None,
    };

    pub fn show(self, terminal: &mut impl Write) -> fmt::Result {
        if let Some(lease) = self.lease {
            write!(
                terminal,
                "IPv4 configuration: {}/{} via DHCP server {}.\r\n",
                lease.address, lease.prefix, lease.server
            )?;
        } else {
            terminal.write_str("IPv4 configuration: run net ipv4.\r\n")?;
        }
        if let Some(lease) = self.lease {
            if let Some(router) = lease.router {
                write!(terminal, "IPv4 gateway: {router}.\r\n")?;
            }
            if let Some(dns) = lease.dns {
                write!(terminal, "DNS server: {dns}.\r\n")?;
            }
        }
        if let Some(peer) = self.peer {
            write!(terminal, "UDP peer: {peer}.\r\n")
        } else {
            terminal.write_str("UDP peer: unset.\r\n")
        }
    }

    fn save_lease(&mut self, lease: ipv4::Lease) {
        self.lease = Some(lease);
        self.peer = self
            .peer
            .filter(|peer| lease.next_hop(*peer.ip()).is_some());
    }

    fn set_peer(&mut self, peer: SocketAddrV4) -> Result<SocketAddrV4, ()> {
        if peer.port() == 0
            || self
                .lease
                .is_none_or(|lease| !lease.next_hop(*peer.ip()).is_some())
        {
            return Err(());
        }
        self.peer = Some(peer);
        Ok(peer)
    }
}

const GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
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

enum SessionError {
    NoAdapter,
    Probe(virtio_net::ProbeError),
    NoDma,
    Queue(QueueError),
}

impl SessionError {
    fn report(self, terminal: &mut impl Write) -> fmt::Result {
        match self {
            Self::NoAdapter => terminal.write_str("Virtio net: adapter not found.\r\n"),
            Self::Probe(error) => {
                write!(terminal, "Virtio net: adapter unavailable ({error:?}).\r\n")
            }
            Self::NoDma => terminal.write_str("Virtio net: DMA memory unavailable.\r\n"),
            Self::Queue(error) => write!(terminal, "Virtio net: queue error ({error:?}).\r\n"),
        }
    }
}

fn open_adapter(physical: Option<u64>) -> Result<(QueueSession, [u8; 6]), SessionError> {
    // SAFETY: The BSP owns adapter access during console commands and network
    // traps. Interrupts are masked. A live stream excludes another session.
    let adapter = unsafe { virtio_net::probe() }
        .map_err(SessionError::Probe)?
        .ok_or(SessionError::NoAdapter)?;
    let physical = physical.ok_or(SessionError::NoDma)?;
    // SAFETY: The kernel mapping validated the same contiguous reserved region.
    // The invoking path owns the adapter until it closes the polling session.
    let session =
        unsafe { adapter.open_queues(&raw mut DMA, physical) }.map_err(SessionError::Queue)?;
    Ok((session, adapter.mac))
}

fn with_adapter<T>(
    physical: Option<u64>,
    run: impl FnOnce(&mut Queues, [u8; 6]) -> Result<T, QueueError>,
) -> Result<T, SessionError> {
    let (mut session, mac) = open_adapter(physical)?;
    let result = run(session.queues(), mac);
    session.close().map_err(SessionError::Queue)?;
    result.map_err(SessionError::Queue)
}

fn peer_config(config: Config) -> Result<(ipv4::Lease, SocketAddrV4), u64> {
    let lease = config
        .lease
        .ok_or(nova_abi::user::TASK_NETWORK_UNAVAILABLE)?;
    let peer = config
        .peer
        .filter(|peer| lease.next_hop(*peer.ip()).is_some())
        .ok_or(nova_abi::user::TASK_NETWORK_UNAVAILABLE)?;
    Ok((lease, peer))
}

fn with_peer(
    config: Config,
    physical: Option<u64>,
    operation: impl FnOnce(
        &mut Queues,
        [u8; 6],
        ipv4::Lease,
        SocketAddrV4,
    ) -> Result<Result<usize, u64>, QueueError>,
) -> Result<usize, u64> {
    use nova_abi::user::{TASK_NETWORK_ERROR, TASK_NETWORK_UNAVAILABLE};

    let (lease, peer) = peer_config(config)?;
    with_adapter(physical, |queues, mac| {
        if ipv4::acquire(queues, mac)?.ok() != Some(lease) {
            return Ok(Err(TASK_NETWORK_UNAVAILABLE));
        }
        operation(queues, mac, lease, peer)
    })
    .map_err(|_| TASK_NETWORK_ERROR)?
}

pub(super) fn probe(terminal: &mut impl Write, physical: Option<u64>) -> fmt::Result {
    let result = with_adapter(physical, |queues, mac| {
        // Exercise a second descriptor cycle while both queues are live.
        if resolve(queues, mac, GUEST, GATEWAY)?.is_none() {
            return Ok(None);
        }
        resolve(queues, mac, GUEST, GATEWAY)
    });
    match result {
        Ok(Some([a, b, c, d, e, f])) => write!(
            terminal,
            "Virtio net: two ARP replies from 10.0.2.2 at {a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}.\r\n"
        ),
        Ok(None) => terminal.write_str("Virtio net: ARP reply timed out.\r\n"),
        Err(error) => error.report(terminal),
    }
}

fn resolve(
    queues: &mut Queues,
    mac: [u8; 6],
    local: Ipv4Addr,
    peer: Ipv4Addr,
) -> Result<Option<[u8; 6]>, QueueError> {
    let mut request = [0; 60];
    request[..6].fill(0xff);
    request[6..12].copy_from_slice(&mac);
    request[12..20].copy_from_slice(&ARP_ETHERNET_IPV4);
    request[20..22].copy_from_slice(&REQUEST);
    request[22..28].copy_from_slice(&mac);
    request[28..32].copy_from_slice(&local.octets());
    request[38..42].copy_from_slice(&peer.octets());
    queues.transmit(&request)?;
    wait_for(queues, |frame| arp_reply(frame, mac, local, peer))
}

fn wait_for<T>(
    queues: &mut Queues,
    mut parse: impl FnMut(&[u8]) -> Option<T>,
) -> Result<Option<T>, QueueError> {
    let mut response = [0; FRAME_CAPACITY];
    for _ in 0..RECEIVE_BUDGET {
        if let Some(length) = queues.receive(&mut response)?
            && let Some(value) = parse(&response[..length])
        {
            return Ok(Some(value));
        }
        spin_loop();
    }
    Ok(None)
}

fn arp_reply(frame: &[u8], mac: [u8; 6], local: Ipv4Addr, peer: Ipv4Addr) -> Option<[u8; 6]> {
    let frame = frame.get(..42)?;
    let sender: [u8; 6] = frame[22..28].try_into().ok()?;
    (frame[..6] == mac
        && frame[6..12] == sender
        && sender != [0; 6]
        && sender[0] & 1 == 0
        && frame[12..20] == ARP_ETHERNET_IPV4
        && frame[20..22] == REPLY
        && frame[28..32] == peer.octets()
        && frame[32..38] == mac
        && frame[38..42] == local.octets())
    .then_some(sender)
}
