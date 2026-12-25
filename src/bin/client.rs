use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use broccolino::client::{find_server, forget, init, init_virtual, login, remote::Remote, Client, Config, Stats};
use broccolino::face::{fail, line, say, warn, Mood};
use broccolino::proto::Version;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

const STYLES: clap::builder::Styles = {
    use clap::builder::styling::{Color, RgbColor, Style, Styles};
    const fn ink(r: u8, g: u8, b: u8) -> Style {
        Style::new().fg_color(Some(Color::Rgb(RgbColor(r, g, b))))
    }
    let (stem, leaf, red) = (ink(197, 232, 165).bold(), ink(126, 224, 138), ink(255, 123, 107));
    Styles::styled().header(stem).usage(stem).literal(leaf).placeholder(ink(143, 178, 150)).valid(leaf).invalid(red).error(red)
};

/// Klient Broccolino
#[derive(Parser)]
#[command(version = broccolino::VERSION, styles = STYLES)]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Połącz folder z serwerem: z całym drzewem albo z wybranym folderem
    Init {
        folder: PathBuf,
        /// Adres serwera, np. 192.168.1.10 albo https://pliki.example.com
        #[arg(long)]
        server: String,
        /// Folder na serwerze, np. Dom/Zdjęcia (powstanie, jeśli go nie ma); bez tego całe drzewo
        #[arg(long, default_value = "/", hide_default_value = true, alias = "library")]
        path: String,
        /// Adres e-mail konta; o hasło program zapyta
        #[arg(long, required_unless_present = "key_file")]
        email: Option<String>,
        /// Plik z hasłem zamiast pytania, do skryptów
        #[arg(long, requires = "email")]
        password_file: Option<PathBuf>,
        /// Plik z kluczem serwera (key.txt) zamiast konta: pliki właściciela serwera
        #[arg(long, conflicts_with = "email")]
        key_file: Option<PathBuf>,
        /// Nazwa tego urządzenia, widoczna w plikach konfliktów
        #[arg(long)]
        device: Option<String>,
        /// Windows: dysk wirtualny, pliki pobierają się dopiero przy otwarciu
        #[arg(long = "virtual")]
        on_demand: bool,
    },
    /// Zsynchronizuj raz i zakończ
    Sync { folder: PathBuf },
    /// Synchronizuj na bieżąco
    Watch { folder: PathBuf },
    /// Synchronizuj folder w tle, także po ponownym uruchomieniu komputera (bez folderu: pokaż listę)
    Autostart {
        folder: Option<PathBuf>,
        /// Przestań synchronizować ten folder w tle
        #[arg(long, requires = "folder")]
        off: bool,
    },
    /// Pokaż zapisane wersje pliku
    Versions { file: PathBuf },
    /// Pokaż usunięte pliki
    Trash {
        folder: PathBuf,
        /// Wypisz każdy plik zamiast sum dla usuniętych folderów
        #[arg(long)]
        all: bool,
    },
    /// Przywróć plik lub folder z kosza albo wcześniejszą wersję pliku
    Restore {
        path: PathBuf,
        /// Numer wersji z polecenia `versions`
        #[arg(long)]
        version: Option<u64>,
    },
    /// Trwale usuń zawartość kosza
    EmptyTrash { folder: PathBuf },
}

fn date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map_or("?".into(), |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
}

fn size(b: u64) -> String {
    match b {
        0..1000 => format!("{b} B"),
        1000..1_000_000 => format!("{:.1} KB", b as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b as f64 / 1e6),
        _ => format!("{:.2} GB", b as f64 / 1e9),
    }
}

/// Jeden wiersz na plik, a dla folderu, którego nie ma już na dysku, jeden z sumą.
fn show_trash(r: &Remote, items: &[Version], keep: u64, all: bool) {
    let mut rows: BTreeMap<String, (bool, usize, u64, i64)> = BTreeMap::new();
    for v in items {
        let gone = v.path.match_indices('/').map(|(i, _)| &v.path[..i]).find(|d| !r.root.join(d).exists());
        let (name, folder) = gone.filter(|_| !all).map_or((v.path.as_str(), false), |d| (d, true));
        let e = rows.entry(name.into()).or_insert((folder, 0, 0, i64::MAX));
        *e = (folder, e.1 + 1, e.2 + v.size, e.3.min(v.until.unwrap_or(0)));
    }
    let now = chrono::Utc::now().timestamp();
    for (name, (folder, n, bytes, until)) in rows {
        let left = (until + keep as i64 - now).max(0) / 86400;
        let what = if folder { format!("  (folder, plików: {n})") } else { String::new() };
        line(&format!("{}  {:>10}  zniknie za {left:>3} dni  {name}{what}", date(until), size(bytes)));
    }
}

fn show(s: &Stats, pending: &[&str]) {
    if let Some(t) = s.summary() {
        line(&t);
    }
    if s.over_quota > 0 && !pending.is_empty() {
        line(&format!("Na koncie brakuje miejsca; nie wysłano plików: {}. Opróżnij kosz albo poproś administratora o więcej.", s.over_quota));
    }
    if s.read_only > 0 && !pending.is_empty() {
        line(&format!("Folder udostępniony tylko do odczytu; zmiany zostają na tym komputerze: {}.", s.read_only));
    }
    for p in pending {
        line(&format!("  oczekuje: {p}"));
    }
}

