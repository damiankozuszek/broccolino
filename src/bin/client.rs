use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use homecloud::client::{init, Client, Config, Stats};
use std::path::PathBuf;

/// Klient Home Cloud
#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Połącz folder z biblioteką na serwerze
    Init {
        folder: PathBuf,
        /// Adres serwera, np. 192.168.1.10:7420
        #[arg(long)]
        server: String,
        /// Nazwa biblioteki (powstanie, jeśli jej nie ma)
        #[arg(long)]
        library: String,
        /// Plik z kluczem skopiowany z serwera (key.txt)
        #[arg(long)]
        key_file: PathBuf,
        /// Nazwa tego urządzenia, widoczna w plikach konfliktów
        #[arg(long)]
        device: Option<String>,
    },
    /// Zsynchronizuj raz i zakończ
    Sync { folder: PathBuf },
    /// Synchronizuj na bieżąco
    Watch { folder: PathBuf },
}

fn show(s: &Stats, pending: &[&str]) {
    if *s != Stats::default() {
        let mb = |b: u64| b as f64 / 1e6;
        println!(
            "wysłano {} plików ({:.1} MB), pobrano {} ({:.1} MB), usunięto lokalnie {}, na serwerze {}, konflikty {}",
            s.uploaded_files, mb(s.bytes_up), s.downloaded_files, mb(s.bytes_down), s.deleted_local, s.deleted_remote, s.conflicts
        );
    }
    for p in pending {
        println!("  oczekuje: {p}");
    }
}

fn main() -> Result<()> {
    match Args::parse().cmd {
        Cmd::Init { folder, server, library, key_file, device } => {
            let key = std::fs::read_to_string(&key_file).with_context(|| format!("nie można odczytać {}", key_file.display()))?;
            let device = device
                .or_else(|| std::env::var("COMPUTERNAME").ok())
                .or_else(|| std::env::var("HOSTNAME").ok())
                .unwrap_or_else(|| "urządzenie".into());
            let device = device.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect();
            init(&folder, &Config { server, library, device, key: homecloud::util::parse_key(&key)? })?;
            println!("Połączono. Teraz: hc sync lub hc watch");
        }
        Cmd::Sync { folder } => {
            let mut c = Client::open(&folder)?;
            let s = c.sync()?;
            show(&s, &c.pending());
            println!("Gotowe.");
        }
        Cmd::Watch { folder } => {
            println!("Obserwuję {}", folder.display());
            let mut old = Vec::new();
            Client::open(&folder)?.watch(|r, pending| {
                match r {
                    Ok(s) => {
                        // Tej samej listy oczekujących nie powtarzamy przy każdej próbie.
                        let fresh = pending != old;
                        show(&s, if fresh { pending } else { &[] });
                        old = pending.iter().map(|s| s.to_string()).collect();
                    }
                    Err(e) => eprintln!("{e:#}"),
                }
                true
            })?;
        }
    }
    Ok(())
}
