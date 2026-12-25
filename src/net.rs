//! Szyfrowany kanał TCP (Noise z kluczem współdzielonym) i ramkowanie.
use crate::accounts;
use crate::proto::{Login, LoginReply, Packed, Req, Resp, PROTO};
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::io::{BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Szyfr wybiera klient pierwszym bajtem. AES ze wsparciem procesora jest ok. 2,7 raza
/// szybszy od dotychczasowego ChaCha20; bez wsparcia szybszy jest ChaCha20.
const PATTERNS: [&str; 2] = ["Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s", "Noise_NNpsk0_25519_AESGCM_BLAKE2s"];
const CHACHA: u8 = 0;
const AES: u8 = 1;
const REFUSED: u8 = 255;
/// Serwer nie zna klucza tego urządzenia.
const UNKNOWN: u8 = 254;
/// Dodane do pierwszego bajtu: dalej idzie 16-bajtowy identyfikator klucza urządzenia.
const WITH_ID: u8 = 16;
/// Pierwszy bajt logowania hasłem: kanał szyfrowany, ale jeszcze bez uwierzytelnienia.
const LOGIN: u8 = 32;
const LOGIN_PATTERN: &str = "Noise_NN_25519_ChaChaPoly_BLAKE2s";
const LOGIN_FRAME: usize = 4096;
const TO_SERVER: &str = "broccolino klient";
const TO_CLIENT: &str = "broccolino serwer";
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

/// Klucz, którym łączy się urządzenie: własny (z identyfikatorem) albo klucz serwera z key.txt.
#[derive(Clone, Copy)]
pub struct AccessKey {
    pub id: Option<[u8; 16]>,
    pub secret: [u8; 32],
}

impl From<[u8; 32]> for AccessKey {
    fn from(secret: [u8; 32]) -> AccessKey {
        AccessKey { id: None, secret }
    }
}

impl AccessKey {
    pub fn to_bytes(self) -> Vec<u8> {
        [self.id.as_ref().map_or(&[][..], |i| i), &self.secret].concat()
    }

    pub fn from_bytes(b: &[u8]) -> Option<AccessKey> {
        match b.len() {
            32 => Some(<[u8; 32]>::try_from(b).unwrap().into()),
            48 => Some(AccessKey { id: b[..16].try_into().ok(), secret: b[16..].try_into().ok()? }),
            _ => None,
        }
    }
}

fn noise(cipher: u8, key: &[u8; 32], initiator: bool) -> Result<snow::HandshakeState> {
    use snow::resolvers::{DefaultResolver, FallbackResolver, RingResolver};
    let pattern = PATTERNS.get(cipher as usize).context("nieznany szyfr")?.parse()?;
    let fast = FallbackResolver::new(Box::new(RingResolver), Box::new(DefaultResolver));
    let b = snow::Builder::with_resolver(pattern, Box::new(fast)).psk(0, key);
    Ok(if initiator { b.build_initiator()? } else { b.build_responder()? })
}

type Tls = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// Zwykłe gniazdo albo TLS, gdy serwer stoi za proxy z HTTPS.
#[derive(Clone)]
pub enum Link {
    Tcp(Arc<TcpStream>),
    Tls(Arc<Mutex<Tls>>),
}

impl From<TcpStream> for Link {
    fn from(s: TcpStream) -> Link {
        Link::Tcp(Arc::new(s))
    }
}

impl From<Tls> for Link {
    fn from(s: Tls) -> Link {
        Link::Tls(Arc::new(Mutex::new(s)))
    }
}

impl Link {
    fn socket<T>(&self, f: impl FnOnce(&TcpStream) -> std::io::Result<T>) -> std::io::Result<T> {
        match self {
            Link::Tcp(s) => f(s),
            Link::Tls(s) => f(&s.lock().unwrap().sock),
        }
    }
}

impl Read for Link {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Link::Tcp(s) => (&**s).read(b),
            Link::Tls(s) => s.lock().unwrap().read(b),
        }
    }
}

