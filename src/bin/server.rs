use clap::Parser;
use std::path::PathBuf;

/// Serwer Home Cloud
#[derive(Parser)]
struct Args {
    /// Katalog danych serwera
    #[arg(long)]
    data: PathBuf,
    #[arg(long, default_value = "0.0.0.0:7420")]
    listen: String,
}

fn main() -> anyhow::Result<()> {
    let a = Args::parse();
    let s = homecloud::server::Server::bind(&a.data, &a.listen)?;
    println!("Serwer działa na {}", s.addr());
    println!("Klucz dostępu dla klientów: {}", a.data.join("key.txt").display());
    s.run()
}
