//! Symulator łącza: pośrednik TCP z opóźnieniem i limitem przepustowości.
//!
//! netsim NASŁUCH CEL RTT_MS MBIT
//!
//! Limit jest wspólny dla wszystkich połączeń, osobny dla każdego kierunku. Nawiązanie
//! połączenia też kosztuje pełne RTT. Nie symuluje strat pakietów ani rozpędzania TCP.
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{mpsc::sync_channel, Arc, Mutex};
use std::time::{Duration, Instant};

const WINDOW: usize = 256; // porcji po 16 KB w drodze, czyli okno 4 MB na połączenie

fn until(t: Instant) {
    std::thread::sleep(t.saturating_duration_since(Instant::now()));
}

fn pipe(mut from: TcpStream, mut to: TcpStream, link: Arc<Mutex<Instant>>, half: Duration, rate: f64, open: Instant) {
    let (tx, rx) = sync_channel::<(Instant, Vec<u8>)>(WINDOW);
    std::thread::spawn(move || {
        until(open);
        let mut b = vec![0; 16 << 10];
        while let Ok(n @ 1..) = from.read(&mut b) {
            let (start, end) = {
                let mut free = link.lock().unwrap();
                let start = Instant::now().max(*free);
                *free = start + Duration::from_secs_f64(n as f64 / rate);
                (start, *free)
            };
            if tx.send((end + half, b[..n].to_vec())).is_err() {
                break;
            }
            until(start);
        }
    });
    std::thread::spawn(move || {
        for (at, b) in rx {
            until(at);
            if to.write_all(&b).is_err() {
                break;
            }
        }
        let _ = to.shutdown(Shutdown::Both);
    });
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let rtt = Duration::from_secs_f64(a[2].parse::<f64>().unwrap() / 1e3);
    let rate = a[3].parse::<f64>().unwrap() * 1e6 / 8.0;
    let l = TcpListener::bind(&a[0]).unwrap();
    let (up, down) = (Arc::new(Mutex::new(Instant::now())), Arc::new(Mutex::new(Instant::now())));
    println!("gotowe");
    for s in l.incoming().flatten() {
        let Ok(t) = TcpStream::connect(&a[1]) else { continue };
        let _ = (s.set_nodelay(true), t.set_nodelay(true));
        let open = Instant::now() + rtt;
        pipe(s.try_clone().unwrap(), t.try_clone().unwrap(), up.clone(), rtt / 2, rate, open);
        pipe(t, s, down.clone(), rtt / 2, rate, open);
    }
}
