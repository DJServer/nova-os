use core::net::Ipv4Addr;

pub mod arp;
pub mod dhcp;
pub mod dns;
pub mod tcp;

pub const IPV4_HEADER: usize = 20;
pub const UDP_HEADER: usize = 8;
pub const ICMP: u8 = 1;
pub const UDP: u8 = 17;

pub struct Ipv4<'a> {
    pub source: Ipv4Addr,
    pub destination: Ipv4Addr,
    pub protocol: u8,
    pub payload: &'a [u8],
}

pub struct Udp<'a> {
    pub source: u16,
    pub destination: u16,
    pub payload: &'a [u8],
}

impl<'a> Ipv4<'a> {
    pub fn parse(packet: &'a [u8]) -> Option<Self> {
        let base = packet.get(..IPV4_HEADER)?;
        let header_len = usize::from(base[0] & 15) * 4;
        let total = usize::from(word(base, 2));
        // The only accepted fragment flag is Don't Fragment.
        if base[0] >> 4 != 4 || header_len < IPV4_HEADER || word(base, 6) & !0x4000 != 0 {
            return None;
        }
        let header = packet.get(..header_len)?;
        if checksum(header) != 0 || base[8] == 0 {
            return None;
        }
        Some(Self {
            source: address(base, 12),
            destination: address(base, 16),
            protocol: base[9],
            payload: packet.get(header_len..total)?,
        })
    }

    pub fn udp(&self) -> Option<Udp<'a>> {
        let segment = self.payload;
        segment.get(..UDP_HEADER)?;
        if self.protocol != UDP || usize::from(word(segment, 4)) != segment.len() {
            return None;
        }
        // IPv4 UDP permits an absent checksum. Verify it when supplied.
        if word(segment, 6) != 0 && udp_checksum(self.source, self.destination, segment) != Some(0)
        {
            return None;
        }
        Some(Udp {
            source: word(segment, 0),
            destination: word(segment, 2),
            payload: &segment[UDP_HEADER..],
        })
    }
}

pub fn ipv4_payload(
    packet: &mut [u8],
    source: Ipv4Addr,
    destination: Ipv4Addr,
    protocol: u8,
) -> Option<&mut [u8]> {
    let length = u16::try_from(packet.len()).ok()?;
    let (header, payload) = packet.split_at_mut_checked(IPV4_HEADER)?;
    header.fill(0);
    header[0] = 0x45;
    header[2..4].copy_from_slice(&length.to_be_bytes());
    header[6] = 0x40;
    header[8] = 64;
    header[9] = protocol;
    header[12..16].copy_from_slice(&source.octets());
    header[16..20].copy_from_slice(&destination.octets());
    let sum = checksum(header);
    header[10..12].copy_from_slice(&sum.to_be_bytes());
    Some(payload)
}

pub fn checksum(bytes: &[u8]) -> u16 {
    finish_sum(sum_words(bytes))
}

pub fn udp_checksum(source: Ipv4Addr, destination: Ipv4Addr, segment: &[u8]) -> Option<u16> {
    transport_checksum(source, destination, UDP, segment)
}

fn transport_checksum(
    source: Ipv4Addr,
    destination: Ipv4Addr,
    protocol: u8,
    segment: &[u8],
) -> Option<u16> {
    let length = u16::try_from(segment.len()).ok()?;
    Some(finish_sum(
        sum_words(&source.octets())
            + sum_words(&destination.octets())
            + u32::from(protocol)
            + u32::from(length)
            + sum_words(segment),
    ))
}

fn sum_words(bytes: &[u8]) -> u32 {
    bytes.chunks(2).fold(0u32, |sum, chunk| {
        // Fold as we go so this also accepts arbitrarily long input slices.
        let sum = sum + u32::from(u16::from_be_bytes([chunk[0], *chunk.get(1).unwrap_or(&0)]));
        (sum & 0xffff) + (sum >> 16)
    })
}

fn finish_sum(mut sum: u32) -> u16 {
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn address(bytes: &[u8], offset: usize) -> Ipv4Addr {
    Ipv4Addr::new(
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    )
}

pub fn unicast(address: Ipv4Addr) -> bool {
    // This client uses ordinary local unicast addresses and has no loopback.
    matches!(address.octets()[0], 1..=126 | 128..=223)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_and_udp_validate_bounds_checksums_and_fragments() {
        let mut packet = [0; 31];
        let source = Ipv4Addr::new(192, 0, 2, 1);
        let destination = Ipv4Addr::new(192, 0, 2, 2);
        let udp = ipv4_payload(&mut packet, source, destination, UDP).unwrap();
        udp.copy_from_slice(&[0, 67, 0, 68, 0, 11, 0, 0, 1, 2, 3]);
        let sum = udp_checksum(source, destination, udp).unwrap();
        udp[6..8].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(
            Ipv4::parse(&packet).unwrap().udp().unwrap().payload,
            &[1, 2, 3]
        );
        assert!(Ipv4::parse(&packet[..30]).is_none());
        packet[30] ^= 1;
        assert!(Ipv4::parse(&packet).unwrap().udp().is_none());
        packet[6] = 0x20;
        packet[10..12].fill(0);
        let sum = checksum(&packet[..IPV4_HEADER]);
        packet[10..12].copy_from_slice(&sum.to_be_bytes());
        assert!(Ipv4::parse(&packet).is_none());
    }
}