impl Write for Link {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Link::Tcp(s) => (&**s).write(b),
            Link::Tls(s) => s.lock().unwrap().write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Link::Tcp(_) => Ok(()),
            Link::Tls(s) => s.lock().unwrap().flush(),
        }
    }
}

/// Nagłówek HTTP aż do pustego wiersza, i ani bajtu więcej: dalej idą już nasze dane.
pub fn read_head(s: &mut impl Read) -> Result<String> {
    let mut b = Vec::new();
    while !b.ends_with(b"\r\n\r\n") {
        if b.len() > 16 << 10 {
            bail!("zbyt długi nagłówek HTTP");
        }
        b.push(read_u8(s)?);
    }
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Adres panelu, pod którym proxy albo sam panel przekazuje synchronizację dalej.
pub const TUNNEL: &str = "/sync";

/// Rozkłada `https://host:port` na części; inne adresy to zwykły port serwera.
fn web_address(server: &str) -> Option<(bool, &str, String)> {
    let (tls, rest) = match server.split_once("://")? {
        ("https", r) => (true, r),
        ("http", r) => (false, r),
        _ => return None,
    };
    let host = rest.split('/').next()?;
    let port = host.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    Some((tls, host, if port { host.into() } else { format!("{host}:{}", if tls { 443 } else { 80 }) }))
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    static CONFIG: Mutex<Option<Arc<rustls::ClientConfig>>> = Mutex::new(None);
    let mut g = CONFIG.lock().unwrap();
    if let Some(c) = &*g {
        return Ok(c.clone());
    }
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    // Własny urząd certyfikacji, np. w sieci domowej.
    if let Some(p) = std::env::var_os("SSL_CERT_FILE").filter(|p| !p.is_empty()) {
        roots.add_parsable_certificates(CertificateDer::pem_file_iter(p)?.flatten());
    }
    #[allow(deprecated)] // ring jest tu już i tak, a wymiany kluczy pilnuje też nasz własny kanał
    let b = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()));
    let c = Arc::new(b.with_safe_default_protocol_versions()?.with_root_certificates(roots).with_no_client_auth());
    *g = Some(c.clone());
    Ok(c)
}

/// Samo połączenie (w razie potrzeby szyfrowane) i nazwa hosta z adresu.
pub fn dial(server: &str) -> Result<(Link, String)> {
    let web = web_address(server);
    let at = web.as_ref().map_or(server, |w| &w.2);
    let mut err = None;
    let mut found = None;
    for a in at.to_socket_addrs().with_context(|| format!("nieznany adres {server}"))? {
        match TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
            Ok(s) => {
                found = Some(s);
                break;
            }
            Err(e) => err = Some(e),
        }
    }
    let Some(s) = found else {
        return Err(err.context("adres nie wskazuje żadnego hosta")?).with_context(|| format!("brak połączenia z {server}"));
    };
    let Some((tls, host, _)) = web else { return Ok((s.into(), server.into())) };
    let link: Link = if tls {
        let name = host.rsplit_once(':').map_or(host, |x| x.0).trim_matches(['[', ']']).to_string();
        rustls::StreamOwned::new(rustls::ClientConnection::new(tls_config()?, name.try_into()?)?, s).into()
    } else {
        s.into()
    };
    prepare(&link)?;
    Ok((link, host.into()))
}

