use clap::Parser;
use broccolino::server::{Keep, Server};
use std::path::PathBuf;
use std::time::Duration;

/// Serwer Broccolino
#[derive(Parser)]
struct Args {
    /// Katalog danych serwera
    #[arg(long)]
    data: PathBuf,
    #[arg(long, default_value = "0.0.0.0:7420")]
    listen: String,
    /// Ile dni trzymać usunięte pliki w koszu
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=36500))]
    keep_deleted: u32,
    /// Ile dni trzymać poprzednie wersje plików
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=36500))]
    keep_versions: u32,
    /// Odzyskaj miejsce od razu po starcie (normalnie raz na dobę)
    #[arg(long)]
    clean_now: bool,
}

fn main() -> anyhow::Result<()> {
    let a = Args::parse();
    let days = |d: u32| Duration::from_secs(d as u64 * 86400);
    let keep = Keep { deleted: days(a.keep_deleted), versions: days(a.keep_versions), ..Default::default() };
    let s = Server::bind(&a.data, &a.listen, keep)?;
    if a.clean_now {
        s.clean_now();
    }
    println!("Serwer działa na {}", s.addr());
    println!("Klucz dostępu dla klientów: {}", a.data.join("key.txt").display());
    s.run()
}
