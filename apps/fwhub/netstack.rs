// SPDX-License-Identifier: MIT
//! TCP/IP for the picker: smoltcp (0BSD) over a [`Link`] that carries Ethernet II frames, and one HTTP GET at a time
//! (http.rs), its body streamed to a sink. No hardware here: on the unit the link is the radio through seam.rs
//! (main.rs's RadioLink), and on a computer it's a simulated access point and server (tests/sloppy_host.rs).
//!
//! The address comes from outside (the station's DHCP, wifi_ip.rs, which has worked on the unit), so smoltcp needs no
//! DHCP of its own; it does ARP, IPv4, TCP and DNS.
use crate::http;
use crate::seam::ETH_MOST;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet, SocketStorage};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{dns, tcp, udp};
use smoltcp::time::{Duration, Instant};
use smoltcp::wire::{
    DnsQueryType, EthernetAddress, HardwareAddress, IpAddress, IpCidr, Ipv4Address,
};

/// The TCP receive window: what the server may send before we've read it.
/// (8 KiB: room is short with the canvas and the preview; on a LAN that still allows a few MB/s.)
pub const TCP_RX: usize = 8192;
pub const TCP_TX: usize = 512;

/// Ethernet frames in and out, polled.
pub trait Link {
    /// The next frame received into buf: its length, or 0 if none is waiting.
    fn recv(&mut self, buf: &mut [u8]) -> usize;
    /// Sends a frame.
    fn send(&mut self, frame: &[u8]);
    /// A clock in microseconds.
    fn now_us(&mut self) -> i64;
    /// Called between polls while waiting: feed the watchdog (the unit), or move the simulated world on (tests).
    fn idle(&mut self) {}
    fn cancelled(&mut self) -> bool {
        false
    }
}

/// The address, as DHCP gave it (host order, as wifi_ip.rs keeps them).
#[derive(Clone, Copy)]
pub struct Lease {
    pub mac: [u8; 6],
    pub ip: u32,
    pub netmask: u32,
    pub gateway: u32,
    pub dns: u32,
}

/// What smoltcp keeps, borrowed for as long as the stack lives: on the unit a static, all zeros but the sockets'
/// slots.
pub struct Storage<'a> {
    pub sockets: [SocketStorage<'a>; 3],
    pub tcp_rx: [u8; TCP_RX],
    pub tcp_tx: [u8; TCP_TX],
    pub udp_rx: [u8; 512],
    pub udp_tx: [u8; 64],
    pub udp_rm: [udp::PacketMetadata; 1],
    pub udp_tm: [udp::PacketMetadata; 1],
    pub dns_queries: [Option<dns::DnsQuery>; 1],
}

impl<'a> Storage<'a> {
    pub const fn new() -> Storage<'a> {
        Storage {
            sockets: [
                SocketStorage::EMPTY,
                SocketStorage::EMPTY,
                SocketStorage::EMPTY,
            ],
            tcp_rx: [0; TCP_RX],
            tcp_tx: [0; TCP_TX],
            dns_queries: [const { None }],
            udp_rx: [0; 512],
            udp_tx: [0; 64],
            udp_rm: [udp::PacketMetadata::EMPTY; 1],
            udp_tm: [udp::PacketMetadata::EMPTY; 1],
        }
    }

    /// The storage in slot, which is all zeros (a static's MaybeUninit::zeroed(), in .bss rather than the file): its
    /// sockets' slots and DNS queries made empty.
    ///
    /// # Safety
    /// slot is all zeros.
    pub unsafe fn init(slot: &'a mut MaybeUninit<Storage<'a>>) -> &'a mut Storage<'a> {
        let p = slot.as_mut_ptr();
        // Safety: the buffers are byte arrays, for which zeros are valid, and the rest is written here.
        unsafe {
            addr_of_mut!((*p).sockets).write([
                SocketStorage::EMPTY,
                SocketStorage::EMPTY,
                SocketStorage::EMPTY,
            ]);
            addr_of_mut!((*p).udp_rm).write([udp::PacketMetadata::EMPTY; 1]);
            addr_of_mut!((*p).udp_tm).write([udp::PacketMetadata::EMPTY; 1]);
            addr_of_mut!((*p).dns_queries).write([const { None }]);
            slot.assume_init_mut()
        }
    }
}

