use core::{
    fmt::{self, Write},
    net::Ipv4Addr,
    sync::atomic::{AtomicU32, Ordering},
};

use nova_abi::net::{self, ICMP, IPV4_HEADER, Ipv4, UDP, UDP_HEADER, dhcp};
use nova_hal::virtio_net::{QueueError, Queues};

const ETHERNET: usize = 14;
const PAYLOAD: &[u8; 18] = b"NovaOS IPv4 probe!";

// The BSP boot console consumes each ID once. The counter persists across boot
// console entries. Relaxed ordering suffices because the ID publishes no data.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

pub(super) enum DhcpError {
    NoOffer,
    NoAck,
    Rejected,
    InvalidLease,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Lease {
    pub address: Ipv4Addr,
    pub prefix: u32,
    pub server: Ipv4Addr,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
}

impl Lease {
    pub fn next_hop(self, peer: Ipv4Addr) -> Option<Ipv4Addr> {
        let mask = u32::MAX << (32 - self.prefix);
        if u32::from(peer) & mask == u32::from(self.address) & mask {
            self.on_link(peer).then_some(peer)
        } else if net::unicast(peer) {
            self.router
        } else {
            None
        }
    }

    fn on_link(self, peer: Ipv4Addr) -> bool {
        let mask = u32::MAX << (32 - self.prefix);
        let peer_bits = u32::from(peer);
        let host = peer_bits & !mask;
        net::unicast(peer)
            && self.address != peer
            && host != 0
            && host != !mask
            && u32::from(self.address) & mask == peer_bits & mask
    }
}

enum Ping {
    Reply,
    ArpTimeout,
    EchoTimeout,
}

pub(in crate::console) fn diagnose(
    terminal: &mut impl Write,
    physical: Option<u64>,
) -> fmt::Result {
    let result = super::with_adapter(physical, |queues, mac| {
        let lease = match acquire(queues, mac)? {
            Ok(lease) => lease,
            Err(error) => return Ok(Err(error)),
        };
        let ping = echo(queues, mac, (lease.address, lease.server), next_id(mac))?;
        Ok(Ok((lease, ping)))
    });
    match result {
        Ok(Ok((lease, ping))) => {
            super::super::devices(|devices| devices.network.save_lease(lease));
            let Lease {
                address,
                prefix,
                server,
                ..
            } = lease;
            write!(
                terminal,
                "IPv4: {address}/{prefix} from DHCP server {server}.\r\n"
            )?;
            match ping {
                Ping::Reply => write!(terminal, "IPv4: ICMP echo reply from {server}.\r\n"),
                Ping::ArpTimeout => write!(terminal, "IPv4: ARP timed out for {server}.\r\n"),
                Ping::EchoTimeout => {
                    write!(terminal, "IPv4: ICMP echo timed out for {server}.\r\n")
                }
            }
        }
        Ok(Err(error)) => terminal.write_str(match error {
            DhcpError::NoOffer => "IPv4: DHCP offer timed out.\r\n",
            DhcpError::NoAck => "IPv4: DHCP acknowledgement timed out.\r\n",
            DhcpError::Rejected => "IPv4: DHCP server rejected the request.\r\n",
            DhcpError::InvalidLease => "IPv4: invalid or off-link DHCP lease.\r\n",
        }),
        Err(error) => error.report(terminal),
    }
}

fn next_id(mac: [u8; 6]) -> [u8; 4] {
    (NEXT_ID.fetch_add(1, Ordering::Relaxed) ^ u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]))
        .to_be_bytes()
}

pub(super) fn acquire(
    queues: &mut Queues,
    mac: [u8; 6],
) -> Result<Result<Lease, DhcpError>, QueueError> {
    let transaction = dhcp::Transaction {
        id: next_id(mac),
        mac,
    };

    queues.transmit(&dhcp_frame(transaction, None))?;
    let Some(offer) = super::wait_for(queues, None, |frame| {
        reply(frame, transaction).filter(|offer| offer.kind == dhcp::Kind::Offer)
    })?
    else {
        return Ok(Err(DhcpError::NoOffer));
    };

    queues.transmit(&dhcp_frame(
        transaction,
        Some((offer.assigned, offer.server)),
    ))?;
    let Some(ack) = super::wait_for(queues, None, |frame| {
        reply(frame, transaction).filter(|ack| {
            ack.server == offer.server
                && (ack.kind == dhcp::Kind::Nak
                    || (ack.kind == dhcp::Kind::Ack && ack.assigned == offer.assigned))
        })
    })?
    else {
        return Ok(Err(DhcpError::NoAck));
    };

    if ack.kind == dhcp::Kind::Nak {
        return Ok(Err(DhcpError::Rejected));
    }
    let address = ack.assigned;
    let server = ack.server;
    let Some(mask) = ack.mask else {
        return Ok(Err(DhcpError::InvalidLease));
    };
    let Some(prefix) = dhcp::prefix_len(mask) else {
        return Ok(Err(DhcpError::InvalidLease));
    };
    let mask = u32::from_be_bytes(mask.octets());
    let addr_bits = u32::from_be_bytes(address.octets());
    let server_bits = u32::from_be_bytes(server.octets());
    let host = addr_bits & !mask;
    if address == server
        || prefix >= 31
        || host == 0
        || host == !mask
        || addr_bits & mask != server_bits & mask
        || ack.lease_seconds.is_none_or(|lease| lease == 0)
    {
        return Ok(Err(DhcpError::InvalidLease));
    }
    let mut lease = Lease {
        address,
        prefix,
        server,
        router: None,
        dns: None,
    };
    lease.router = ack.router.filter(|router| lease.on_link(*router));
    lease.dns = ack.dns.filter(|dns| lease.next_hop(*dns).is_some());
    Ok(Ok(lease))
}

