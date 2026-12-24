//! Szyfrowany kanał TCP (Noise z kluczem współdzielonym) i ramkowanie.
use crate::proto::{Packed, Req, Resp};
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

/// Szyfr wybiera klient pierwszym bajtem. AES ze wsparciem procesora jest ok. 2,7 raza
/// szybszy od dotychczasowego ChaCha20; bez wsparcia szybszy jest ChaCha20.
const PATTERNS: [&str; 2] = ["Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s", "Noise_NNpsk0_25519_AESGCM_BLAKE2s"];
const CHACHA: u8 = 0;
const AES: u8 = 1;
const REFUSED: u8 = 255;
/// Serwer odmówił AES, więc kolejne połączenia od razu używają ChaCha20.
static NO_AES: AtomicBool = AtomicBool::new(false);

fn fast_aes() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("aes") && std::is_x86_feature_detected!("pclmulqdq");
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("aes") && std::arch::is_aarch64_feature_detected!("pmull");
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    return false;
}

fn noise(cipher: u8, key: &[u8; 32], initiator: bool) -> Result<snow::HandshakeState> {
    use snow::resolvers::{DefaultResolver, FallbackResolver, RingResolver};
    let pattern = PATTERNS.get(cipher as usize).context("nieznany szyfr")?.parse()?;
    let fast = FallbackResolver::new(Box::new(RingResolver), Box::new(DefaultResolver));
    let b = snow::Builder::with_resolver(pattern, Box::new(fast)).psk(0, key);
    Ok(if initiator { b.build_initiator()? } else { b.build_responder()? })
}

const TAG: usize = 16;
const PLAIN: usize = 65535 - TAG;
const FLUSH: usize = 256 << 10;
const MAX_FRAME: usize = 256 << 20;
const CHUNK_HEAD: usize = 37;

fn prepare(s: &TcpStream) -> Result<()> {
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(s.set_write_timeout(Some(Duration::from_secs(60)))?)
}

fn check(r: Resp) -> Result<Resp> {
    match r {
        Resp::Err(e) => bail!("serwer: {e}"),
        r => Ok(r),
    }
}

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

fn hs_write(s: &mut TcpStream, first: u8, hs: &mut snow::HandshakeState, payload: &[u8]) -> Result<()> {
    let mut b = vec![0; payload.len() + 256];
    let n = hs.write_message(payload, &mut b)?;
    let mut m = vec![first];
    m.extend((n as u16).to_le_bytes());
    m.extend(&b[..n]);
    Ok(s.write_all(&m)?)
}

fn hs_read(s: &mut impl Read, hs: &mut snow::HandshakeState) -> Result<Vec<u8>> {
    let mut l = [0; 2];
    s.read_exact(&mut l)?;
    let mut m = vec![0; u16::from_le_bytes(l) as usize];
    s.read_exact(&mut m)?;
    let mut out = vec![0; m.len()];
    let n = hs.read_message(&m, &mut out).context("odrzucone uwierzytelnienie (zły klucz?)")?;
    out.truncate(n);
    Ok(out)
}

fn read_u8(s: &mut impl Read) -> Result<u8> {
    let mut b = [0];
    s.read_exact(&mut b)?;
    Ok(b[0])
}

/// Przy złym kluczu serwer po prostu się rozłącza. Inne błędy sieci nie mają z kluczem nic wspólnego.
fn explain(e: anyhow::Error) -> anyhow::Error {
    use std::io::ErrorKind::*;
    let what = match e.downcast_ref::<std::io::Error>().map(|e| e.kind()) {
        Some(UnexpectedEof) => "serwer zakończył połączenie; najczęściej oznacza to zły klucz",
        Some(TimedOut | WouldBlock) => "serwer nie odpowiedział na czas",
        Some(_) => "połączenie z serwerem zostało przerwane",
        None => "nie udało się nawiązać szyfrowanego połączenia; sprawdź klucz",
    };
    e.context(what)
}

impl Conn {
    /// Łączy się i w tej samej rundzie przekazuje `hello`; zwraca odpowiedź serwera.
    pub fn client(connect: impl Fn() -> Result<TcpStream>, key: &[u8; 32], hello: &Req) -> Result<(Conn, Resp)> {
        let hello = postcard::to_stdvec(hello)?;
        loop {
            let cipher = if fast_aes() && !NO_AES.load(Relaxed) { AES } else { CHACHA };
            let mut s = connect()?;
            prepare(&s)?;
            let mut hs = noise(cipher, key, true)?;
            hs_write(&mut s, cipher, &mut hs, &hello).map_err(explain)?;
            let mut rd = BufReader::with_capacity(FLUSH, s.try_clone()?);
            if read_u8(&mut rd).map_err(explain)? == REFUSED {
                if cipher == CHACHA {
                    bail!("serwer odrzucił połączenie");
                }
                NO_AES.store(true, Relaxed);
                continue;
            }
            let reply = hs_read(&mut rd, &mut hs).map_err(explain)?;
            return Ok((Conn::new(s, rd, hs)?, check(postcard::from_bytes(&reply)?)?));
        }
    }