/// Why a fetch failed, without core::fmt (`code()` for the log).
#[derive(Clone, Copy, PartialEq)]
pub enum Error {
    /// The URL isn't one parse_url takes.
    Url,
    /// The name didn't resolve (or no DNS server).
    Dns,
    /// The connection couldn't start, or was refused or reset.
    Connect,
    /// Nothing moved for the idle time.
    Timeout,
}

impl Error {
    pub fn code(self) -> u32 {
        match self {
            Error::Url => 1001,
            Error::Dns => 1002,
            Error::Connect => 1003,
            Error::Timeout => 1004,
        }
    }
}

struct Dev<'d, L: Link> {
    link: &'d mut L,
    buf: &'d mut [u8; ETH_MOST],
}

struct Rx<'d>(&'d [u8]);
struct Tx<'d, L: Link>(&'d mut L);

impl RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(self.0)
    }
}

impl<L: Link> TxToken for Tx<'_, L> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = [0u8; ETH_MOST];
        let len = len.min(ETH_MOST);
        let r = f(&mut b[..len]);
        self.0.send(&b[..len]);
        r
    }
}

impl<'d, L: Link> Device for Dev<'d, L> {
    type RxToken<'a>
        = Rx<'a>
    where
        Self: 'a;
    type TxToken<'a>
        = Tx<'a, L>
    where
        Self: 'a;

    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_, L>)> {
        let n = self.link.recv(&mut self.buf[..]);
        if n == 0 {
            return None;
        }
        Some((Rx(&self.buf[..n]), Tx(&mut *self.link)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_, L>> {
        Some(Tx(&mut *self.link))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ethernet;
        c.max_transmission_unit = ETH_MOST;
        c
    }
}

fn v4(a: u32) -> Ipv4Address {
    let b = a.to_be_bytes();
    Ipv4Address::new(b[0], b[1], b[2], b[3])
}

/// The stack: one interface, a TCP socket and a DNS socket.
pub struct Net<'a> {
    iface: Interface,
    sockets: SocketSet<'a>,
    tcp: SocketHandle,
    dns: SocketHandle,
    udp: SocketHandle,
    frame: [u8; ETH_MOST],
    next_port: u16,
    /// How long nothing may move before a fetch gives up.
    pub idle_us: i64,
}

impl<'a> Net<'a> {
    /// The stack on link, with the lease's address, its gateway as the default route and its DNS server. seed varies
    /// the TCP sequence numbers and the first local port.
    pub fn new<L: Link>(
        st: &'a mut Storage<'a>,
        link: &mut L,
        lease: &Lease,
        seed: u64,
    ) -> Net<'a> {
        let mut frame = [0u8; ETH_MOST];
        let mut cfg = Config::new(HardwareAddress::Ethernet(EthernetAddress(lease.mac)));
        cfg.random_seed = seed;
        let now = Instant::from_micros(link.now_us());
        let mut iface = Interface::new(
            cfg,
            &mut Dev {
                link,
                buf: &mut frame,
            },
            now,
        );
        let prefix = lease.netmask.leading_ones() as u8;
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(v4(lease.ip)), prefix));
        });
        if lease.gateway != 0 {
            let _ = iface.routes_mut().add_default_ipv4_route(v4(lease.gateway));
        }
        let Storage {
            sockets,
            tcp_rx,
            tcp_tx,
            dns_queries,
            udp_rx,
            udp_tx,
            udp_rm,
            udp_tm,
        } = st;
        let mut set = SocketSet::new(&mut sockets[..]);
        let tcp = set.add(tcp::Socket::new(
            tcp::SocketBuffer::new(&mut tcp_rx[..]),
            tcp::SocketBuffer::new(&mut tcp_tx[..]),
        ));
        let servers = [IpAddress::Ipv4(v4(lease.dns))];
        let dns_n = if lease.dns != 0 { 1 } else { 0 };
        let dns = set.add(dns::Socket::new(&servers[..dns_n], &mut dns_queries[..]));
        let udp = set.add(udp::Socket::new(
            udp::PacketBuffer::new(&mut udp_rm[..], &mut udp_rx[..]),
            udp::PacketBuffer::new(&mut udp_tm[..], &mut udp_tx[..]),
        ));
        Net {
            iface,
            sockets: set,
            tcp,
            dns,
            udp,
            frame,
            next_port: 49152 + (seed % 16000) as u16,
            idle_us: 15_000_000,
        }
    }

    fn poll<L: Link>(&mut self, link: &mut L) {
        let now = Instant::from_micros(link.now_us());
        self.iface.poll(
            now,
            &mut Dev {
                link,
                buf: &mut self.frame,
            },
            &mut self.sockets,
        );
    }

    /// Another network joined (another WiFi chosen after the first had no catalog): its lease in place of the last
    /// one's (the address, the route, the DNS server; the neighbours forgotten), the connection to the old one dropped.
    pub fn renew(&mut self, lease: &Lease) {
        self.sockets.get_mut::<tcp::Socket>(self.tcp).abort();
        let prefix = lease.netmask.leading_ones() as u8;
        self.iface.update_ip_addrs(|a| {
            a.clear();
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(v4(lease.ip)), prefix));
        });
        self.iface.routes_mut().remove_default_ipv4_route();
        if lease.gateway != 0 {
            let _ = self
                .iface
                .routes_mut()
                .add_default_ipv4_route(v4(lease.gateway));
        }
        let servers = [IpAddress::Ipv4(v4(lease.dns))];
        self.sockets
            .get_mut::<dns::Socket>(self.dns)
            .update_servers(&servers[..usize::from(lease.dns != 0)]);
    }

    pub fn listen(&mut self, port: u16) -> bool {
        let socket = self.sockets.get_mut::<tcp::Socket>(self.tcp);
        socket.set_timeout(Some(Duration::from_secs(30)));
        socket.set_nagle_enabled(false);
        socket.set_ack_delay(None);
        socket.listen(port).is_ok()
    }
    pub fn server_open(&self) -> bool {
        self.sockets.get::<tcp::Socket>(self.tcp).is_open()
    }
    pub fn server_connected(&self) -> bool {
        self.sockets.get::<tcp::Socket>(self.tcp).is_active()
    }
    pub fn server_receivable(&self) -> bool {
        self.sockets.get::<tcp::Socket>(self.tcp).may_recv()
    }
    pub fn server_read(&mut self, b: &mut [u8]) -> usize {
        self.sockets
            .get_mut::<tcp::Socket>(self.tcp)
            .recv_slice(b)
            .unwrap_or(0)
    }
    pub fn server_write(&mut self, b: &[u8]) -> usize {
        self.sockets
            .get_mut::<tcp::Socket>(self.tcp)
            .send_slice(b)
            .unwrap_or(0)
    }
    pub fn server_close(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.tcp).close();
    }
    pub fn server_abort(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.tcp).abort();
    }
    /// The local port the next connection takes (for tests).
    pub fn next_port(&self) -> u16 {
        self.next_port
    }

    /// One poll with nothing to fetch: keeps ARP and the radio's group-key answers going between fetches.
    pub fn service<L: Link>(&mut self, link: &mut L) {
        self.poll(link);
    }

    /// The host's IPv4 address: as written, or asked of the DNS server.
    fn resolve<L: Link>(&mut self, link: &mut L, host: &[u8]) -> Result<Ipv4Address, Error> {
        if let Some(a) = http::parse_ipv4(host) {
            return Ok(Ipv4Address::new(a[0], a[1], a[2], a[3]));
        }
        let name = core::str::from_utf8(host).map_err(|_| Error::Url)?;
        let q = {
            let s = self.sockets.get_mut::<dns::Socket>(self.dns);
            s.start_query(self.iface.context(), name, DnsQueryType::A)
                .map_err(|_| Error::Dns)?
        };
        let t0 = link.now_us();
        loop {
            if link.cancelled() {
                return Err(Error::Timeout);
            }
            self.poll(link);
            match self
                .sockets
                .get_mut::<dns::Socket>(self.dns)
                .get_query_result(q)
            {
                Ok(addrs) => {
                    for a in addrs.iter() {
                        #[allow(irrefutable_let_patterns)]
                        if let IpAddress::Ipv4(v) = a {
                            return Ok(*v);
                        }
                    }
                    return Err(Error::Dns);
                }
                Err(dns::GetQueryResultError::Pending) => {}
                Err(_) => return Err(Error::Dns),
            }
            if link.now_us() - t0 > self.idle_us {
                self.sockets
                    .get_mut::<dns::Socket>(self.dns)
                    .cancel_query(q);
                return Err(Error::Dns);
            }
            link.idle();
        }
    }
}

