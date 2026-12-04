"""Isolated Ethernet fixture for the guest default-route and DNS acceptance test."""

import socket
import struct

GATEWAY_MAC = bytes.fromhex("52550a000202")
BROADCAST = b"\xff" * 6
GATEWAY = socket.inet_aton("10.0.2.2")
CLIENT = socket.inet_aton("10.0.2.15")
DNS = socket.inet_aton("198.51.100.53")
PEER = socket.inet_aton("203.0.113.7")
PORT = 9900
DHCP_MAGIC = bytes([99, 130, 83, 99])
QUESTION = b"\x04peer\x04nova\x04test\x00\x00\x01\x00\x01"


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(word for (word,) in struct.iter_unpack("!H", data))
    while total >> 16:
        total = (total & 0xffff) + (total >> 16)
    return total ^ 0xffff


def ethernet(destination, protocol, body):
    return (destination + GATEWAY_MAC + struct.pack("!H", protocol) + body).ljust(60, b"\0")


def ipv4(destination_mac, source, destination, protocol, body):
    header = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(body), 0, 0x4000,
                         64, protocol, 0, source, destination)
    header = header[:10] + struct.pack("!H", checksum(header)) + header[12:]
    return ethernet(destination_mac, 0x800, header + body)


def udp(mac, source, destination, source_port, destination_port, data):
    datagram = struct.pack("!HHHH", source_port, destination_port, 8 + len(data), 0) + data
    return ipv4(mac, source, destination, 17, datagram)


def dhcp(mac, request):
    assert request[0:3] == bytes([1, 1, 6]) and request[28:34] == mac
    assert request[236:240] == DHCP_MAGIC and request[240:242] == bytes([53, 1])
    kind = request[242]
    assert kind in (1, 3)
    if kind == 3:
        assert request[243:255] == bytes([50, 4]) + CLIENT + bytes([54, 4]) + GATEWAY
    reply = bytearray(240)
    reply[0:3] = bytes([2, 1, 6])
    reply[4:8] = request[4:8]
    reply[16:20] = CLIENT
    reply[28:34] = mac
    reply[236:240] = DHCP_MAGIC
    options = (bytes([53, 1, 2 if kind == 1 else 5, 54, 4]) + GATEWAY
               + bytes([1, 4, 255, 255, 255, 0, 3, 4]) + GATEWAY
               + bytes([6, 4]) + DNS + bytes([51, 4]) + struct.pack("!I", 600)
               + bytes([255]))
    return udp(BROADCAST, GATEWAY, BROADCAST[:4], 67, 68, bytes(reply) + options)


def handle(frame):
    mac = frame[6:12]
    if frame[12:14] == b"\x08\x06":
        arp = frame[14:42]
        if arp[6:8] != b"\x00\x01":
            return None
        assert arp[24:28] == GATEWAY, f"unexpected ARP target {arp[24:28]!r}"
        return ethernet(mac, 0x806, arp[:6] + b"\x00\x02" + GATEWAY_MAC + GATEWAY
                        + mac + arp[14:18])
    if frame[12:14] != b"\x08\x00":
        return None
    packet = frame[14:]
    source, destination = packet[12:16], packet[16:20]
    payload = packet[20:struct.unpack_from("!H", packet, 2)[0]]
    if packet[9] == 1 and destination == GATEWAY:
        assert source == CLIENT and frame[:6] == GATEWAY_MAC and payload[0] == 8
        reply = b"\0\0\0\0" + payload[4:]
        reply = reply[:2] + struct.pack("!H", checksum(reply)) + reply[4:]
        return ipv4(mac, GATEWAY, CLIENT, 1, reply)
    if packet[9] != 17:
        return None
    source_port, port, size, _ = struct.unpack_from("!HHHH", payload)
    data = payload[8:size]
    if (source_port, port) == (68, 67):
        return dhcp(mac, data)
    assert source == CLIENT and frame[:6] == GATEWAY_MAC
    if destination == DNS and port == 53:
        question = data[12:]
        assert question.lower() == QUESTION
        response = (data[:2] + b"\x81\x80\0\x01\0\x01\0\0\0\0" + question
                    + b"\xc0\x0c\0\x01\0\x01\0\0\0\x3c\0\x04" + PEER)
        return udp(mac, DNS, CLIENT, 53, source_port, response)
    assert destination == PEER and port == PORT and data == b"nova"
    return udp(mac, PEER, CLIENT, PORT, source_port, b"via gateway")


with socket.socket() as server:
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    print(server.getsockname()[1], flush=True)
    connection, _ = server.accept()
    with connection, connection.makefile("rb") as stream:
        while header := stream.read(4):
            length = struct.unpack("!I", header)[0]
            if not 14 <= length <= 2048:
                raise ValueError(f"invalid Ethernet frame length {length}")
            frame = stream.read(length)
            if len(frame) != length:
                raise ValueError("truncated Ethernet frame")
            reply = handle(frame)
            if reply is not None:
                connection.sendall(struct.pack("!I", len(reply)) + reply)
