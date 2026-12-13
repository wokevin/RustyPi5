// SPDX-License-Identifier: MIT OR Apache-2.0

//! Opt-in outbound TCP over the existing exclusively owned Ethernet link.
//!
//! This provides no DNS, TLS, authentication, user syscall, or Internet policy.

use super::{stack::MAX_FRAME, Link};
use alloc::{vec, vec::Vec};
use smoltcp::{
    iface::{Config as InterfaceConfig, Interface, SocketHandle, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::tcp,
    time::Instant,
    wire::{EthernetAddress, IpAddress, IpCidr, Ipv4Address},
};

/// Kernel-authorized addresses and ports for a single outbound connection.
#[derive(Clone, Copy)]
pub struct Config {
    /// Local IPv4 address.
    pub local: [u8; 4],
    /// Prefix length of the local network.
    pub prefix_len: u8,
    /// IPv4 next-hop router.
    pub gateway: [u8; 4],
    /// Remote IPv4 address.
    pub remote: [u8; 4],
    /// Local TCP port, selected by trusted code.
    pub local_port: u16,
    /// Remote TCP port, selected by trusted code.
    pub remote_port: u16,
    /// Unpredictable seed supplied by a trusted entropy source.
    pub random_seed: u64,
}

fn unicast(address: [u8; 4]) -> bool {
    address[0] != 0 && address[0] < 224 && address != [255; 4]
}

fn same_subnet(a: [u8; 4], b: [u8; 4], prefix: u8) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    u32::from_be_bytes(a) & mask == u32::from_be_bytes(b) & mask
}

struct Adapter<'a, L> {
    link: &'a mut L,
    config: Config,
    error: Option<&'static str>,
    budget: usize,
}

struct Receive([u8; MAX_FRAME], usize);
struct Transmit<'a, L> {
    link: &'a mut L,
    config: Config,
    error: &'a mut Option<&'static str>,
}

fn allowed(frame: &[u8], config: Config, outbound: bool) -> bool {
    if frame.len() < 42 {
        return false;
    }
    match &frame[12..14] {
        [0x08, 0x06] => {
            let next_hop = if same_subnet(config.local, config.remote, config.prefix_len) {
                config.remote
            } else {
                config.gateway
            };
            frame[14..20] == [0, 1, 8, 0, 6, 4]
                && if outbound {
                    frame[28..32] == config.local && frame[38..42] == next_hop
                } else {
                    frame[28..32] == next_hop && frame[38..42] == config.local
                }
        }
        [0x08, 0x00] => {
            if frame[14] != 0x45
                || frame[23] != 6
                || frame.len() < 54
                || u16::from_be_bytes([frame[20], frame[21]]) & 0x3fff != 0
            {
                return false;
            }
            let (source, destination, source_port, destination_port) = if outbound {
                (
                    config.local,
                    config.remote,
                    config.local_port,
                    config.remote_port,
                )
            } else {
                (
                    config.remote,
                    config.local,
                    config.remote_port,
                    config.local_port,
                )
            };
            frame[26..30] == source
                && frame[30..34] == destination
                && frame[34..36] == source_port.to_be_bytes()
                && frame[36..38] == destination_port.to_be_bytes()
        }
        _ => false,
    }
}

impl RxToken for Receive {
    fn consume<R, F>(mut self, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        f(&mut self.0[..self.1])
    }
}

impl<L: Link> TxToken for Transmit<'_, L> {
    fn consume<R, F>(self, length: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut frame = [0; MAX_FRAME];
        let output = f(&mut frame[..length]);
        if !allowed(&frame[..length], self.config, true) {
            *self.error = Some("TCP output denied by network policy");
        } else if let Err(error) = self.link.send(&frame[..length]) {
            *self.error = Some(error);
        }
        output
    }
}

impl<L: Link> Device for Adapter<'_, L> {
    type RxToken<'a> = Receive where Self: 'a;
    type TxToken<'a> = Transmit<'a, L> where Self: 'a;

    fn receive(&mut self, _: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        while self.budget != 0 {
            self.budget -= 1;
            let mut frame = [0; MAX_FRAME];
            let length = self.link.receive(&mut frame)?;
            if length > MAX_FRAME {
                self.error = Some("Network device returned an invalid frame length");
                return None;
            }
            if allowed(&frame[..length], self.config, false) {
                return Some((
                    Receive(frame, length),
                    Transmit {
                        link: self.link,
                        config: self.config,
                        error: &mut self.error,
                    },
                ));
            }
        }
        None
    }

    fn transmit(&mut self, _: Instant) -> Option<Self::TxToken<'_>> {
        Some(Transmit {
            link: self.link,
            config: self.config,
            error: &mut self.error,
        })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = MAX_FRAME;
        caps
    }
}

/// Result of a nonblocking TCP receive operation.
#[derive(Debug, PartialEq, Eq)]
pub enum ReceiveStatus {
    /// Bytes were copied to the caller's buffer.
    Data(usize),
    /// No bytes are currently available; poll again.
    Pending,
    /// The peer closed its sending half after all buffered bytes were read.
    EndOfStream,
}

/// One outbound TCP connection owned by the network worker.
///
/// This connection is not encrypted or authenticated. Poll it using a monotonic
/// millisecond clock, including when no input is available.
pub struct Connection {
    config: Config,
    interface: Interface,
    sockets: SocketSet<'static>,
    handle: SocketHandle,
    last_time: u64,
    error: Option<&'static str>,
}