impl Net<'_> {
    pub fn connect<L: Link>(&mut self, link: &mut L, host: &[u8], port: u16) -> Result<(), Error> {
        self.abort(link);
        let addr = self.resolve(link, host)?;
        let local = self.next_port;
        self.next_port = if local >= 65000 { 49152 } else { local + 1 };
        let s = self.sockets.get_mut::<tcp::Socket>(self.tcp);
        s.set_timeout(Some(Duration::from_secs(20)));
        s.set_nagle_enabled(false);
        s.set_ack_delay(None);
        s.connect(self.iface.context(), (IpAddress::Ipv4(addr), port), local)
            .map_err(|_| Error::Connect)?;
        let start = link.now_us();
        loop {
            self.poll(link);
            let s = self.sockets.get_mut::<tcp::Socket>(self.tcp);
            if s.state() == tcp::State::Established {
                return Ok(());
            }
            if !s.is_active() {
                return Err(Error::Connect);
            }
            if link.cancelled() || link.now_us() - start > 20_000_000 {
                return Err(Error::Timeout);
            }
            link.idle();
        }
    }
    pub fn read(&mut self, b: &mut [u8]) -> Result<usize, Error> {
        let s = self.sockets.get_mut::<tcp::Socket>(self.tcp);
        if !s.can_recv() {
            return Ok(0);
        }
        s.recv_slice(b).map_err(|_| Error::Connect)
    }
    pub fn write(&mut self, b: &[u8]) -> Result<usize, Error> {
        let s = self.sockets.get_mut::<tcp::Socket>(self.tcp);
        if !s.can_send() {
            return Ok(0);
        }
        s.send_slice(b).map_err(|_| Error::Connect)
    }
    pub fn ended(&self) -> bool {
        let s = self.sockets.get::<tcp::Socket>(self.tcp);
        !s.is_active() || (!s.may_recv() && !s.can_recv())
    }
    pub fn abort<L: Link>(&mut self, link: &mut L) {
        self.sockets.get_mut::<tcp::Socket>(self.tcp).abort();
        self.poll(link);
    }
    pub fn sntp<L: Link>(
        &mut self,
        link: &mut L,
        nonce: [u8; 8],
        floor: u32,
    ) -> Result<u32, Error> {
        let addr = self.resolve(link, b"time.cloudflare.com")?;
        let s = self.sockets.get_mut::<udp::Socket>(self.udp);
        s.close();
        s.bind(49151).map_err(|_| Error::Connect)?;
        let mut q = [0u8; 48];
        q[0] = 0x23;
        q[40..48].copy_from_slice(&nonce);
        s.send_slice(&q[..], (IpAddress::Ipv4(addr), 123))
            .map_err(|_| Error::Connect)?;
        let start = link.now_us();
        let result = loop {
            self.poll(link);
            let s = self.sockets.get_mut::<udp::Socket>(self.udp);
            if s.can_recv() {
                let (b, from) = s.recv().map_err(|_| Error::Connect)?;
                if from.endpoint.addr == IpAddress::Ipv4(addr) && from.endpoint.port == 123 {
                    if let Some(t) = crate::time::reply(b, nonce, floor) {
                        break Ok(t);
                    }
                }
            }
            if link.cancelled() || link.now_us() - start > 10_000_000 {
                break Err(Error::Timeout);
            }
            link.idle();
        };
        self.sockets.get_mut::<udp::Socket>(self.udp).close();
        result
    }
}