/// Łączy się z serwerem pod jego portem albo przez panel WWW, jeśli adres zaczyna się od `https://`.
pub fn open(server: &str) -> Result<Link> {
    let (mut link, host) = dial(server)?;
    if web_address(server).is_none() {
        return Ok(link);
    }
    let ask = format!("GET {TUNNEL} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: broccolino\r\nUser-Agent: broccolino\r\n\r\n");
    link.write_all(ask.as_bytes())
        .and_then(|_| link.flush())
        .with_context(|| format!("nie udało się nawiązać połączenia HTTPS z {host}"))?;
    let head = read_head(&mut link).with_context(|| format!("{host} nie odpowiada tak jak serwer Broccolino"))?;
    match head.split(' ').nth(1).unwrap_or("") {
        "101" => Ok(link),
        "426" => bail!("proxy pod adresem {host} nie przepuszcza synchronizacji; włącz w nim obsługę WebSocket (w Nginx Proxy Manager: „Websockets Support”)"),
        "502" | "503" | "504" => bail!("proxy pod adresem {host} działa, ale serwer Broccolino za nim nie odpowiada"),
        _ => bail!("serwer pod adresem {host} nie obsługuje łączenia się przez HTTPS; zaktualizuj go do wersji 0.4.1 lub nowszej"),
    }
}

/// Zamienia to, co wpisano jako adres, na działający adres serwera. Sama nazwa domeny może
/// oznaczać panel za proxy z HTTPS albo zwykły port, więc sprawdzamy, co odpowiada.
pub fn find_server(typed: &str) -> Result<String> {
    let s = typed.trim().trim_end_matches('/');
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return Ok(lower);
    }
    let bare = if lower.starts_with("http://") { &s[7..] } else { s };
    let bare = bare.split('/').next().unwrap();
    if bare.ends_with(":7421") {
        return Ok(format!("http://{bare}")); // adres skopiowany z przeglądarki
    }
    if bare.contains(':') {
        return Ok(bare.into());
    }
    let plain = format!("{bare}:7420");
    let public = bare.rsplit_once('.').is_some_and(|(_, end)| end.len() > 1 && end.chars().all(char::is_alphabetic));
    if !public {
        return Ok(plain);
    }
    let web = format!("https://{bare}");
    match open(&web) {
        Ok(_) => Ok(web),
        // Błąd z HTTPS mówi więcej, chyba że zwykły port odpowiada.
        Err(e) => open(&plain).map(|_| plain).map_err(|_| e),
    }
}

const TAG: usize = 16;
const PLAIN: usize = 65535 - TAG;
const FLUSH: usize = 256 << 10;
const MAX_FRAME: usize = 256 << 20;
const CHUNK_HEAD: usize = 37;

fn prepare(s: &Link) -> Result<()> {
    Ok(s.socket(|s| {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        s.set_write_timeout(Some(Duration::from_secs(60)))
    })?)
}

fn check(r: Resp) -> Result<Resp> {
    match r {
        Resp::Err(e) => bail!("serwer: {e}"),
        r => Ok(r),
    }
}

pub struct Conn {
    rd: BufReader<Link>,
    wr: Link,
    ts: snow::TransportState,
    plain: Vec<u8>,
    out: Vec<u8>,
    enc: Vec<u8>,
    inb: Vec<u8>,
    pos: usize,
    max_frame: usize,
    pub sent: u64,
    pub received: u64,
}

pub enum Frame {
    Msg(Vec<u8>),
    Chunk(Packed),
}

fn hs_write(s: &mut Link, first: &[u8], hs: &mut snow::HandshakeState, payload: &[u8]) -> Result<()> {
    let mut b = vec![0; payload.len() + 256];
    let n = hs.write_message(payload, &mut b)?;
    let mut m = first.to_vec();
    m.extend((n as u16).to_le_bytes());
    m.extend(&b[..n]);
    s.write_all(&m)?;
    Ok(s.flush()?)
}

fn hs_raw(s: &mut impl Read) -> Result<Vec<u8>> {
    let mut l = [0; 2];
    s.read_exact(&mut l)?;
    let mut m = vec![0; u16::from_le_bytes(l) as usize];
    s.read_exact(&mut m)?;
    Ok(m)
}

