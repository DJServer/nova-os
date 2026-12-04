use core::net::Ipv4Addr;

use super::{address, unicast};

pub const CLIENT_PORT: u16 = 68;
pub const SERVER_PORT: u16 = 67;
pub const REQUEST_BYTES: usize = 300;
const OPTIONS: usize = 240;
const MAGIC: [u8; 4] = [99, 130, 83, 99];

#[derive(Clone, Copy)]
pub struct Transaction {
    pub id: [u8; 4],
    pub mac: [u8; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Offer,
    Ack,
    Nak,
}

#[derive(Clone, Copy, Debug)]
pub struct Reply {
    pub kind: Kind,
    pub assigned: Ipv4Addr,
    pub server: Ipv4Addr,
    pub mask: Option<Ipv4Addr>,
    pub lease_seconds: Option<u32>,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
}

impl Transaction {
    pub fn request(self, accepted: Option<(Ipv4Addr, Ipv4Addr)>) -> [u8; REQUEST_BYTES] {
        let mut payload = [0; REQUEST_BYTES];
        payload[..3].copy_from_slice(&[1, 1, 6]);
        payload[4..8].copy_from_slice(&self.id);
        payload[10] = 0x80; // Ask for broadcast replies before configuring an address.
        payload[28..34].copy_from_slice(&self.mac);
        payload[236..OPTIONS].copy_from_slice(&MAGIC);
        let options = &mut payload[OPTIONS..];
        if let Some((assigned, server)) = accepted {
            options[..5].copy_from_slice(&[53, 1, 3, 50, 4]);
            options[5..9].copy_from_slice(&assigned.octets());
            options[9..11].copy_from_slice(&[54, 4]);
            options[11..15].copy_from_slice(&server.octets());
            options[15..21].copy_from_slice(&[55, 3, 1, 3, 6, 255]);
        } else {
            options[..9].copy_from_slice(&[53, 1, 1, 55, 3, 1, 3, 6, 255]);
        }
        payload
    }

    pub fn reply(self, payload: &[u8]) -> Option<Reply> {
        let header = payload.get(..OPTIONS)?;
        if header[..3] != [2, 1, 6]
            || header[4..8] != self.id
            || header[24..28] != [0; 4] // Direct link, no relay agent.
            || header[28..34] != self.mac
            || header[236..] != MAGIC
        {
            return None;
        }
        let mut options = &payload[OPTIONS..];
        let mut kind = None;
        let mut server = None;
        let mut mask = None;
        let mut lease_seconds = None;
        let mut router = None;
        let mut dns = None;
        loop {
            let (&tag, remaining) = options.split_first()?;
            options = remaining;
            match tag {
                0 => continue,
                255 => break,
                _ => {}
            }
            let (&length, data) = options.split_first()?;
            let (value, remaining) = data.split_at_checked(usize::from(length))?;
            options = remaining;
            match tag {
                53 if kind.is_none() => {
                    kind = Some(match value {
                        [2] => Kind::Offer,
                        [5] => Kind::Ack,
                        [6] => Kind::Nak,
                        _ => return None,
                    })
                }
                54 if server.is_none() && value.len() == 4 => server = Some(address(value, 0)),
                1 if mask.is_none() && value.len() == 4 => mask = Some(address(value, 0)),
                51 if lease_seconds.is_none() => {
                    lease_seconds = Some(u32::from_be_bytes(value.try_into().ok()?));
                }
                3 if router.is_none() && !value.is_empty() && value.len().is_multiple_of(4) => {
                    router = Some(address(value, 0));
                }
                6 if dns.is_none() && !value.is_empty() && value.len().is_multiple_of(4) => {
                    dns = Some(address(value, 0));
                }
                1 | 3 | 6 | 51 | 53 | 54 => return None,
                _ => {}
            }
        }
        let kind = kind?;
        let server = server.filter(|server| unicast(*server))?;
        let assigned = address(header, 16);
        if kind != Kind::Nak && !unicast(assigned) {
            return None;
        }
        Some(Reply {
            kind,
            assigned,
            server,
            mask,
            lease_seconds,
            router,
            dns,
        })
    }
}

pub fn prefix_len(mask: Ipv4Addr) -> Option<u32> {
    let bits = u32::from_be_bytes(mask.octets());
    if bits == 0 {
        return None;
    }
    let prefix = bits.leading_ones();
    (prefix != 0 && bits == u32::MAX << (32 - prefix)).then_some(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_is_bound_to_the_client_and_checks_option_lengths() {
        let transaction = Transaction {
            id: [1, 2, 3, 4],
            mac: [2, 0, 0, 0, 0, 1],
        };
        let mut payload = transaction.request(None);
        payload[0] = 2;
        payload[16..20].copy_from_slice(&[192, 0, 2, 9]);
        let options = [53, 1, 2, 54, 4, 192, 0, 2, 2, 1, 4, 255, 255, 255, 224, 255];
        payload[OPTIONS..OPTIONS + options.len()].copy_from_slice(&options);
        let reply = transaction.reply(&payload).unwrap();
        assert_eq!(reply.kind, Kind::Offer);
        assert_eq!(reply.assigned, Ipv4Addr::new(192, 0, 2, 9));
        assert_eq!(prefix_len(reply.mask.unwrap()), Some(27));
        assert_eq!(prefix_len(Ipv4Addr::new(127, 0, 0, 0)), None);
        assert!(transaction.reply(&payload[..OPTIONS + 13]).is_none());
        let wrong = Transaction {
            id: [1, 2, 3, 5],
            ..transaction
        };
        assert!(wrong.reply(&payload).is_none());
        let wrong = Transaction {
            mac: [2, 0, 0, 0, 0, 2],
            ..transaction
        };
        assert!(wrong.reply(&payload).is_none());
        payload[OPTIONS + 15..OPTIONS + 19].copy_from_slice(&[53, 1, 2, 255]);
        assert!(transaction.reply(&payload).is_none());
    }
}