impl Connection {
    pub(super) fn connect<L: Link>(link: &mut L, config: Config) -> Result<Self, &'static str> {
        if !unicast(config.local)
            || !unicast(config.gateway)
            || !unicast(config.remote)
            || config.prefix_len > 32
            || config.local_port < 49152
            || config.remote_port == 0
            || config.random_seed == 0
        {
            return Err("Invalid TCP endpoint or entropy seed");
        }
        if !same_subnet(config.local, config.gateway, config.prefix_len)
            || config.local == config.gateway
            || config.local == config.remote
        {
            return Err("Invalid TCP route");
        }
        let mac = link.mac();
        if mac == [0; 6] || mac[0] & 1 != 0 {
            return Err("Invalid Ethernet address");
        }
        let mut device = Adapter {
            link,
            config,
            error: None,
            budget: 0,
        };
        let mut iface_config = InterfaceConfig::new();
        iface_config.hardware_addr = Some(EthernetAddress(mac).into());
        iface_config.random_seed = config.random_seed;
        let mut interface = Interface::new(iface_config, &mut device);
        let mut addresses_valid = true;
        interface.update_ip_addrs(|addresses| {
            if addresses
                .push(IpCidr::new(
                    IpAddress::Ipv4(Ipv4Address::from_bytes(&config.local)),
                    config.prefix_len,
                ))
                .is_err()
            {
                addresses_valid = false;
            }
        });
        if !addresses_valid {
            return Err("TCP interface address capacity exceeded");
        }
        interface
            .routes_mut()
            .add_default_ipv4_route(Ipv4Address::from_bytes(&config.gateway))
            .map_err(|_| "TCP route capacity exceeded")?;
        let receive = tcp::SocketBuffer::new(vec![0; 8192]);
        let transmit = tcp::SocketBuffer::new(vec![0; 8192]);
        let mut sockets = SocketSet::new(Vec::new());
        let handle = sockets.add(tcp::Socket::new(receive, transmit));
        sockets
            .get_mut::<tcp::Socket>(handle)
            .connect(
                interface.context(),
                (
                    IpAddress::Ipv4(Ipv4Address::from_bytes(&config.remote)),
                    config.remote_port,
                ),
                config.local_port,
            )
            .map_err(|_| "TCP connection setup failed")?;
        Ok(Self {
            config,
            interface,
            sockets,
            handle,
            last_time: 0,
            error: None,
        })
    }

    /// Process up to 16 inbound frames using a nondecreasing millisecond clock.
    pub(super) fn poll<L: Link>(&mut self, link: &mut L, now_ms: u64) -> Result<(), &'static str> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if now_ms < self.last_time || now_ms > i64::MAX as u64 {
            self.error = Some("Invalid TCP clock");
            return Err("Invalid TCP clock");
        }
        if !link.link_up() {
            self.error = Some("Network link is down");
            return Err("Network link is down");
        }
        self.last_time = now_ms;
        let mut device = Adapter {
            link,
            config: self.config,
            error: None,
            budget: 16,
        };
        self.interface.poll(
            Instant::from_millis(now_ms as i64),
            &mut device,
            &mut self.sockets,
        );
        self.error = device.error;
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(())
    }

    /// Whether TCP has completed its handshake and can send data.
    pub fn can_send(&self) -> bool {
        self.error.is_none() && self.sockets.get::<tcp::Socket>(self.handle).can_send()
    }

    /// Whether the TCP socket is active, including during connection setup.
    pub fn is_active(&self) -> bool {
        self.error.is_none() && self.sockets.get::<tcp::Socket>(self.handle).is_active()
    }

    /// Queue bytes for transmission, returning the number accepted.
    pub fn send(&mut self, bytes: &[u8]) -> Result<usize, &'static str> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.sockets
            .get_mut::<tcp::Socket>(self.handle)
            .send_slice(bytes)
            .map_err(|_| "TCP cannot send")
    }

    /// Read available bytes, returning the number copied.
    pub fn receive(&mut self, output: &mut [u8]) -> Result<usize, &'static str> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.sockets
            .get_mut::<tcp::Socket>(self.handle)
            .recv_slice(output)
            .map_err(|_| "TCP cannot receive")
    }

    /// Read bytes without confusing an idle connection with a peer's FIN.
    ///
    /// A closed socket whose orderly shutdown was not observed is an error,
    /// including connection failure or reset. An empty output buffer is invalid.
    pub fn receive_status(&mut self, output: &mut [u8]) -> Result<ReceiveStatus, &'static str> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if output.is_empty() {
            return Err("TCP receive buffer is empty");
        }
        let socket = self.sockets.get_mut::<tcp::Socket>(self.handle);
        if socket.can_recv() {
            let count = socket
                .recv_slice(output)
                .map_err(|_| "TCP cannot receive")?;
            return Ok(ReceiveStatus::Data(count));
        }
        match socket.state() {
            tcp::State::SynSent
            | tcp::State::Established
            | tcp::State::FinWait1
            | tcp::State::FinWait2 => Ok(ReceiveStatus::Pending),
            tcp::State::CloseWait
            | tcp::State::Closing
            | tcp::State::LastAck
            | tcp::State::TimeWait => Ok(ReceiveStatus::EndOfStream),
            _ => Err("TCP connection closed or reset"),
        }
    }

    /// Begin an orderly TCP close; continue polling to send the FIN.
    pub fn close(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.handle).close();
    }
}
