use core::net::Ipv4Addr;

use super::{Ipv4, transport_checksum, word};

pub const PROTOCOL: u8 = 6;
pub const HEADER: usize = 20;
pub const MSS_BYTES: usize = 4;
pub const FIN: u8 = 1;
pub const SYN: u8 = 2;
pub const RST: u8 = 4;
pub const PSH: u8 = 8;
pub const ACK: u8 = 16;

#[derive(Clone, Copy)]
pub struct Header {
    pub source: u16,
    pub destination: u16,
    pub sequence: u32,
    pub acknowledgment: u32,
    pub window: u16,
    pub flags: u8,
    pub mss: Option<u16>,
}

pub struct Segment<'a> {
    pub header: Header,
    pub payload: &'a [u8],
}

impl<'a> Segment<'a> {
    pub fn parse(ip: &Ipv4<'a>) -> Option<Self> {
        let segment = ip.payload;
        let base = segment.get(..HEADER)?;
        let size = usize::from(base[12] >> 4) * 4;
        if ip.protocol != PROTOCOL
            || size < HEADER
            || transport_checksum(ip.source, ip.destination, PROTOCOL, segment)? != 0
        {
            return None;
        }
        let flags = base[13];
        let mut options = segment.get(HEADER..size)?;
        let mut mss = None;
        while let Some((&kind, rest)) = options.split_first() {
            options = rest;
            match kind {
                0 => break,
                1 => {}
                _ => {
                    let (&length, rest) = options.split_first()?;
                    let (value, remaining) =
                        rest.split_at_checked(usize::from(length.checked_sub(2)?))?;
                    options = remaining;
                    if kind == 2 {
                        if mss.is_some() || value.len() != 2 || flags & SYN == 0 {
                            return None;
                        }
                        let size = word(value, 0);
                        if size == 0 {
                            return None;
                        }
                        mss = Some(size);
                    }
                }
            }
        }
        Some(Self {
            header: Header {
                source: word(base, 0),
                destination: word(base, 2),
                sequence: u32::from_be_bytes(base[4..8].try_into().ok()?),
                acknowledgment: u32::from_be_bytes(base[8..12].try_into().ok()?),
                flags,
                window: word(base, 14),
                mss,
            },
            payload: &segment[size..],
        })
    }
}

impl Header {
    pub fn encode(
        self,
        source: Ipv4Addr,
        destination: Ipv4Addr,
        data: &[u8],
        buffer: &mut [u8],
    ) -> Option<()> {
        let size = HEADER + if self.mss.is_some() { MSS_BYTES } else { 0 };
        let (header, payload) = buffer.split_at_mut_checked(size)?;
        if payload.len() != data.len() {
            return None;
        }
        header.fill(0);
        header[..2].copy_from_slice(&self.source.to_be_bytes());
        header[2..4].copy_from_slice(&self.destination.to_be_bytes());
        header[4..8].copy_from_slice(&self.sequence.to_be_bytes());
        header[8..12].copy_from_slice(&self.acknowledgment.to_be_bytes());
        header[12] = ((size / 4) as u8) << 4;
        header[13] = self.flags;
        header[14..16].copy_from_slice(&self.window.to_be_bytes());
        if let Some(mss) = self.mss {
            if self.flags & SYN == 0 || mss == 0 {
                return None;
            }
            header[HEADER..HEADER + 2].copy_from_slice(&[2, 4]);
            header[HEADER + 2..size].copy_from_slice(&mss.to_be_bytes());
        }
        payload.copy_from_slice(data);
        let sum = transport_checksum(source, destination, PROTOCOL, buffer)?;
        buffer[16..18].copy_from_slice(&sum.to_be_bytes());
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_round_trip_and_validation() {
        let source = Ipv4Addr::new(192, 0, 2, 1);
        let destination = Ipv4Addr::new(192, 0, 2, 2);
        let mut bytes = [0; HEADER + MSS_BYTES];
        let header = Header {
            source: 49152,
            destination: 9900,
            sequence: u32::MAX,
            acknowledgment: 24,
            window: 512,
            flags: SYN | ACK,
            mss: Some(512),
        };
        header.encode(source, destination, &[], &mut bytes).unwrap();
        let parse = |bytes: &[u8]| {
            Segment::parse(&Ipv4 {
                source,
                destination,
                protocol: PROTOCOL,
                payload: bytes,
            })
            .map(|segment| segment.header)
        };
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.sequence, u32::MAX);
        assert_eq!(parsed.acknowledgment, 24);
        assert_eq!(parsed.mss, Some(512));
        bytes[HEADER + 1] = 0;
        assert!(parse(&bytes).is_none());
        bytes[16..18].fill(0);
        let sum = transport_checksum(source, destination, PROTOCOL, &bytes).unwrap();
        bytes[16..18].copy_from_slice(&sum.to_be_bytes());
        assert!(parse(&bytes).is_none());
    }
}
