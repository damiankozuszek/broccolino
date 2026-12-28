#![allow(dead_code)]
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};

/// The simplest browser: the address of the panel and a cookie.
pub struct Http(pub SocketAddr, pub String);

impl Http {
    /// Gives the code, the headers and the body.
    pub fn raw(&self, method: &str, path: &str, extra: &str, body: &str) -> (u16, String, Vec<u8>) {
        let mut s = TcpStream::connect(self.0).unwrap();
        let cookie = &self.1;
        write!(s, "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nCookie: {cookie}\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut b = Vec::new();
        s.read_to_end(&mut b).unwrap();
        let end = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(b[..end].to_vec()).unwrap();
        (head[9..12].parse().unwrap(), head, b[end + 4..].to_vec())
    }
    pub fn get(&self, path: &str) -> (u16, Value) {
        let (code, _, b) = self.raw("GET", path, "", "");
        (code, serde_json::from_slice(&b).unwrap_or_default())
    }
    pub fn post(&self, path: &str, body: Value) -> (u16, Value, String) {
        let (code, head, b) = self.raw("POST", path, "X-Broccolino: 1\r\n", &body.to_string());
        (code, serde_json::from_slice(&b).unwrap_or_default(), head)
    }
}
