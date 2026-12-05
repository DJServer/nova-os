//! Ethernet/IPv4 ARP frames: the request the guest sends, the reply it expects
//! and the reply it gives so that peers can keep reaching a configured address.

use core::net::Ipv4Addr;

pub const FRAME: usize = 60;
const ETHERNET_IPV4: [u8; 8] = [0x08, 0x06, 0, 1, 0x08, 0, 6, 4];
const REQUEST: [u8; 2] = [0, 1];
const REPLY: [u8; 2] = [0, 2];

fn frame(
    destination: [u8; 6],
    operation: [u8; 2],
    (mac, local): ([u8; 6], Ipv4Addr),
    (target_mac, target): ([u8; 6], Ipv4Addr),
) -> [u8; FRAME] {
    let mut frame = [0; FRAME];
    frame[..6].copy_from_slice(&destination);
    frame[6..12].copy_from_slice(&mac);
    frame[12..20].copy_from_slice(&ETHERNET_IPV4);
    frame[20..22].copy_from_slice(&operation);
    frame[22..28].copy_from_slice(&mac);
    frame[28..32].copy_from_slice(&local.octets());
    frame[32..38].copy_from_slice(&target_mac);
    frame[38..42].copy_from_slice(&target.octets());
    frame
}

fn unicast_mac(mac: [u8; 6]) -> bool {
    mac != [0; 6] && mac[0] & 1 == 0
}

/// A broadcast request for the hardware address of `peer`.
pub fn request(mac: [u8; 6], local: Ipv4Addr, peer: Ipv4Addr) -> [u8; FRAME] {
    frame([0xff; 6], REQUEST, (mac, local), ([0; 6], peer))
}

/// The sender address of a reply from `peer` addressed to this host.
pub fn reply_from(frame: &[u8], mac: [u8; 6], local: Ipv4Addr, peer: Ipv4Addr) -> Option<[u8; 6]> {
    let frame = frame.get(..42)?;
    let sender: [u8; 6] = frame[22..28].try_into().ok()?;
    (frame[..6] == mac
        && frame[6..12] == sender
        && unicast_mac(sender)
        && frame[12..20] == ETHERNET_IPV4
        && frame[20..22] == REPLY
        && frame[28..32] == peer.octets()
        && frame[32..38] == mac
        && frame[38..42] == local.octets())
    .then_some(sender)
}

/// The reply to a request for `local`, sent back to the requester only.
pub fn answer(frame: &[u8], mac: [u8; 6], local: Ipv4Addr) -> Option<[u8; FRAME]> {
    let frame = frame.get(..42)?;
    let sender: [u8; 6] = frame[22..28].try_into().ok()?;
    let sender_ip = Ipv4Addr::from(<[u8; 4]>::try_from(&frame[28..32]).ok()?);
    let requested = (frame[..6] == [0xff; 6] || frame[..6] == mac)
        && frame[6..12] == sender
        && unicast_mac(sender)
        && frame[12..20] == ETHERNET_IPV4
        && frame[20..22] == REQUEST
        && frame[38..42] == local.octets()
        && sender_ip != local
        && !sender_ip.is_unspecified();
    requested.then(|| self::frame(sender, REPLY, (mac, local), (sender, sender_ip)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    const PEER_MAC: [u8; 6] = [0x52, 0x55, 10, 0, 2, 2];
    const LOCAL: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
    const PEER: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

    #[test]
    fn requests_from_peers_are_answered_and_replies_are_recognized() {
        let request = request(PEER_MAC, PEER, LOCAL);
        let reply = answer(&request, MAC, LOCAL).unwrap();
        assert_eq!(reply_from(&reply, PEER_MAC, PEER, LOCAL), Some(MAC));
        assert_eq!(&reply[..6], &PEER_MAC);

        assert_eq!(answer(&request, MAC, PEER), None);
        assert_eq!(answer(&reply, MAC, LOCAL), None);
        assert_eq!(answer(&request[..41], MAC, LOCAL), None);
        assert_eq!(
            answer(&self::request(PEER_MAC, LOCAL, LOCAL), MAC, LOCAL),
            None
        );
        let probe = self::request(PEER_MAC, Ipv4Addr::UNSPECIFIED, LOCAL);
        assert_eq!(answer(&probe, MAC, LOCAL), None);
        let mut multicast = request;
        multicast[6] |= 1;
        multicast[22] |= 1;
        assert_eq!(answer(&multicast, MAC, LOCAL), None);
        let mut elsewhere = request;
        elsewhere[..6].copy_from_slice(&PEER_MAC);
        assert_eq!(answer(&elsewhere, MAC, LOCAL), None);
    }
}
