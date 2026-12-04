use nova_abi::net::tcp::{ACK, FIN, PSH, RST, SYN};
use nova_abi::user::{
    TASK_CONNECTION_RESET, TASK_NETWORK_ERROR, TASK_NETWORK_TIMEOUT, TASK_NETWORK_UNAVAILABLE,
    TASK_TCP_CLOSED, TCP_MAX_PAYLOAD,
};
use nova_hal::virtio_net::{QueueError, QueueSession};

use super::{ATTEMPTS, Config, EVENTS_PER_ATTEMPT, Handshake, Link, connect};

pub(crate) struct Stream {
    session: QueueSession,
    link: Link,
    send_next: u32,
    receive_next: u32,
    send_window: u16,
    mss: usize,
    local_fin: bool,
    peer_fin: bool,
    reset: bool,
    buffered: usize,
    buffer: [u8; TCP_MAX_PAYLOAD],
}

impl Stream {
    pub(in crate::console) fn open(config: Config, physical: Option<u64>) -> Result<Self, u64> {
        let (lease, peer) = super::super::peer_config(config)?;
        let (mut session, mac) =
            super::super::open_adapter(physical).map_err(|_| TASK_NETWORK_ERROR)?;
        if super::super::ipv4::acquire(session.queues(), mac)
            .map_err(device_error)?
            .ok()
            != Some(lease)
        {
            return Err(TASK_NETWORK_UNAVAILABLE);
        }
        let Handshake {
            link,
            initial,
            reply,
        } = connect(session.queues(), mac, lease, peer).map_err(device_error)??;
        let mut stream = Self {
            session,
            link,
            send_next: initial.wrapping_add(1),
            receive_next: reply.sequence.wrapping_add(1),
            send_window: reply.window,
            mss: usize::from(reply.mss.unwrap_or(536)),
            local_fin: false,
            peer_fin: false,
            reset: false,
            buffered: 0,
            buffer: [0; TCP_MAX_PAYLOAD],
        };
        stream.acknowledge(stream.send_next)?;
        Ok(stream)
    }

    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, u64> {
        if self.buffered == 0 && !self.peer_fin {
            for _ in 0..EVENTS_PER_ATTEMPT {
                if self.receive(self.send_next, self.send_next)?.is_none() {
                    break;
                }
                if self.buffered != 0 || self.peer_fin {
                    break;
                }
            }
        }
        if self.buffered == 0 {
            return if self.peer_fin {
                Ok(0)
            } else {
                Err(TASK_NETWORK_TIMEOUT)
            };
        }
        let count = output.len().min(self.buffered);
        output[..count].copy_from_slice(&self.buffer[..count]);
        self.buffer.copy_within(count..self.buffered, 0);
        self.buffered -= count;
        self.acknowledge(self.send_next)?;
        Ok(count)
    }

    pub fn write(&mut self, input: &[u8]) -> Result<usize, u64> {
        if self.local_fin {
            return Err(TASK_TCP_CLOSED);
        }
        // A zero-window update can arrive while the application is computing.
        for _ in 0..EVENTS_PER_ATTEMPT {
            if self.send_window != 0 {
                break;
            }
            if self.receive(self.send_next, self.send_next)?.is_none() {
                break;
            }
        }
        let length = input.len().min(self.mss).min(usize::from(self.send_window));
        if length == 0 {
            return Err(TASK_NETWORK_TIMEOUT);
        }
        self.send_data(&input[..length], PSH)?;
        Ok(length)
    }

    pub fn finish(&mut self) -> Result<(), u64> {
        if !self.local_fin {
            self.send_data(&[], FIN)?;
            self.local_fin = true;
        }
        Ok(())
    }

    pub fn close(mut self) -> Result<(), u64> {
        if !self.reset && (!self.local_fin || !self.peer_fin) {
            let _ = self.send(self.send_next, RST | ACK, &[]);
        }
        self.session.close().map_err(device_error)
    }

    fn send_data(&mut self, data: &[u8], flag: u8) -> Result<(), u64> {
        let start = self.send_next;
        let end = start.wrapping_add(data.len() as u32 + u32::from(flag == FIN));
        for _ in 0..ATTEMPTS {
            let offset = self.send_next.wrapping_sub(start) as usize;
            self.send(self.send_next, ACK | flag, &data[offset..])?;
            for _ in 0..EVENTS_PER_ATTEMPT {
                let Some(ack) = self.receive(self.send_next, end)? else {
                    break;
                };
                self.send_next = ack;
                if ack == end {
                    return Ok(());
                }
            }
        }
        Err(TASK_NETWORK_TIMEOUT)
    }

    fn receive(&mut self, acknowledged: u32, sent: u32) -> Result<Option<u32>, u64> {
        let Some(segment) = self
            .link
            .receive(self.session.queues(), |_, _| true)
            .map_err(device_error)?
        else {
            return Ok(None);
        };
        let header = segment.header;
        if header.sequence != self.receive_next {
            self.acknowledge(sent)?;
            return Ok(Some(acknowledged));
        }
        if header.flags & RST != 0 {
            self.reset = true;
            return Err(TASK_CONNECTION_RESET);
        }
        if header.flags & (SYN | ACK) != ACK
            || header.acknowledgment.wrapping_sub(acknowledged) > sent.wrapping_sub(acknowledged)
        {
            self.acknowledge(sent)?;
            return Ok(Some(acknowledged));
        }
        self.send_window = header.window;
        let closing = header.flags & FIN != 0;
        if segment.length != 0 || closing {
            if !self.peer_fin && segment.length <= self.buffer.len() - self.buffered {
                let end = self.buffered + segment.length;
                self.buffer[self.buffered..end].copy_from_slice(&segment.bytes[..segment.length]);
                self.buffered = end;
                self.receive_next = self
                    .receive_next
                    .wrapping_add(segment.length as u32 + u32::from(closing));
                self.peer_fin = closing;
            }
            self.acknowledge(sent)?;
        }
        Ok(Some(header.acknowledgment))
    }

    fn acknowledge(&mut self, sent: u32) -> Result<(), u64> {
        self.send(sent, ACK, &[])
    }

    fn send(&mut self, sequence: u32, flags: u8, data: &[u8]) -> Result<(), u64> {
        let window = (self.buffer.len() - self.buffered) as u16;
        let header = self.link.header(sequence, self.receive_next, flags, window);
        self.link
            .send(self.session.queues(), header, data)
            .map_err(device_error)
    }
}

fn device_error(_: QueueError) -> u64 {
    TASK_NETWORK_ERROR
}
