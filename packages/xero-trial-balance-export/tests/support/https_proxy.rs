// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! An owned CONNECT endpoint: decrypt fabricated requests without forwarding them.

use base64::Engine;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct Request {
    pub authority: String,
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

pub struct Proxy {
    pub address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<usize>>>,
    expected: usize,
}

#[derive(Clone, Copy)]
enum ResponseFraming {
    Complete,
    Incomplete,
    Raw,
}

impl Proxy {
    pub fn new(expected: usize, reply: impl FnMut(Request) -> String + Send + 'static) -> Self {
        Self::framed(expected, ResponseFraming::Complete, reply)
    }

    pub fn incomplete(
        expected: usize,
        reply: impl FnMut(Request) -> String + Send + 'static,
    ) -> Self {
        Self::framed(expected, ResponseFraming::Incomplete, reply)
    }

    pub fn raw(expected: usize, reply: impl FnMut(Request) -> String + Send + 'static) -> Self {
        Self::framed(expected, ResponseFraming::Raw, reply)
    }

    fn framed(
        expected: usize,
        framing: ResponseFraming,
        mut reply: impl FnMut(Request) -> String + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            if expected == 0 {
                return count_connections(&listener, &stopping);
            }
            let config = configuration();
            let deadline = Instant::now() + Duration::from_secs(40);
            let mut count = 0;
            while count < expected && !stopping.load(Ordering::Relaxed) {
                let Some(stream) = accept(&listener, deadline)? else {
                    continue;
                };
                exchange(stream, &config, framing, &mut reply)?;
                count += 1;
            }
            Ok(count)
        });
        Self {
            address,
            stop,
            worker: Some(worker),
            expected,
        }
    }

    pub fn finish(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let count = self
            .worker
            .take()
            .unwrap()
            .join()
            .expect("HTTPS fixture thread panicked")
            .unwrap();
        assert_eq!(
            count, self.expected,
            "every expected native request must reach the fixture"
        );
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn count_connections(listener: &TcpListener, stopping: &AtomicBool) -> io::Result<usize> {
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut count = 0;
    loop {
        let stopped = stopping.load(Ordering::Relaxed);
        if accept(listener, deadline)?.is_some() {
            count += 1;
        } else if stopped {
            return Ok(count);
        }
    }
}

#[test]
#[should_panic(expected = "every expected native request must reach the fixture")]
fn zero_request_proxy_observes_a_connection_queued_before_finish() {
    let proxy = Proxy::new(0, |_| panic!("zero mode must not enter a TLS exchange"));
    let socket = TcpStream::connect_timeout(&proxy.address, Duration::from_secs(2)).unwrap();
    drop(socket);
    proxy.finish();
}

fn configuration() -> Arc<ServerConfig> {
    let certificate = base64::engine::general_purpose::STANDARD
        .decode(include_str!("../fixtures/native-https/server.der.b64").trim())
        .unwrap()
        .into();
    let key = PrivatePkcs8KeyDer::from(
        base64::engine::general_purpose::STANDARD
            .decode(include_str!("../fixtures/native-https/server-key.der.b64").trim())
            .unwrap(),
    );
    Arc::new(
        ServerConfig::builder_with_provider(
            Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key.into())
        .unwrap(),
    )
}

fn accept(listener: &TcpListener, deadline: Instant) -> io::Result<Option<TcpStream>> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "HTTPS fixture deadline",
        ));
    }
    match listener.accept() {
        Ok((stream, _)) => Ok(Some(stream)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            thread::sleep(Duration::from_millis(5));
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn exchange(
    mut socket: TcpStream,
    config: &Arc<ServerConfig>,
    framing: ResponseFraming,
    reply: &mut impl FnMut(Request) -> String,
) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let connect = read_request(&mut socket)?;
    assert_eq!(connect.method, "CONNECT");
    assert!(
        matches!(
            connect.target.as_str(),
            "api.xero.com:443" | "identity.xero.com:443"
        ),
        "unexpected CONNECT: {connect:?}"
    );
    socket.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    let connection = ServerConnection::new(Arc::clone(config)).unwrap();
    let mut tls = StreamOwned::new(connection, socket);
    let mut request = read_request(&mut tls)?;
    request.authority = connect.target;
    let body = reply(request);
    match framing {
        ResponseFraming::Raw => tls.write_all(body.as_bytes())?,
        ResponseFraming::Complete | ResponseFraming::Incomplete => write!(
            tls,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len() + usize::from(matches!(framing, ResponseFraming::Incomplete))
        )?,
    }
    tls.flush()?;
    tls.conn.send_close_notify();
    tls.flush()
}

fn read_request(stream: &mut impl Read) -> io::Result<Request> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() >= 16_384 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP fixture header limit",
            ));
        }
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        bytes.push(byte[0]);
    }
    let text =
        std::str::from_utf8(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut lines = text.split("\r\n");
    let parts: Vec<_> = lines.next().unwrap().split_whitespace().collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[2], "HTTP/1.1");
    let mut headers = BTreeMap::<String, String>::new();
    for line in lines.filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').expect("HTTP fixture header");
        assert!(
            headers
                .insert(name.to_ascii_lowercase(), value.trim().into())
                .is_none(),
            "duplicate HTTP fixture header"
        );
    }
    let length = headers
        .get("content-length")
        .map_or(0, |v| v.parse::<usize>().unwrap());
    assert!(length <= 4096, "HTTP fixture body limit");
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(Request {
        authority: String::new(),
        method: parts[0].into(),
        target: parts[1].into(),
        headers,
        body,
    })
}
