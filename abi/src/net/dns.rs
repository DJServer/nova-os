use core::net::Ipv4Addr;

pub const MAX_PACKET: usize = 512;
const HEADER: usize = 12;
const MAX_NAME: usize = 255;
const MAX_ANSWERS: usize = 32;
const MAX_ALIASES: usize = 8;
const QUESTION: [u8; 4] = [0, 1, 0, 1]; // A, IN

#[derive(Clone, Copy)]
pub struct Name {
    bytes: [u8; MAX_NAME],
    len: usize,
}

impl Name {
    pub fn parse(text: &str) -> Option<Self> {
        let mut name = Self::empty();
        for label in text.strip_suffix('.').unwrap_or(text).split('.') {
            let label = label.as_bytes();
            if !label.first()?.is_ascii_alphanumeric()
                || !label.last()?.is_ascii_alphanumeric()
                || !label
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
            {
                return None;
            }
            name.push(label)?;
        }
        name.finish()
    }

    fn empty() -> Self {
        Self {
            bytes: [0; MAX_NAME],
            len: 0,
        }
    }

    fn push(&mut self, label: &[u8]) -> Option<()> {
        if !(1..=63).contains(&label.len()) {
            return None;
        }
        let piece = self.bytes.get_mut(self.len..self.len + label.len() + 1)?;
        piece[0] = label.len() as u8;
        piece[1..].copy_from_slice(label);
        self.len += piece.len();
        Some(())
    }

    fn finish(mut self) -> Option<Self> {
        *self.bytes.get_mut(self.len)? = 0;
        self.len += 1;
        Some(self)
    }

    fn same(&self, other: &Self) -> bool {
        self.bytes[..self.len].eq_ignore_ascii_case(&other.bytes[..other.len])
    }
}

pub fn query(name: Name, id: u16, packet: &mut [u8; MAX_PACKET]) -> &[u8] {
    let length = HEADER + name.len + QUESTION.len();
    let packet = &mut packet[..length];
    packet[..HEADER].fill(0);
    packet[..2].copy_from_slice(&id.to_be_bytes());
    packet[2] = 1; // Recursion desired.
    packet[5] = 1;
    packet[HEADER..HEADER + name.len].copy_from_slice(&name.bytes[..name.len]);
    packet[HEADER + name.len..].copy_from_slice(&QUESTION);
    packet
}

/// Report whether a datagram is a response to the query for `name` with
/// `id`. A resolver keeps waiting past datagrams that fail this check, so a
/// forged or stray reply cannot end the lookup.
pub fn responds_to(packet: &[u8], name: Name, id: u16) -> bool {
    let mut cursor = HEADER;
    (HEADER..=MAX_PACKET).contains(&packet.len())
        && packet[..2] == id.to_be_bytes()
        && packet[2] & 0x80 != 0
        && packet[4..6] == [0, 1]
        && read_name(packet, &mut cursor).is_some_and(|question| question.same(&name))
        && packet.get(cursor..cursor + 4) == Some(&QUESTION[..])
}

pub fn answer(packet: &[u8], name: Name, id: u16) -> Option<Ipv4Addr> {
    if !(HEADER..=MAX_PACKET).contains(&packet.len())
        || packet[..2] != id.to_be_bytes()
        || packet[2] & 0xfa != 0x80 // Response, standard opcode, no truncation.
        || packet[3] & 0x0f != 0
        || packet[4..6] != [0, 1]
    {
        return None;
    }
    let count = usize::from(u16::from_be_bytes([packet[6], packet[7]]));
    if count > MAX_ANSWERS {
        return None;
    }
    let mut cursor = HEADER;
    if !read_name(packet, &mut cursor)?.same(&name) || packet.get(cursor..cursor + 4)? != QUESTION {
        return None;
    }
    let start = cursor + 4;
    let mut wanted = name;
    for _ in 0..=MAX_ALIASES {
        let mut records = start;
        let mut alias = None;
        for _ in 0..count {
            let owner = read_name(packet, &mut records)?;
            let header = packet.get(records..records + 10)?;
            let length = usize::from(u16::from_be_bytes([header[8], header[9]]));
            let offset = records + 10;
            let data = packet.get(offset..offset + length)?;
            records = offset + length;
            if owner.same(&wanted) && header[2..4] == [0, 1] {
                match (header[0], header[1], data) {
                    (0, 1, &[a, b, c, d]) => {
                        let address = Ipv4Addr::new(a, b, c, d);
                        if super::unicast(address) {
                            return Some(address);
                        }
                    }
                    (0, 5, _) if alias.is_none() => {
                        let mut end = offset;
                        let target = read_name(packet, &mut end)?;
                        if end != records {
                            return None;
                        }
                        alias = Some(target);
                    }
                    _ => {}
                }
            }
        }
        wanted = alias?;
    }
    None
}

fn read_name(packet: &[u8], cursor: &mut usize) -> Option<Name> {
    let mut name = Name::empty();
    let mut offset = *cursor;
    let mut followed = false;
    let mut ceiling = packet.len();
    loop {
        let tag = *packet.get(offset)?;
        match tag {
            0 => {
                if !followed {
                    *cursor = offset + 1;
                }
                return name.finish();
            }
            1..=63 => {
                let length = usize::from(tag);
                name.push(packet.get(offset + 1..offset + 1 + length)?)?;
                offset += 1 + length;
            }
            0xc0..=0xff => {
                let pointer =
                    usize::from(u16::from_be_bytes([tag & 0x3f, *packet.get(offset + 1)?]));
                // Compression may only reference an earlier name. Requiring
                // decreasing pointer offsets also rejects cycles.
                if pointer < HEADER || pointer >= offset || pointer >= ceiling {
                    return None;
                }
                if !followed {
                    *cursor = offset + 2;
                    followed = true;
                }
                ceiling = pointer;
                offset = pointer;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_matching_compressed_answers_and_aliases() {
        let name = Name::parse("Peer.Nova.Test.").unwrap();
        let mut packet = [0; MAX_PACKET];
        let end = query(name, 17, &mut packet).len();
        packet[2] = 0x81;
        packet[3] = 0x80;
        packet[7] = 2;
        let alias = [0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xc0, 17];
        let address = [0xc0, 17, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 203, 0, 113, 7];
        packet[end..end + alias.len()].copy_from_slice(&alias);
        let next = end + alias.len();
        packet[next..next + address.len()].copy_from_slice(&address);
        let length = next + address.len();
        assert_eq!(
            answer(&packet[..length], name, 17),
            Some(Ipv4Addr::new(203, 0, 113, 7))
        );
        assert!(answer(&packet[..length], name, 16).is_none());
        assert!(responds_to(&packet[..length], name, 17));
        assert!(!responds_to(&packet[..length], name, 16), "foreign id");
        let other = Name::parse("other.nova.test").unwrap();
        assert!(
            !responds_to(&packet[..length], other, 17),
            "foreign question"
        );
        assert!(!responds_to(&packet[..HEADER], name, 17), "truncated");
        let mut oversized = [0; MAX_PACKET + 1];
        oversized[..length].copy_from_slice(&packet[..length]);
        assert!(!responds_to(&oversized, name, 17), "oversized");
        let mut request = [0; MAX_PACKET];
        assert!(
            !responds_to(query(name, 17, &mut request), name, 17),
            "query"
        );
        assert!(answer(&packet[..length - 1], name, 17).is_none());
        packet[end + 1] = end as u8;
        assert!(answer(&packet[..length], name, 17).is_none());
        assert!(Name::parse("bad..example").is_none());
    }
}
