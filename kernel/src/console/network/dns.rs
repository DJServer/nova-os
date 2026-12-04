use core::{
    fmt::{self, Write},
    net::{Ipv4Addr, SocketAddrV4},
    sync::atomic::{AtomicU16, Ordering},
};

use nova_abi::net::dns::{self, MAX_PACKET, Name};

use super::{ipv4, udp};

const DNS_PORT: u16 = 53;

// The synchronous BSP console allocates one query ID per lookup.
static NEXT_ID: AtomicU16 = AtomicU16::new(1);

pub(in crate::console) fn lookup_command(terminal: &mut impl Write, input: &str) -> fmt::Result {
    if let Some(address) = lookup(terminal, input)? {
        write!(terminal, "DNS: {input} = {address}.\r\n")?;
    }
    Ok(())
}

pub(in crate::console) fn peer_command(terminal: &mut impl Write, input: &str) -> fmt::Result {
    let Some((host, port)) = input.rsplit_once(':') else {
        return terminal.write_str("Usage: net peer <host:port>.\r\n");
    };
    let Ok(port @ 1..) = port.parse::<u16>() else {
        return terminal.write_str("Usage: net peer <host:port>.\r\n");
    };
    let address = match host.parse::<Ipv4Addr>() {
        Ok(address) => address,
        Err(_) => {
            let Some(address) = lookup(terminal, host)? else {
                return Ok(());
            };
            write!(terminal, "DNS: {host} = {address}.\r\n")?;
            address
        }
    };
    let peer = SocketAddrV4::new(address, port);
    match super::super::devices(|devices| devices.network.set_peer(peer)) {
        Ok(peer) => write!(terminal, "UDP peer: {peer}.\r\n"),
        Err(()) => terminal.write_str("Choose a reachable unicast peer after net ipv4.\r\n"),
    }
}

fn lookup(terminal: &mut impl Write, input: &str) -> Result<Option<Ipv4Addr>, fmt::Error> {
    let Some(name) = Name::parse(input) else {
        terminal.write_str("DNS: invalid host name.\r\n")?;
        return Ok(None);
    };
    let (config, physical) =
        super::super::devices(|devices| (devices.network, devices.network_dma));
    let Some(lease) = config.lease else {
        terminal.write_str("DNS: run net ipv4 first.\r\n")?;
        return Ok(None);
    };
    let Some(server) = lease.dns else {
        terminal.write_str("DNS: DHCP supplied no reachable server.\r\n")?;
        return Ok(None);
    };

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut request = [0; MAX_PACKET];
    let query = dns::query(name, id, &mut request);
    let mut reply = [0; MAX_PACKET];
    let result = super::with_adapter(physical, |queues, mac| {
        if ipv4::acquire(queues, mac)?.ok() != Some(lease) {
            return Ok(Err(nova_abi::user::TASK_NETWORK_UNAVAILABLE));
        }
        udp::datagram(
            queues,
            mac,
            lease,
            SocketAddrV4::new(server, DNS_PORT),
            query,
            &mut reply,
        )
    });
    match result {
        Ok(Ok(count)) => {
            let address = dns::answer(&reply[..count], name, id);
            if address.is_none() {
                terminal.write_str("DNS: no valid IPv4 answer.\r\n")?;
            }
            Ok(address)
        }
        Ok(Err(_)) => {
            terminal.write_str("DNS: lookup failed on the configured network.\r\n")?;
            Ok(None)
        }
        Err(error) => {
            error.report(terminal)?;
            Ok(None)
        }
    }
}