pub(super) fn ethernet_header(frame: &mut [u8], source: [u8; 6], destination: [u8; 6]) {
    frame[..6].copy_from_slice(&destination);
    frame[6..12].copy_from_slice(&source);
    frame[12..14].copy_from_slice(&[8, 0]);
}

fn dhcp_frame(
    transaction: dhcp::Transaction,
    request: Option<(Ipv4Addr, Ipv4Addr)>,
) -> [u8; ETHERNET + IPV4_HEADER + UDP_HEADER + dhcp::REQUEST_BYTES] {
    let mut frame = [0; ETHERNET + IPV4_HEADER + UDP_HEADER + dhcp::REQUEST_BYTES];
    ethernet_header(&mut frame, transaction.mac, [0xff; 6]);
    let udp = net::ipv4_payload(
        &mut frame[ETHERNET..],
        Ipv4Addr::UNSPECIFIED,
        Ipv4Addr::BROADCAST,
        UDP,
    )
    .expect("fixed DHCP frame layout");
    udp[..2].copy_from_slice(&dhcp::CLIENT_PORT.to_be_bytes());
    udp[2..4].copy_from_slice(&dhcp::SERVER_PORT.to_be_bytes());
    let length = udp.len() as u16;
    udp[4..6].copy_from_slice(&length.to_be_bytes());
    udp[UDP_HEADER..].copy_from_slice(&transaction.request(request));
    let sum = net::udp_checksum(Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, udp)
        .expect("fixed DHCP UDP length");
    let sum = if sum == 0 { u16::MAX } else { sum };
    udp[6..8].copy_from_slice(&sum.to_be_bytes());
    frame
}

fn reply(frame: &[u8], transaction: dhcp::Transaction) -> Option<dhcp::Reply> {
    let header = frame.get(..ETHERNET)?;
    if (header[..6] != transaction.mac && header[..6] != [0xff; 6]) || header[12..14] != [8, 0] {
        return None;
    }
    let ip = Ipv4::parse(&frame[ETHERNET..])?;
    let udp = ip.udp()?;
    if udp.source != dhcp::SERVER_PORT || udp.destination != dhcp::CLIENT_PORT {
        return None;
    }
    let reply = transaction.reply(udp.payload)?;
    (reply.server == ip.source
        && (ip.destination == Ipv4Addr::BROADCAST || ip.destination == reply.assigned))
        .then_some(reply)
}

fn echo(
    queues: &mut Queues,
    mac: [u8; 6],
    (local, peer): (Ipv4Addr, Ipv4Addr),
    id: [u8; 4],
) -> Result<Ping, QueueError> {
    let Some(peer_mac) = super::resolve(queues, mac, local, peer)? else {
        return Ok(Ping::ArpTimeout);
    };
    let mut frame = [0; ETHERNET + IPV4_HEADER + 8 + PAYLOAD.len()];
    ethernet_header(&mut frame, mac, peer_mac);
    let icmp = net::ipv4_payload(&mut frame[ETHERNET..], local, peer, ICMP)
        .expect("fixed ICMP frame layout");
    icmp[0] = 8;
    icmp[4..8].copy_from_slice(&id);
    icmp[8..].copy_from_slice(PAYLOAD);
    let sum = net::checksum(icmp);
    icmp[2..4].copy_from_slice(&sum.to_be_bytes());
    queues.transmit(&frame)?;
    let answer = super::wait_for(queues, Some((mac, local)), |frame| {
        let header = frame.get(..ETHERNET)?;
        if header[..6] != mac || header[6..12] != peer_mac || header[12..14] != [8, 0] {
            return None;
        }
        let ip = Ipv4::parse(&frame[ETHERNET..])?;
        let icmp = ip.payload;
        (ip.source == peer
            && ip.destination == local
            && ip.protocol == ICMP
            && icmp.len() == 8 + PAYLOAD.len()
            && icmp[..2] == [0, 0]
            && icmp[4..8] == id
            && icmp[8..] == *PAYLOAD
            && net::checksum(icmp) == 0)
            .then_some(())
    })?;
    Ok(if answer.is_some() {
        Ping::Reply
    } else {
        Ping::EchoTimeout
    })
}
