use broccolino::server::{mirror::Copy, renew, sheets, Keep, Server};
use clap::Parser;
use anyhow::{Context, Result};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

/// Watches the memory of the process that draws documents.
#[global_allocator]
static MEMORY: sheets::Fence = sheets::Fence;

/// Broccolino server
#[derive(Parser)]
#[command(version = broccolino::VERSION)]
struct Args {
    /// Server data directory
    #[arg(long, required_unless_present = "check")]
    data: Option<PathBuf>,
    #[arg(long, default_value = "0.0.0.0:7420")]
    listen: String,
    /// Web panel address, e.g. 0.0.0.0:7421 (off by default)
    #[arg(long)]
    web: Option<String>,
    /// How many days to keep deleted files in the trash
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=36500))]
    keep_deleted: u32,
    /// How many days to keep previous versions of files
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=36500))]
    keep_versions: u32,
    /// Be a backup server: keep an always current copy of the server at this address. Its key.txt has to be in the data
    /// directory. Started later without this option, the copy takes the place of the main server
    #[arg(long, value_name = "ADDRESS")]
    copy_of: Option<String>,
    /// Do not take the version of the main server by itself (only with --copy-of)
    #[arg(long)]
    no_updates: bool,
    /// Reclaim space right after start (normally once a day)
    #[arg(long)]
    clean_now: bool,
    /// Only check whether the server on this computer accepts connections
    #[arg(long)]
    check: bool,
}

fn main() -> Result<()> {
    if std::env::args().nth(1).is_some_and(|a| a == sheets::ARG) {
        sheets::work();
    }
    let a = Args::parse();
    let Some(data) = a.data.filter(|_| !a.check) else {
        let port = a.listen.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).context("no port number")?;
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3))?;
        return Ok(());
    };
    let days = |d: u32| Duration::from_secs(d as u64 * 86400);
    let keep = Keep { deleted: days(a.keep_deleted), versions: days(a.keep_versions), ..Default::default() };
    if let Some(server) = &a.copy_of {
        if !a.no_updates {
            renew::watch(&data)?;
        }
        let c = Copy::open(&data, server, keep)?;
        println!("Broccolino {} keeps a copy of {server}", broccolino::VERSION);
        // Only for --check: nobody can work with a copy.
        let l = TcpListener::bind(&a.listen)?;
        std::thread::spawn(move || l.incoming().for_each(drop));
        c.run();
    }
    let s = Server::bind(&data, &a.listen, keep)?;
    if a.clean_now {
        s.clean_now();
    }
    println!("Broccolino {} is running on {}", broccolino::VERSION, s.addr());
    println!("Access key for clients: {}", data.join("key.txt").display());
    if let Some(w) = &a.web {
        println!("Web panel: http://{}", s.web(w)?);
    }
    s.run()
}
