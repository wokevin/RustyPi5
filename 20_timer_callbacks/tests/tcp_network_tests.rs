// SPDX-License-Identifier: MIT OR Apache-2.0

extern crate alloc;
extern crate smoltcp;

#[allow(
    dead_code,
    clippy::assertions_on_constants,
    clippy::manual_range_contains
)]
#[path = "../kernel/src/network.rs"]
mod network;

use network::{
    stack::{Policy, MAX_FRAME},
    tcp, Link, Network,
};
use smoltcp::{
    iface::{Config, Interface, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::tcp as peer_tcp,
    time::Instant,
    wire::{EthernetAddress, IpAddress, IpCidr, Ipv4Address},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

const GUEST: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
type Queue = Rc<RefCell<VecDeque<Vec<u8>>>>;

struct Wire {
    incoming: Queue,
    outgoing: Queue,
    mac: [u8; 6],
}
impl Link for Wire {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }
    fn link_up(&self) -> bool {
        true
    }
    fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        self.outgoing.borrow_mut().push_back(frame.to_vec());
        Ok(())
    }
    fn receive(&mut self, output: &mut [u8; MAX_FRAME]) -> Option<usize> {
        let frame = self.incoming.borrow_mut().pop_front()?;
        output[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }
}
struct Rx(Vec<u8>);
struct Tx(Queue);
impl RxToken for Rx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(mut self, f: F) -> R {
        f(&mut self.0)
    }
}
impl TxToken for Tx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, length: usize, f: F) -> R {
        let mut frame = vec![0; length];
        let result = f(&mut frame);
        self.0.borrow_mut().push_back(frame);
        result
    }
}
impl Device for Wire {
    type RxToken<'a> = Rx where Self: 'a;
    type TxToken<'a> = Tx where Self: 'a;
    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx)> {
        self.incoming
            .borrow_mut()
            .pop_front()
            .map(|frame| (Rx(frame), Tx(self.outgoing.clone())))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx> {
        Some(Tx(self.outgoing.clone()))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = MAX_FRAME;
        caps
    }
}

fn configuration() -> tcp::Config {
    tcp::Config {
        local: [10, 0, 2, 15],
        prefix_len: 24,
        gateway: [10, 0, 2, 2],
        remote: [10, 0, 2, 2],
        local_port: 49153,
        remote_port: 8082,
        random_seed: 12345,
    }
}

#[test]
fn exchanges_bytes_over_existing_link_and_preserves_udp_policy() {
    let to_peer = Queue::default();
    let to_guest = Queue::default();
    let guest = Wire {
        incoming: to_guest.clone(),
        outgoing: to_peer.clone(),
        mac: GUEST,
    };
    let mut peer = Wire {
        incoming: to_peer,
        outgoing: to_guest,
        mac: PEER,
    };
    let mut config = Config::new();
    config.hardware_addr = Some(EthernetAddress(PEER).into());
    let mut interface = Interface::new(config, &mut peer);
    interface.update_ip_addrs(|addresses| {
        addresses
            .push(IpCidr::new(
                IpAddress::Ipv4(Ipv4Address::new(10, 0, 2, 2)),
                24,
            ))
            .unwrap()
    });
    let socket = peer_tcp::Socket::new(
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
    );
    let mut sockets = SocketSet::new(vec![]);
    let handle = sockets.add(socket);
    sockets
        .get_mut::<peer_tcp::Socket>(handle)
        .listen(8082)
        .unwrap();
    let mut network = Network::new(guest, 1, Policy::deny_all());
    {
        let mut config = configuration();
        config.gateway = [10, 0, 2, 1];
        network.connect_tcp(config).unwrap();
        assert_eq!(network.reset(b"udp"), Err("Network request is busy"));
        assert_eq!(network.drain_idle(), Err("Network request is active"));
        let mut sent = false;
        let mut echoed = Vec::new();
        let mut ended = false;
        assert_eq!(
            network.tcp().unwrap().receive_status(&mut []),
            Err("TCP receive buffer is empty")
        );
        assert_eq!(
            network.tcp().unwrap().receive_status(&mut [0; 8]),
            Ok(tcp::ReceiveStatus::Pending)
        );
        for now in (0..10000).step_by(10) {
            network.poll_tcp(now).unwrap();
            interface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
            let socket = sockets.get_mut::<peer_tcp::Socket>(handle);
            let client = network.tcp().unwrap();
            if client.can_send() && !sent {
                assert_eq!(client.send(b"git request").unwrap(), 11);
                sent = true;
            }
            if socket.can_recv() {
                let mut data = [0; 32];
                let length = socket.recv_slice(&mut data).unwrap();
                assert_eq!(&data[..length], b"git request");
                assert_eq!(socket.send_slice(b"git reply").unwrap(), 9);
                socket.close();
            }
            let mut answer = [0; 3];
            match client.receive_status(&mut answer).unwrap() {
                tcp::ReceiveStatus::Data(length) => echoed.extend_from_slice(&answer[..length]),
                tcp::ReceiveStatus::Pending => (),
                tcp::ReceiveStatus::EndOfStream => {
                    assert_eq!(echoed, b"git reply", "EOF preceded buffered data");
                    ended = true;
                    break;
                }
            }
        }
        assert!(sent && ended, "TCP exchange did not complete");
    }
    network.end_tcp().unwrap();
    assert!(
        network.start(0).is_err(),
        "TCP must not loosen UDP's deny policy"
    );
}

