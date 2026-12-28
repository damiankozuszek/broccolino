//! The same commands the web panel uses, issued by the windows of the desktop program. A one-time code lets it into
//! the panel, so no password is needed.
use super::remote::{Remote, Window};
use super::*;
use crate::net::{self, Link};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};

pub struct Api {
    window: Window,
    cookie: String,
}

/// A value in an address or a path.
pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

impl Api {
    /// `p` lies in a connected folder.
    pub fn open(p: &Path) -> Result<Api> {
        let window = Remote::open(p)?.window()?;
        let mut a = Api { cookie: String::new(), window };
        let (head, _) = a.ask("POST", "window", Some(&json!({ "code": a.window.code })))?;
        a.cookie = field(&head, "set-cookie").and_then(|c| c.split(';').next()).context("the server did not let the program window in")?.into();
        Ok(a)
    }

    /// The path on the server: only one of its folders may be connected.
    pub fn path(&self, rel: &str) -> String {
        self.window.full(rel)
    }

    /// Where a file from the server is on this computer, relative to the connected folder.
    pub fn local<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.window.local(path)
    }

    /// The address of a share from another person that is visible only in the panel.
    pub fn given(&self, token: &str) -> String {
        format!("{}/#/from/{token}", self.window.web)
    }

    /// The address of a public link.
    pub fn link(&self, token: &str) -> String {
        format!("{}/s/{token}", self.window.web)
    }

    pub fn get(&self, what: &str) -> Result<Value> {
        self.json(self.ask("GET", what, None)?)
    }

    pub fn post(&self, what: &str, body: &Value) -> Result<Value> {
        self.json(self.ask("POST", what, Some(body))?)
    }

    /// Saves the content of a file version as `to`. An interrupted download does not leave half a file.
    pub fn save(&self, path: &str, rev: Option<u64>, to: &Path) -> Result<()> {
        let rev = rev.map_or(String::new(), |r| format!("&rev={r}"));
        let (_, mut body) = self.ask("GET", &format!("download?path={}{rev}", encode(path)), None)?;
        let part = to.with_file_name(format!("{}.{}.tmp", to.file_name().context("no file name")?.to_string_lossy(), util::to_hex(&util::random::<4>())));
        let r = std::fs::File::create(&part).and_then(|mut f| std::io::copy(&mut body, &mut f)).and_then(|_| std::fs::rename(&part, to));
        if r.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        r.context("the file could not be saved")
    }

    fn json(&self, (_, mut body): (String, Body)) -> Result<Value> {
        let mut b = Vec::new();
        body.read_to_end(&mut b)?;
        serde_json::from_slice(&b).context("the server's answer makes no sense")
    }

    fn ask(&self, method: &str, what: &str, body: Option<&Value>) -> Result<(String, Body)> {
        let (mut s, host) = net::dial(&self.window.web)?;
        let b = body.map_or(String::new(), Value::to_string);
        let cookie = if self.cookie.is_empty() { String::new() } else { format!("Cookie: {}\r\n", self.cookie) };
        write!(s, "{method} /api/{what} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept-Encoding: identity\r\nUser-Agent: broccolino\r\nX-Broccolino: 1\r\n{cookie}Content-Length: {}\r\n\r\n{b}", b.len())?;
        s.flush()?;
        let head = net::read_head(&mut s)?;
        let left = if field(&head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) { Left::Chunk(0) } else { field(&head, "content-length").and_then(|v| v.parse().ok()).map_or(Left::Unknown, Left::Bytes) };
        let body = Body { s: BufReader::new(s), left };
        let code = head.split(' ').nth(1).unwrap_or("");
        if code != "200" {
            let v = self.json((String::new(), body)).unwrap_or_default();
            let text = v["error"].as_str().map_or(format!("server error {code}"), String::from);
            bail!("{text}{}", if code == "404" { "; if the file is new, wait until it is synchronized" } else { "" });
        }
        Ok((head, body))
    }
}

fn field<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| l.split_once(':').filter(|x| x.0.eq_ignore_ascii_case(name))).map(|x| x.1.trim())
}

enum Left {
    Bytes(u64),
    /// How much of the current piece is left; a proxy may send an answer this way, without a length.
    Chunk(u64),
    Unknown,
    End,
}

struct Body<S = Link> {
    s: BufReader<S>,
    left: Left,
}

impl<S: Read> Read for Body<S> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if let Left::Chunk(0) = self.left {
            let mut l = String::new();
            self.s.read_line(&mut l)?;
            let n = u64::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).map_err(std::io::Error::other)?;
            self.left = if n == 0 { Left::End } else { Left::Chunk(n) };
        }
        let max = match self.left {
            Left::Bytes(n) | Left::Chunk(n) => n.min(b.len() as u64) as usize,
            Left::Unknown => b.len(),
            Left::End => 0,
        };
        if max == 0 {
            return Ok(0);
        }
        let n = self.s.read(&mut b[..max])?;
        match &mut self.left {
            Left::Bytes(_) | Left::Chunk(_) if n == 0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Left::Bytes(l) => *l -= n as u64,
            Left::Chunk(l) => {
                *l -= n as u64;
                if *l == 0 {
                    self.s.read_line(&mut String::new())?; // the empty line after a piece
                }
            }
            _ => {}
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(left: Left, s: &str) -> std::io::Result<String> {
        let mut out = String::new();
        Body { s: BufReader::new(s.as_bytes()), left }.read_to_string(&mut out).map(|_| out)
    }

    #[test]
    fn bodies_end_where_they_should() {
        assert_eq!(read(Left::Bytes(3), "abcd").unwrap(), "abc");
        assert_eq!(read(Left::Chunk(0), "3\r\nabc\r\nA;x=1\r\n0123456789\r\n0\r\n\r\n").unwrap(), "abc0123456789");
        assert!(read(Left::Bytes(9), "abcd").is_err() && read(Left::Chunk(0), "9\r\nabc").is_err());
        assert_eq!(field("HTTP/1.1 200 OK\r\nSet-Cookie: a=b; Path=/\r\n\r\n", "set-cookie"), Some("a=b; Path=/"));
        assert_eq!(encode("a b/ż"), "a%20b%2F%C5%BC");
    }
}