fn hs_read(s: &mut impl Read, hs: &mut snow::HandshakeState) -> Result<Vec<u8>> {
    let m = hs_raw(s)?;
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

/// Kto się połączył z serwerem.
pub enum Accepted<T> {
    Session(Conn, T),
    /// Nowe urządzenie, które dopiero poda e-mail i hasło; z odciskiem kanału.
    Login(Conn, Vec<u8>),
}

impl Conn {
    /// Łączy się i w tej samej rundzie przekazuje `hello`; zwraca odpowiedź serwera.
    pub fn client(connect: impl Fn() -> Result<Link>, key: &AccessKey, hello: &Req) -> Result<(Conn, Resp)> {
        let hello = postcard::to_stdvec(hello)?;
        loop {
            let cipher = if fast_aes() && !NO_AES.load(Relaxed) { AES } else { CHACHA };
            let mut s = connect()?;
            prepare(&s)?;
            let mut hs = noise(cipher, &key.secret, true)?;
            let mut first = vec![cipher | if key.id.is_some() { WITH_ID } else { 0 }];
            first.extend(key.id.iter().flatten());
            hs_write(&mut s, &first, &mut hs, &hello).map_err(explain)?;
            let mut rd = BufReader::with_capacity(FLUSH, s.clone());
            let first = read_u8(&mut rd).map_err(explain)?;
            if first == UNKNOWN {
                bail!("serwer nie zna już tego urządzenia (odłączone w panelu albo konto zablokowane); pliki na nim zostają. Aby połączyć je ponownie, zaloguj się od nowa");
            }
            if first == REFUSED {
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

    /// Loguje nowe urządzenie i zwraca jego klucz.
    pub fn login(mut s: Link, email: &str, password: &str, device: &str) -> Result<AccessKey> {
        prepare(&s)?;
        let mut hs = snow::Builder::new(LOGIN_PATTERN.parse()?).build_initiator()?;
        hs_write(&mut s, &[LOGIN], &mut hs, &[])?;
        let mut rd = BufReader::new(s.clone());
        let old = "serwer nie obsługuje logowania; zaktualizuj najpierw serwer";
        if read_u8(&mut rd).context(old)? != LOGIN {
            bail!(old);
        }
        hs_read(&mut rd, &mut hs)?;
        let channel = hs.get_handshake_hash().to_vec();
        let mut c = Conn::new(s, rd, hs)?;
        c.max_frame = LOGIN_FRAME;
        let mut ask = |m: Login| -> Result<LoginReply> {
            c.msg(&m)?;
            c.flush()?;
            match c.recv()? {
                LoginReply::Refused(e) => bail!("{e}"),
                r => Ok(r),
            }
        };
        let start = Login::Start { proto: PROTO, email: email.trim().into(), device: device.into() };
        let LoginReply::Salt { salt, iterations } = ask(start)? else { bail!("nieoczekiwana odpowiedź") };
        // Podstawiony serwer mógłby poprosić o skrót, który łatwo złamać.
        if !(accounts::ITERATIONS..=20_000_000).contains(&iterations) {
            bail!("serwer używa niebezpiecznych ustawień hasła");
        }
        let hash = accounts::stretch(password, &salt, iterations);
        let LoginReply::Welcome { id, key, proof } = ask(Login::Proof(accounts::proof(&hash, TO_SERVER, &channel)))? else {
            bail!("nieoczekiwana odpowiedź")
        };
        if blake3::Hash::from(proof) != blake3::Hash::from(accounts::proof(&hash, TO_CLIENT, &channel)) {
            bail!("to nie jest prawdziwy serwer: nie zna Twojego hasła");
        }
        Ok(AccessKey { id: Some(id), secret: key })
    }

    /// Druga strona `login`. `hash` to skrót hasła, a `welcome` zakłada urządzenie.
    pub fn check_login(&mut self, channel: &[u8], hash: &[u8; 32], welcome: impl FnOnce() -> Result<([u8; 16], [u8; 32])>) -> Result<()> {
        let Login::Proof(p) = self.recv()? else { bail!("oczekiwano dowodu") };
        if blake3::Hash::from(p) != blake3::Hash::from(accounts::proof(hash, TO_SERVER, channel)) {
            bail!("nieprawidłowy e-mail lub hasło");
        }
        let (id, key) = welcome()?;
        self.msg(&LoginReply::Welcome { id, key, proof: accounts::proof(hash, TO_CLIENT, channel) })?;
        self.flush()
    }

    /// `key` znajduje klucz urządzenia o podanym identyfikatorze (bez niego: klucz serwera),
    /// a `greet` dostaje powitanie uwierzytelnionego klienta i układa odpowiedź.
    pub fn server<A, T>(s: TcpStream, key: impl FnOnce(Option<[u8; 16]>) -> Result<Option<([u8; 32], A)>>, greet: impl FnOnce(A, Req) -> Result<(Resp, T)>) -> Result<Accepted<T>> {
        Self::accept(s.into(), fast_aes(), key, greet)
    }

    fn accept<A, T>(mut s: Link, aes: bool, key: impl FnOnce(Option<[u8; 16]>) -> Result<Option<([u8; 32], A)>>, greet: impl FnOnce(A, Req) -> Result<(Resp, T)>) -> Result<Accepted<T>> {
        prepare(&s)?;
        let mut rd = BufReader::with_capacity(FLUSH, s.clone());
        let first = read_u8(&mut rd)?;
        if first == LOGIN {
            let mut hs = snow::Builder::new(LOGIN_PATTERN.parse()?).build_responder()?;
            hs_read(&mut rd, &mut hs)?;
            hs_write(&mut s, &[LOGIN], &mut hs, &[])?;
            let channel = hs.get_handshake_hash().to_vec();
            let mut c = Conn::new(s, rd, hs)?;
            c.max_frame = LOGIN_FRAME;
            return Ok(Accepted::Login(c, channel));
        }
        let (cipher, mut id) = (first & !WITH_ID, None);
        if first & WITH_ID != 0 {
            let mut b = [0; 16];
            rd.read_exact(&mut b)?;
            id = Some(b);
        }
        let Some((key, who)) = key(id)? else {
            hs_raw(&mut rd)?;
            s.write_all(&[UNKNOWN])?;
            bail!("nieznane albo odłączone urządzenie");
        };
        let mut hs = noise(cipher, &key, false)?;
        if cipher == AES && !aes {
            // Doczytaj komunikat: zamknięcie gniazda z danymi w buforze skasowałoby odpowiedź.
            hs_read(&mut rd, &mut hs)?;
            s.write_all(&[REFUSED])?;
            bail!("ten serwer nie ma sprzętowego AES, klient połączy się ponownie z ChaCha20");
        }
        let hello = hs_read(&mut rd, &mut hs)?;
        let r = postcard::from_bytes(&hello).map_err(Into::into).and_then(|r| greet(who, r));
        let reply = match &r {
            Ok((resp, _)) => postcard::to_stdvec(resp)?,
            Err(e) => postcard::to_stdvec(&Resp::Err(format!("{e:#}")))?,
        };
        hs_write(&mut s, &[cipher], &mut hs, &reply)?;
        Ok(Accepted::Session(Conn::new(s, rd, hs)?, r?.1))
    }

    fn new(s: Link, rd: BufReader<Link>, hs: snow::HandshakeState) -> Result<Conn> {
        Ok(Conn {
            rd,
            wr: s,
            ts: hs.into_transport_mode()?,
            plain: Vec::with_capacity(PLAIN),
            out: Vec::with_capacity(FLUSH + 65537),
            enc: vec![0; 65535],
            inb: Vec::with_capacity(65535),
            pos: 0,
            max_frame: MAX_FRAME,
            sent: 0,
            received: 0,
        })
    }

    /// Wysyła ostatni komunikat i kończy połączenie. Zamknięcie gniazda z nieodczytanymi
    /// danymi skasowałoby komunikat w drodze, więc najpierw przez chwilę je odbieramy.
    pub fn finish(mut self, m: &impl Serialize) -> Result<()> {
        self.msg(m)?;
        self.flush()?;
        self.wr.socket(|s| s.shutdown(std::net::Shutdown::Write))?;
        self.set_read_timeout(Duration::from_secs(1))?;
        let end = std::time::Instant::now() + Duration::from_secs(5);
        let mut b = vec![0; 1 << 16];
        while std::time::Instant::now() < end && self.rd.read(&mut b)? > 0 {}
        Ok(())
    }

    pub fn set_read_timeout(&self, d: Duration) -> Result<()> {
        Ok(self.rd.get_ref().socket(|s| s.set_read_timeout(Some(d)))?)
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
        self.wr.flush()?;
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
        if n > self.max_frame {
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

    /// Pierwszy komunikat logowania.
    pub fn login_start(&mut self) -> Result<(u32, String, String)> {
        match self.recv()? {
            Login::Start { proto, email, device } => Ok((proto, email, device)),
            _ => bail!("oczekiwano adresu e-mail"),
        }
    }

    /// Kopia gniazda, którą można z innego wątku zerwać to połączenie.
    pub fn socket(&self) -> Result<TcpStream> {
        Ok(self.wr.socket(TcpStream::try_clone)?)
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
                let greet = |_: (), r| Ok((Resp::Rev(matches!(r, Req::Barrier) as u64), ()));
                if let Ok(Accepted::Session(mut c, _)) = Conn::accept(s.unwrap().into(), false, |_| Ok(Some(([1; 32], ()))), greet) {
                    let Ok(Frame::Chunk(p)) = c.frame() else { panic!() };
                    c.chunk(&p).unwrap();
                    c.flush().unwrap();
                }
            }
        });
        let connect = || Ok(TcpStream::connect(addr)?.into());
        let (mut c, r) = Conn::client(connect, &[1; 32].into(), &Req::Barrier).unwrap();
        assert!(matches!(r, Resp::Rev(1)));
        let p = Packed { hash: [3; 32], zstd: false, raw_len: 200_000, data: vec![5; 200_000] };
        c.chunk(&p).unwrap();
        c.flush().unwrap();
        assert!(matches!(c.frame().unwrap(), Frame::Chunk(q) if q.data == p.data));
        assert!(Conn::client(connect, &[2; 32].into(), &Req::Barrier).is_err(), "zły klucz");
    }

    #[test]
    fn addresses() {
        assert_eq!(web_address("https://a.pl"), Some((true, "a.pl", "a.pl:443".into())));
        assert_eq!(web_address("http://a.pl:7421/x"), Some((false, "a.pl:7421", "a.pl:7421".into())));
        assert_eq!(web_address("a.pl:7420"), None);
        for (typed, want) in [(" 192.168.1.10 ", "192.168.1.10:7420"), ("http://dom:9000/", "dom:9000"), ("http://10.0.0.1:7421/", "http://10.0.0.1:7421"), ("HTTPS://A.pl/", "https://a.pl"), ("nas", "nas:7420")] {
            assert_eq!(find_server(typed).unwrap(), want);
        }
    }

    /// Limit czasu musi działać na gnieździe, z którego czytamy, a nie na jego kopii.
    #[test]
    fn read_timeout_applies() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let hello = Req::Hello { proto: PROTO, folder: String::new(), device: String::new(), since: None };
        let server = std::thread::spawn(move || {
            let s = l.accept().unwrap().0;
            Conn::server(s, |_| Ok(Some(([1; 32], ()))), |_, _| Ok((Resp::Done, ()))).unwrap()
        });
        let (mut c, _) = Conn::client(|| Ok(TcpStream::connect(addr)?.into()), &[1; 32].into(), &hello).unwrap();
        let _server = server.join().unwrap();
        c.set_read_timeout(Duration::from_millis(200)).unwrap();
        let t = std::time::Instant::now();
        assert!(c.frame().is_err() && t.elapsed() < Duration::from_secs(5));
    }
}
