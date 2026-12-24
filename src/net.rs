//! Szyfrowany kanał TCP (Noise z kluczem współdzielonym) i ramkowanie.
use crate::proto::{Packed, Req, Resp};
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const TAG: usize = 16;
const PLAIN: usize = 65535 - TAG;
const FLUSH: usize = 256 << 10;
const MAX_FRAME: usize = 256 << 20;
const CHUNK_HEAD: usize = 37;

pub struct Conn {
    rd: BufReader<TcpStream>,
    wr: TcpStream,
    ts: snow::TransportState,
    plain: Vec<u8>,
    out: Vec<u8>,
    enc: Vec<u8>,
    inb: Vec<u8>,
    pos: usize,
    pub sent: u64,
    pub received: u64,
}

pub enum Frame {
    Msg(Vec<u8>),
    Chunk(Packed),
}

fn hs_write(s: &mut TcpStream, hs: &mut snow::HandshakeState) -> Result<()> {
    let mut b = [0; 1024];
    let n = hs.write_message(&[], &mut b)?;
    let mut m = (n as u16).to_le_bytes().to_vec();
    m.extend(&b[..n]);
    Ok(s.write_all(&m)?)
}

fn hs_read(s: &mut TcpStream, hs: &mut snow::HandshakeState) -> Result<()> {
    let mut l = [0; 2];
    s.read_exact(&mut l)?;
    let mut m = vec![0; u16::from_le_bytes(l) as usize];
    s.read_exact(&mut m)?;
    hs.read_message(&m, &mut [0; 1024]).context("odrzucone uwierzytelnienie (zły klucz?)")?;
    Ok(())
}

impl Conn {
    pub fn client(s: TcpStream, key: &[u8; 32]) -> Result<Conn> {
        Self::handshake(s, key, true).context("nie udało się nawiązać szyfrowanego połączenia; sprawdź klucz")
    }

    pub fn server(s: TcpStream, key: &[u8; 32]) -> Result<Conn> {
        Self::handshake(s, key, false)
    }

    fn handshake(mut s: TcpStream, key: &[u8; 32], initiator: bool) -> Result<Conn> {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        s.set_write_timeout(Some(Duration::from_secs(60)))?;
        let b = snow::Builder::new(PATTERN.parse()?).psk(0, key);
        let mut hs = if initiator { b.build_initiator()? } else { b.build_responder()? };
        if initiator {
            hs_write(&mut s, &mut hs)?;
            hs_read(&mut s, &mut hs)?;
        } else {
            hs_read(&mut s, &mut hs)?;
            hs_write(&mut s, &mut hs)?;
        }
        Ok(Conn {
            rd: BufReader::with_capacity(FLUSH, s.try_clone()?),
            wr: s,
            ts: hs.into_transport_mode()?,
            plain: Vec::with_capacity(PLAIN),
            out: Vec::with_capacity(FLUSH + 65537),
            enc: vec![0; 65535],
            inb: vec![0; 65535],
            pos: 0,
            sent: 0,
            received: 0,
        }
        .reset_in())
    }

    fn reset_in(mut self) -> Self {
        self.inb.clear();
        self
    }

    pub fn set_read_timeout(&self, d: Duration) -> Result<()> {
        Ok(self.wr.set_read_timeout(Some(d))?)
    }

    fn seal(&mut self) -> Result<()> {
        if !self.plain.is_empty() {
            let n = self.ts.write_message(&self.plain, &mut self.enc)?;
            self.out.extend((n as u16).to_le_bytes());
            self.out.extend(&self.enc[..n]);
            self.plain.clear();
        }
        Ok(())
    }

    fn put(&mut self, mut b: &[u8]) -> Result<()> {
        while !b.is_empty() {
            let n = b.len().min(PLAIN - self.plain.len());
            self.plain.extend(&b[..n]);
            b = &b[n..];
            if self.plain.len() == PLAIN {
                self.seal()?;
                if self.out.len() >= FLUSH {
                    self.send_out()?;
                }
            }
        }
        Ok(())
    }

    fn send_out(&mut self) -> Result<()> {
        self.wr.write_all(&self.out)?;
        self.sent += self.out.len() as u64;
        self.out.clear();
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        self.seal()?;
        self.send_out()
    }

    fn take(&mut self, mut b: &mut [u8]) -> Result<()> {
        while !b.is_empty() {
            if self.pos == self.inb.len() {
                let mut l = [0; 2];
                self.rd.read_exact(&mut l)?;
                let n = u16::from_le_bytes(l) as usize;
                self.rd.read_exact(&mut self.enc[..n])?;
                self.received += n as u64 + 2;
                self.inb.resize(65535, 0);
                let n = self.ts.read_message(&self.enc[..n], &mut self.inb)?;
                self.inb.truncate(n);
                self.pos = 0;
                continue;
            }
            let n = b.len().min(self.inb.len() - self.pos);
            b[..n].copy_from_slice(&self.inb[self.pos..self.pos + n]);
            self.pos += n;
            b = &mut b[n..];
        }
        Ok(())
    }

    /// Buforuje komunikat; wysyła go dopiero `flush`.
    pub fn msg<T: Serialize>(&mut self, m: &T) -> Result<()> {
        let b = postcard::to_stdvec(m)?;
        if b.len() > MAX_FRAME {
            bail!("komunikat przekracza limit");
        }
        self.put(&(b.len() as u32).to_le_bytes())?;
        self.put(&[0])?;
        self.put(&b)
    }

    pub fn chunk(&mut self, p: &Packed) -> Result<()> {
        let mut h = [0; 5 + CHUNK_HEAD];
        h[..4].copy_from_slice(&((CHUNK_HEAD + p.data.len()) as u32).to_le_bytes());
        h[4] = 1;
        h[5..37].copy_from_slice(&p.hash);
        h[37] = p.zstd as u8;
        h[38..].copy_from_slice(&p.raw_len.to_le_bytes());
        self.put(&h)?;
        self.put(&p.data)
    }

    pub fn frame(&mut self) -> Result<Frame> {
        let mut h = [0; 5];
        self.take(&mut h)?;
        let n = u32::from_le_bytes(h[..4].try_into().unwrap()) as usize;
        if n > MAX_FRAME {
            bail!("zbyt duża ramka");
        }
        if h[4] == 0 {
            let mut b = vec![0; n];
            self.take(&mut b)?;
            return Ok(Frame::Msg(b));
        }
        if !(CHUNK_HEAD..=CHUNK_HEAD + crate::chunk::MAX).contains(&n) {
            bail!("nieprawidłowa ramka bloku");
        }
        let mut c = [0; CHUNK_HEAD];
        self.take(&mut c)?;
        let mut data = vec![0; n - CHUNK_HEAD];
        self.take(&mut data)?;
        Ok(Frame::Chunk(Packed {
            hash: c[..32].try_into().unwrap(),
            zstd: c[32] != 0,
            raw_len: u32::from_le_bytes(c[33..].try_into().unwrap()),
            data,
        }))
    }

    fn recv<T: DeserializeOwned>(&mut self) -> Result<T> {
        match self.frame()? {
            Frame::Msg(b) => Ok(postcard::from_bytes(&b)?),
            Frame::Chunk(_) => bail!("niespodziewany blok danych"),
        }
    }

    pub fn resp(&mut self) -> Result<Resp> {
        match self.recv()? {
            Resp::Err(e) => bail!("serwer: {e}"),
            r => Ok(r),
        }
    }

    pub fn call(&mut self, r: &Req) -> Result<Resp> {
        self.msg(r)?;
        self.flush()?;
        self.resp()
    }
}
