//! Another node of the same person that connects to an app's core, asks for all it has, and then never
//! reads again, as one whose machine sleeps, or that's busy, doesn't. The same in each app that syncs.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

/// It takes up whatever it's offered, and holds none of it
struct Node {
    key: SigningKey,
    scopes: BTreeSet<String>,
    nonces: u64,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl ntwk_sync::App for Node {
    fn key(&self) -> String {
        hex(self.key.verifying_key().as_bytes())
    }
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        Ok(self.key.sign(data).to_bytes())
    }
    fn nonce(&mut self) -> String {
        self.nonces += 1;
        format!("{:032x}", self.nonces)
    }
    fn knows(&self, key: &str) -> bool {
        key == self.key()
    }
    fn offer(&self, _key: &str) -> Vec<String> {
        self.scopes.iter().cloned().collect()
    }
    fn take_up(&mut self, _key: &str, scope: &str) -> bool {
        self.scopes.insert(scope.to_string())
    }
    fn ids(&self, _scope: &str, _prefix: &str) -> Vec<String> {
        Vec::new()
    }
    fn scopes_of(&self, _text: &[u8]) -> Vec<String> {
        Vec::new()
    }
    fn get(&mut self, _ids: &[String]) -> Vec<(String, Vec<u8>)> {
        Vec::new()
    }
    fn admit(&mut self, _file: &[u8]) -> Result<String, String> {
        Err("it stopped reading".to_string())
    }
}

/// Whether these bytes ask for an event; and the bytes as a node whose ntwk is older would send them, which
/// doesn't say how much it takes
fn as_before(bytes: &[u8]) -> (bool, Vec<u8>) {
    let (mut rest, mut asks, mut out) = (bytes, false, Vec::new());
    while !rest.is_empty() {
        let nl = rest.iter().position(|&b| b == b'\n').unwrap();
        let end = nl + 1 + std::str::from_utf8(&rest[..nl]).unwrap().parse::<usize>().unwrap();
        let frame = &rest[nl + 1..end];
        if !frame.starts_with(b"want +") {
            asks |= frame.starts_with(b"want ");
            out.extend_from_slice(&rest[..end]);
        }
        rest = &rest[end..];
    }
    (asks, out)
}

/// Connect to the core at this address as a node of the person whose keys these are, ask for all it
/// has, and stop reading. With `before`, a node whose ntwk is older. It's connected while the answer is held
pub async fn stops_reading(keys: &Path, to: &str, before: bool) -> TcpStream {
    let seed = std::fs::read_to_string(keys.join("ntwk-me.key")).unwrap();
    let seed: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&seed.trim()[2 * i..2 * i + 2], 16).unwrap()).collect();
    let mut node = Node { key: SigningKey::from_bytes(&seed.try_into().unwrap()), scopes: BTreeSet::new(), nonces: 0 };
    let mut sync = ntwk_sync::Sync::new();
    // little room at this end, so it takes less to fill what's between
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(16 << 10).unwrap();
    let mut conn = socket.connect(to.parse().unwrap()).await.unwrap();
    let mut out = sync.open(&mut node, "core", true);
    let mut buf = vec![0; 64 << 10];
    loop {
        let bytes: Vec<u8> = out.send.into_iter().flat_map(|(_, b)| b).collect();
        let (asks, older) = as_before(&bytes);
        conn.write_all(if before { &older } else { &bytes }).await.unwrap();
        if asks {
            return conn;
        }
        let n = tokio::time::timeout(Duration::from_secs(20), conn.read(&mut buf)).await.expect("the core answers").unwrap();
        out = sync.receive(&mut node, "core", &buf[..n]);
        assert!(out.close.is_empty(), "{:?}", out.close);
    }
}