    /// `greet` dostaje powitanie uwierzytelnionego klienta i układa odpowiedź.
    pub fn server<T>(s: TcpStream, key: &[u8; 32], greet: impl FnOnce(Req) -> Result<(Resp, T)>) -> Result<(Conn, T)> {
        Self::accept(s, key, fast_aes(), greet)
    }

    fn accept<T>(mut s: TcpStream, key: &[u8; 32], aes: bool, greet: impl FnOnce(Req) -> Result<(Resp, T)>) -> Result<(Conn, T)> {
        prepare(&s)?;
        let mut rd = BufReader::with_capacity(FLUSH, s.try_clone()?);
        let cipher = read_u8(&mut rd)?;
        let mut hs = noise(cipher, key, false)?;
        if cipher == AES && !aes {
            // Doczytaj komunikat: zamknięcie gniazda z danymi w buforze skasowałoby odpowiedź.
            hs_read(&mut rd, &mut hs)?;
            s.write_all(&[REFUSED])?;
            bail!("ten serwer nie ma sprzętowego AES, klient połączy się ponownie z ChaCha20");
        }
        let hello = hs_read(&mut rd, &mut hs)?;
        let r = postcard::from_bytes(&hello).map_err(Into::into).and_then(greet);
        let reply = match &r {
            Ok((resp, _)) => postcard::to_stdvec(resp)?,
            Err(e) => postcard::to_stdvec(&Resp::Err(format!("{e:#}")))?,
        };
        hs_write(&mut s, cipher, &mut hs, &reply)?;
        Ok((Conn::new(s, rd, hs)?, r?.1))
    }

    fn new(s: TcpStream, rd: BufReader<TcpStream>, hs: snow::HandshakeState) -> Result<Conn> {
        Ok(Conn {
            rd,
            wr: s,
            ts: hs.into_transport_mode()?,
            plain: Vec::with_capacity(PLAIN),
            out: Vec::with_capacity(FLUSH + 65537),
            enc: vec![0; 65535],
            inb: Vec::with_capacity(65535),
            pos: 0,
            sent: 0,
            received: 0,
        })
    }

    /// Wysyła ostatni komunikat i kończy połączenie. Zamknięcie gniazda z nieodczytanymi
    /// danymi skasowałoby komunikat w drodze, więc najpierw przez chwilę je odbieramy.
    pub fn finish(mut self, m: &Resp) -> Result<()> {
        self.msg(m)?;
        self.flush()?;
        self.wr.shutdown(std::net::Shutdown::Write)?;
        self.set_read_timeout(Duration::from_secs(1))?;
        let end = std::time::Instant::now() + Duration::from_secs(5);
        let mut b = vec![0; 1 << 16];
        while std::time::Instant::now() < end && self.rd.read(&mut b)? > 0 {}
        Ok(())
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
        check(self.recv()?)
    }

    pub fn call(&mut self, r: &Req) -> Result<Resp> {
        self.msg(r)?;
        self.flush()?;
        self.resp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serwer bez AES: klient sam wraca do ChaCha20, a dane przechodzą w obie strony.
    #[test]
    fn falls_back_to_chacha() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let greet = |r| Ok((Resp::Rev(matches!(r, Req::Barrier) as u64), ()));
                if let Ok((mut c, _)) = Conn::accept(s.unwrap(), &[1; 32], false, greet) {
                    let Ok(Frame::Chunk(p)) = c.frame() else { panic!() };
                    c.chunk(&p).unwrap();
                    c.flush().unwrap();
                }
            }
        });
        let connect = || Ok(TcpStream::connect(addr)?);
        let (mut c, r) = Conn::client(connect, &[1; 32], &Req::Barrier).unwrap();
        assert!(matches!(r, Resp::Rev(1)));
        let p = Packed { hash: [3; 32], zstd: false, raw_len: 200_000, data: vec![5; 200_000] };
        c.chunk(&p).unwrap();
        c.flush().unwrap();
        assert!(matches!(c.frame().unwrap(), Frame::Chunk(q) if q.data == p.data));
        assert!(Conn::client(connect, &[2; 32], &Req::Barrier).is_err(), "zły klucz");
    }
}