#[test]
fn rejects_invalid_endpoints_without_sending() {
    let outbound = Queue::default();
    let link = Wire {
        incoming: Queue::default(),
        outgoing: outbound.clone(),
        mac: GUEST,
    };
    let mut network = Network::new(link, 1, Policy::deny_all());
    let mut config = configuration();
    config.random_seed = 0;
    assert!(network.connect_tcp(config).is_err());
    config = configuration();
    config.remote = [255; 4];
    assert!(network.connect_tcp(config).is_err());
    config = configuration();
    config.gateway = [192, 0, 2, 1];
    assert!(network.connect_tcp(config).is_err());
    assert!(outbound.borrow().is_empty());
}

#[test]
fn off_subnet_destination_resolves_gateway_and_clock_cannot_regress() {
    let outbound = Queue::default();
    let link = Wire {
        incoming: Queue::default(),
        outgoing: outbound.clone(),
        mac: GUEST,
    };
    let mut network = Network::new(link, 1, Policy::deny_all());
    let mut config = configuration();
    config.remote = [192, 0, 2, 1];
    network.connect_tcp(config).unwrap();
    network.poll_tcp(100).unwrap();
    let frames = outbound.borrow();
    let arp = frames.front().expect("ARP request to gateway");
    assert_eq!(&arp[12..14], &[0x08, 0x06]);
    assert_eq!(&arp[38..42], &config.gateway);
    drop(frames);
    assert_eq!(network.poll_tcp(99), Err("Invalid TCP clock"));
    assert_eq!(network.poll_tcp(101), Err("Invalid TCP clock"));
    let client = network.tcp().unwrap();
    assert!(!client.is_active());
    assert!(!client.can_send());
    assert_eq!(client.send(b"test"), Err("Invalid TCP clock"));
    assert_eq!(client.receive(&mut [0; 8]), Err("Invalid TCP clock"));
    assert_eq!(client.receive_status(&mut [0; 8]), Err("Invalid TCP clock"));
    network.end_tcp().unwrap();
}

#[test]
fn reset_is_not_reported_as_end_of_stream() {
    let to_peer = Queue::default();
    let to_guest = Queue::default();
    let guest = Wire {
        incoming: to_guest.clone(),
        outgoing: to_peer.clone(),
        mac: GUEST,
    };
    let mut peer = Wire {
        incoming: to_peer,
        outgoing: to_guest,
        mac: PEER,
    };
    let mut config = Config::new();
    config.hardware_addr = Some(EthernetAddress(PEER).into());
    let mut interface = Interface::new(config, &mut peer);
    interface.update_ip_addrs(|addresses| {
        addresses
            .push(IpCidr::new(
                IpAddress::Ipv4(Ipv4Address::new(10, 0, 2, 2)),
                24,
            ))
            .unwrap();
    });
    let mut sockets = SocketSet::new(vec![]);
    let handle = sockets.add(peer_tcp::Socket::new(
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
    ));
    sockets
        .get_mut::<peer_tcp::Socket>(handle)
        .listen(8082)
        .unwrap();
    let mut network = Network::new(guest, 1, Policy::deny_all());
    network.connect_tcp(configuration()).unwrap();
    let mut aborted = false;
    let mut failed = false;
    for now in (0..10000).step_by(10) {
        network.poll_tcp(now).unwrap();
        interface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let server = sockets.get_mut::<peer_tcp::Socket>(handle);
        if !aborted && server.can_send() && network.tcp().unwrap().can_send() {
            server.abort();
            aborted = true;
        }
        match network.tcp().unwrap().receive_status(&mut [0; 8]) {
            Ok(tcp::ReceiveStatus::Pending) => (),
            Err("TCP connection closed or reset") if aborted => {
                failed = true;
                break;
            }
            other => panic!("unexpected receive state: {:?}", other),
        }
    }
    assert!(failed, "TCP reset was not observed");
    network.end_tcp().unwrap();
}