fn main() {
    if let Err(e) = run() {
        fail(&format!("{e:?}"));
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    match Args::parse().cmd {
        Cmd::Init { folder, server, path, email, password_file, key_file, device, on_demand } => {
            let read = |p: &PathBuf| std::fs::read_to_string(p).with_context(|| format!("nie można odczytać {}", p.display()));
            let device = device
                .or_else(|| std::env::var("COMPUTERNAME").ok())
                .or_else(|| std::env::var("HOSTNAME").ok())
                .unwrap_or_else(|| "urządzenie".into());
            let device = device.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect();
            let device: String = device;
            let server = find_server(&server)?;
            let key = match (&key_file, &email) {
                (Some(f), _) => broccolino::util::parse_key(&read(f)?)?.into(),
                (None, email) => {
                    let password = match &password_file {
                        Some(f) => read(f)?.trim_end_matches(['\r', '\n']).to_string(),
                        None => rpassword::prompt_password("Hasło: ")?,
                    };
                    login(&server, email.as_deref().unwrap_or_default(), &password, &device)?
                }
            };
            let cfg = Config { server, remote: path, device, key };
            let r = if on_demand {
                std::fs::create_dir_all(&folder)?;
                init_virtual(&folder, &cfg, true)
            } else {
                init(&folder, &cfg)
            };
            if r.is_err() {
                forget(&cfg);
            }
            r?;
            say(Mood::Happy, "Połączono. Teraz: broc sync lub broc watch");
        }
        Cmd::Sync { folder } => {
            let mut c = Client::open(&folder)?;
            let s = c.sync()?;
            show(&s, &c.pending());
            say(if s.conflicts > 0 { Mood::Conflict } else { Mood::Happy }, if s.conflicts > 0 { "Gotowe. W konfliktach zostały obie wersje." } else { "Gotowe." });
        }
        Cmd::Watch { folder } => {
            say(Mood::Happy, &format!("Obserwuję {}", folder.display()));
            let mut old = Vec::new();
            Client::open(&folder)?.watch(|r, pending| {
                match r {
                    Ok(s) => {
                        // Tej samej listy oczekujących nie powtarzamy przy każdej próbie.
                        let fresh = pending != old;
                        show(&s, if fresh { pending } else { &[] });
                        old = pending.iter().map(|s| s.to_string()).collect();
                    }
                    Err(e) => warn(&format!("{e:#}")),
                }
                true
            })?;
        }
        #[cfg(windows)]
        Cmd::Autostart { folder, off } => {
            use broccolino::client::autostart;
            if let Some(f) = &folder {
                autostart::set(f, !off)?;
            }
            match autostart::folders()? {
                v if v.is_empty() => say(Mood::Asleep, "Żaden folder nie jest synchronizowany w tle."),
                v => {
                    let off = autostart::window().is_null();
                    let mut t = format!("Synchronizowane w tle{}:", if off { " (program jest teraz zatrzymany)" } else { "" });
                    v.iter().for_each(|f| t += &format!("\n  {}", f.display()));
                    say(if off { Mood::Asleep } else { Mood::Happy }, &t);
                }
            }
        }
        #[cfg(not(windows))]
        Cmd::Autostart { .. } => anyhow::bail!("na Linuksie użyj usługi systemd opisanej w README"),
        Cmd::Versions { file } => {
            let mut r = Remote::open(&file)?;
            let (items, keep) = r.versions()?;
            for v in &items {
                let note = if v.until.is_none() { "  bieżąca" } else { "" };
                let old = if v.path.to_lowercase() == r.path.to_lowercase() { String::new() } else { format!("  jako {}", v.path) };
                line(&format!("{:>8}  {}  {:>10}  {}{old}{note}", v.rev, date(v.time), size(v.size), v.device));
            }
            match items.len() {
                0 => line("Serwer nie ma żadnej wersji tego pliku."),
                _ => line(&format!("Starsze wersje są trzymane {} dni. Przywracanie: broc restore PLIK --version NUMER", keep / 86400)),
            }
        }
        Cmd::Trash { folder, all } => {
            let mut r = Remote::open(&folder)?;
            let (items, keep) = r.trash()?;
            if items.is_empty() {
                say(Mood::Happy, "Kosz jest pusty.");
            }
            show_trash(&r, &items, keep, all);
        }
        Cmd::Restore { path, version } => match Remote::open(&path)?.restore(version)? {
            0 => line("Nie było czego przywracać."),
            n => line(&format!("Przywrócono na serwerze plików: {n}. Na dysk trafią przy synchronizacji (watch zrobi to od razu).")),
        },
        Cmd::EmptyTrash { folder } => {
            let mut r = Remote::open(&folder)?;
            r.path.clear(); // zawsze cały połączony folder
            let items = r.trash()?.0;
            if items.is_empty() {
                say(Mood::Happy, "Kosz jest pusty.");
                return Ok(());
            }
            let total = items.iter().map(|v| v.size).sum();
            line(&format!("Plików w koszu całego połączonego folderu: {} ({}). Po usunięciu nie da się ich odzyskać.", items.len(), size(total)));
            print!("Wpisz TAK, aby usunąć trwale: ");
            std::io::stdout().flush()?;
            let mut s = String::new();
            std::io::stdin().read_line(&mut s)?;
            if s.trim() == "TAK" {
                line(&format!("Usunięto plików: {}. Serwer zwolni miejsce przy czyszczeniu.", r.empty_trash()?));
            } else {
                line("Nic nie usunięto.");
            }
        }
    }
    Ok(())
}