struct Repository(PathBuf);
impl Drop for Repository {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("remove Git fixture");
    }
}

fn run_git(path: &PathBuf, args: &[&str]) -> Vec<u8> {
    let result = Command::new("git")
        .args(["-c", "core.hooksPath=."])
        .args(args)
        .current_dir(path)
        .output()
        .expect("run Git");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn discovers_master_from_real_git_through_tcp() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("rustypi5-tcp-git-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let repository = Repository(path);
    run_git(
        &repository.0,
        &[
            "-c",
            "init.defaultBranch=master",
            "init",
            "-q",
            "--template=",
        ],
    );
    run_git(
        &repository.0,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
    let head = run_git(&repository.0, &["rev-parse", "refs/heads/master"]);
    let head = std::str::from_utf8(&head).unwrap().trim();
    let mut request = [0; 128];
    let request_len = git_protocol::encode_branch_list_request(&mut request).unwrap();
    let git = Command::new("git")
        .args(["upload-pack", "--stateless-rpc", "."])
        .current_dir(&repository.0)
        .env("GIT_PROTOCOL", "version=2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start Git upload-pack");
    let mut git = Some(git);

    let to_peer = Queue::default();
    let to_guest = Queue::default();
    let guest = Wire {
        incoming: to_guest.clone(),
        outgoing: to_peer.clone(),
        mac: GUEST,
    };
    let mut peer = Wire {
        incoming: to_peer,
        outgoing: to_guest,
        mac: PEER,
    };
    let mut config = Config::new();
    config.hardware_addr = Some(EthernetAddress(PEER).into());
    let mut interface = Interface::new(config, &mut peer);
    interface.update_ip_addrs(|addresses| {
        addresses
            .push(IpCidr::new(
                IpAddress::Ipv4(Ipv4Address::new(10, 0, 2, 2)),
                24,
            ))
            .unwrap()
    });
    let mut sockets = SocketSet::new(vec![]);
    let handle = sockets.add(peer_tcp::Socket::new(
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
    ));
    sockets
        .get_mut::<peer_tcp::Socket>(handle)
        .listen(8082)
        .unwrap();
    let mut network = Network::new(guest, 1, Policy::deny_all());
    network.connect_tcp(configuration()).unwrap();
    let mut request_sent = 0;
    let mut request_received = Vec::new();
    let mut response = None;
    let mut response_sent = 0;
    let mut response_received = Vec::new();
    for now in (0..10000).step_by(10) {
        network.poll_tcp(now).unwrap();
        interface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let server = sockets.get_mut::<peer_tcp::Socket>(handle);
        let client = network.tcp().unwrap();
        if client.can_send() && request_sent < request_len {
            request_sent += client.send(&request[request_sent..request_len]).unwrap();
        }
        if server.can_recv() {
            let mut chunk = [0; 128];
            let size = server.recv_slice(&mut chunk).unwrap();
            request_received.extend_from_slice(&chunk[..size]);
        }
        if request_received.len() == request_len && response.is_none() {
            assert_eq!(request_received, &request[..request_len]);
            let mut child = git.take().unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&request_received)
                .unwrap();
            let result = child.wait_with_output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            response = Some(result.stdout);
        }
        if let Some(ref bytes) = response {
            if server.can_send() && response_sent < bytes.len() {
                response_sent += server.send_slice(&bytes[response_sent..]).unwrap();
            }
        }
        let mut chunk = [0; 128];
        if let Ok(size) = client.receive(&mut chunk) {
            response_received.extend_from_slice(&chunk[..size]);
        }
        if response
            .as_ref()
            .map_or(false, |bytes| response_received.len() == bytes.len())
        {
            break;
        }
    }
    assert_eq!(
        response_received,
        response.expect("Git response was not produced")
    );
    let (packet, used) = git_protocol::decode(&response_received).unwrap().unwrap();
    let data = match packet {
        git_protocol::Packet::Data(data) => data,
        other => panic!("unexpected Git packet: {:?}", other),
    };
    let branch = git_protocol::parse_branch_ref(data).unwrap();
    assert_eq!(branch.name, b"refs/heads/master");
    assert_eq!(branch.object_id, head.as_bytes());
    assert_eq!(
        git_protocol::decode(&response_received[used..]),
        Ok(Some((git_protocol::Packet::Flush, 4)))
    );
    network.end_tcp().unwrap();

    fetch_pack_through_tcp(&repository.0, head);
}

fn fetch_pack_through_tcp(repository: &PathBuf, head: &str) {
    let mut request = [0; 160];
    let request_len = git_protocol::encode_fetch_request(head.as_bytes(), &mut request).unwrap();
    let mut git = Some(
        Command::new("git")
            .args(["upload-pack", "--stateless-rpc", "."])
            .current_dir(repository)
            .env("GIT_PROTOCOL", "version=2")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let to_peer = Queue::default();
    let to_guest = Queue::default();
    let guest = Wire {
        incoming: to_guest.clone(),
        outgoing: to_peer.clone(),
        mac: GUEST,
    };
    let mut peer = Wire {
        incoming: to_peer,
        outgoing: to_guest,
        mac: PEER,
    };
    let mut config = Config::new();
    config.hardware_addr = Some(EthernetAddress(PEER).into());
    let mut interface = Interface::new(config, &mut peer);
    interface.update_ip_addrs(|addresses| {
        addresses
            .push(IpCidr::new(
                IpAddress::Ipv4(Ipv4Address::new(10, 0, 2, 2)),
                24,
            ))
            .unwrap();
    });
    let mut sockets = SocketSet::new(vec![]);
    let handle = sockets.add(peer_tcp::Socket::new(
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
        peer_tcp::SocketBuffer::new(vec![0; 8192]),
    ));
    sockets
        .get_mut::<peer_tcp::Socket>(handle)
        .listen(8082)
        .unwrap();
    let mut network = Network::new(guest, 1, Policy::deny_all());
    network.connect_tcp(configuration()).unwrap();
    let mut packet_buffer = vec![0; git_protocol::MAX_PACKET_LEN];
    let mut decoder = git_protocol::FetchStream::new(&mut packet_buffer).unwrap();
    let mut request_sent = 0;
    let mut request_received = Vec::new();
    let mut response = None;
    let mut response_sent = 0;
    let mut pack = Vec::new();
    let mut eof = false;
    for now in (0..100_000).step_by(10) {
        network.poll_tcp(now).unwrap();
        interface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let server = sockets.get_mut::<peer_tcp::Socket>(handle);
        let client = network.tcp().unwrap();
        if client.can_send() && request_sent < request_len {
            request_sent += client.send(&request[request_sent..request_len]).unwrap();
        }
        if server.can_recv() {
            let mut chunk = [0; 128];
            let count = server.recv_slice(&mut chunk).unwrap();
            request_received.extend_from_slice(&chunk[..count]);
        }
        if request_received.len() == request_len && response.is_none() {
            assert_eq!(request_received, &request[..request_len]);
            let mut child = git.take().unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&request_received)
                .unwrap();
            let result = child.wait_with_output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            response = Some(result.stdout);
        }
        if let Some(ref bytes) = response {
            if server.can_send() && response_sent < bytes.len() {
                response_sent += server.send_slice(&bytes[response_sent..]).unwrap();
                if response_sent == bytes.len() {
                    server.close();
                }
            }
        }
        let mut chunk = [0; 7];
        match client.receive_status(&mut chunk).unwrap() {
            tcp::ReceiveStatus::Pending => (),
            tcp::ReceiveStatus::EndOfStream => {
                eof = true;
                break;
            }
            tcp::ReceiveStatus::Data(count) => {
                let mut bytes = &chunk[..count];
                while !bytes.is_empty() {
                    let (used, event) = decoder.push(bytes).unwrap();
                    assert!(used > 0);
                    match event {
                        Some(git_protocol::FetchEvent::Pack(data)) => pack.extend_from_slice(data),
                        Some(git_protocol::FetchEvent::Progress(_))
                        | Some(git_protocol::FetchEvent::Complete)
                        | None => (),
                        Some(git_protocol::FetchEvent::RemoteError(data)) => {
                            panic!("{}", String::from_utf8_lossy(data))
                        }
                    }
                    bytes = &bytes[used..];
                }
            }
        }
    }
    assert!(eof, "Git fetch stream did not reach EOF");
    assert_eq!(decoder.finish(), Ok(()));
    network.end_tcp().unwrap();
    let destination = repository.join("fetch-destination");
    std::fs::create_dir(&destination).unwrap();
    run_git(&destination, &["init", "--bare", "-q", "--template=", "."]);
    let mut indexer = Command::new("git")
        .args(["--git-dir=.", "index-pack", "--stdin", "--strict"])
        .current_dir(&destination)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    indexer.stdin.take().unwrap().write_all(&pack).unwrap();
    let result = indexer.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        run_git(&destination, &["--git-dir=.", "cat-file", "-t", head]),
        b"commit\n"
    );
}
