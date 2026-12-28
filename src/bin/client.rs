use anyhow::{Context, Result};
use broccolino::client::{autostart, find_server, forget, init, init_virtual, login, remote::Remote, settings, Client, Config, Stats};
use broccolino::face::{self, Mood};
use broccolino::i18n::{count, error, fill, tr, Lang};
use broccolino::proto::Version;
use broccolino::util::size;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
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

/// Broccolino client
#[derive(Parser)]
#[command(version = broccolino::VERSION, styles = STYLES)]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Connect a folder with the server: with the whole tree or with a chosen folder
    Init {
        folder: PathBuf,
        /// Server address, e.g. 192.168.1.10 or https://files.example.com
        #[arg(long)]
        server: String,
        /// Folder on the server, e.g. Home/Photos (created if missing); the whole tree if omitted
        #[arg(long, default_value = "/", hide_default_value = true, alias = "library")]
        path: String,
        /// E-mail address of the account; the program will ask for the password
        #[arg(long, required_unless_present = "key_file")]
        email: Option<String>,
        /// File with the password instead of a prompt, for scripts
        #[arg(long, requires = "email")]
        password_file: Option<PathBuf>,
        /// File with the server key (key.txt) instead of an account: the files of the server owner
        #[arg(long, conflicts_with = "email")]
        key_file: Option<PathBuf>,
        /// Name of this device, shown in the names of conflict files
        #[arg(long)]
        device: Option<String>,
        /// Windows: virtual drive, files are downloaded only when opened
        #[arg(long = "virtual")]
        on_demand: bool,
    },
    /// Synchronize once and exit
    Sync { folder: PathBuf },
    /// Keep synchronizing
    Watch { folder: PathBuf },
    /// Synchronize a folder in the background, also after a restart of the computer (without a folder: show the
    /// list)
    Autostart {
        folder: Option<PathBuf>,
        /// Stop synchronizing this folder in the background
        #[arg(long, requires = "folder")]
        off: bool,
    },
    /// Show the saved versions of a file
    Versions { file: PathBuf },
    /// Show deleted files
    Trash {
        folder: PathBuf,
        /// List every file instead of totals for deleted folders
        #[arg(long)]
        all: bool,
    },
    /// Restore a file or folder from the trash, or an earlier version of a file
    Restore {
        path: PathBuf,
        /// Version number from the `versions` command
        #[arg(long)]
        version: Option<u64>,
    },
    /// Permanently delete the contents of the trash
    EmptyTrash { folder: PathBuf },
}

/// Finished texts are translated here, just before they are printed.
fn line(t: &str) {
    face::line(&tr(t));
}

fn say(m: Mood, t: &str) {
    face::say(m, &tr(t));
}

/// The help in the language of the user.
fn translated(mut c: clap::Command) -> clap::Command {
    if Lang::own() == Lang::ENGLISH {
        return c;
    }
    let own = |s: Option<&clap::builder::StyledStr>| s.map(|s| tr(&s.to_string()));
    if let Some(t) = own(c.get_about()) {
        c = c.about(t);
    }
    let (options, arguments, commands) = (tr("Options"), tr("Arguments"), tr("Commands"));
    let usage = tr("Usage:");
    c = c.disable_help_subcommand(true).subcommand_help_heading(commands.clone()).subcommand_value_name(tr("COMMAND"));
    let head = c.get_styles().get_header().to_owned();
    c = c.help_template(format!("{{before-help}}{{about-with-newline}}\n{head}{usage}{head:#} {{usage}}\n\n{{all-args}}{{after-help}}"));
    c.build();
    c = c.mut_args(|a| {
        let help = own(a.get_help());
        let heading = if a.is_positional() { &arguments } else { &options };
        let a = a.help_heading(heading.clone());
        match help { Some(t) => a.help(t), None => a }
    });
    c.mut_subcommands(translated)
}

fn date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map_or("?".into(), |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
}

/// One line per file, and for a folder that is no longer on the disk one line with the total.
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
        let what = if folder { fill("  (folder, files: {})", &[&n.to_string()]) } else { String::new() };
        let left = fill("disappears in {}", &[&count("{} day|{} days", left as u64)]);
        face::line(&format!("{}  {:>10}  {left}  {name}{what}", date(until), size(bytes)));
    }
}

fn show(s: &Stats, pending: &[&str]) {
    if let Some(t) = s.summary() {
        line(&t);
    }
    if s.over_quota > 0 && !pending.is_empty() {
        line(&format!("The account is out of space; files not uploaded: {}. Empty the trash or ask the administrator for more.", s.over_quota));
    }
    if s.read_only > 0 && !pending.is_empty() {
        line(&format!("The folder was shared as read-only; the changes stay on this computer: {}.", s.read_only));
    }
    for p in pending {
        face::line(&format!("  {}", fill("waiting: {}", &[p])));
    }
}

fn main() {
    settings::use_language();
    if let Err(e) = run() {
        face::fail(&error(&e));
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::from_arg_matches(&translated(Args::command()).get_matches()).unwrap_or_else(|e| e.exit());
    match args.cmd {
        Cmd::Init { folder, server, path, email, password_file, key_file, device, on_demand } => {
            let read = |p: &PathBuf| std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()));
            let device = device.unwrap_or_else(broccolino::util::computer_name);
            let device = device.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect();
            let device: String = device;
            let server = find_server(&server)?;
            let key = match (&key_file, &email) {
                (Some(f), _) => broccolino::util::parse_key(&read(f)?)?.into(),
                (None, email) => {
                    let password = match &password_file {
                        Some(f) => read(f)?.trim_end_matches(['\r', '\n']).to_string(),
                        None => rpassword::prompt_password(tr("Password: "))?,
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
            say(Mood::Happy, "Connected. Next: broc sync or broc watch");
        }
        Cmd::Sync { folder } => {
            let mut c = Client::open(&folder)?;
            let s = c.sync()?;
            show(&s, &c.pending());
            say(if s.conflicts > 0 { Mood::Conflict } else { Mood::Happy }, if s.conflicts > 0 { "Done. Both versions were kept where there were conflicts." } else { "Done." });
        }
        Cmd::Watch { folder } => {
            say(Mood::Happy, &format!("Watching {}", folder.display()));
            let mut old = Vec::new();
            Client::open(&folder)?.watch(|r, pending| {
                match r {
                    Ok(s) => {
                        // We do not repeat the same list of pending files at every attempt.
                        let fresh = pending != old;
                        show(&s, if fresh { pending } else { &[] });
                        old = pending.iter().map(|s| s.to_string()).collect();
                    }
                    Err(e) => face::warn(&error(&e)),
                }
                true
            })?;
        }
        Cmd::Autostart { folder, off } => {
            if let Some(f) = &folder {
                autostart::set(f, !off)?;
            }
            match autostart::folders()? {
                v if v.is_empty() => say(Mood::Asleep, "No folder is synchronized in the background."),
                v => {
                    let off = !autostart::running();
                    let mut t = tr(if off { "Synchronized in the background (the program is not running now):" } else { "Synchronized in the background:" });
                    v.iter().for_each(|f| t += &format!("\n  {}", f.display()));
                    face::say(if off { Mood::Asleep } else { Mood::Happy }, &t);
                }
            }
        }
        Cmd::Versions { file } => {
            let mut r = Remote::open(&file)?;
            let (items, keep) = r.versions()?;
            for v in &items {
                let note = if v.until.is_none() { tr("  current") } else { String::new() };
                let old = if v.path.to_lowercase() == r.path.to_lowercase() { String::new() } else { fill("  as {}", &[&v.path]) };
                face::line(&format!("{:>8}  {}  {:>10}  {}{old}{note}", v.rev, date(v.time), size(v.size), Lang::own().device(&v.device)));
            }
            match items.len() {
                0 => line("The server has no versions of this file."),
                _ => line(&format!("Older versions are kept for {} days. To restore one: broc restore FILE --version NUMBER", keep / 86400)),
            }
        }
        Cmd::Trash { folder, all } => {
            let mut r = Remote::open(&folder)?;
            let (items, keep) = r.trash()?;
            if items.is_empty() {
                say(Mood::Happy, "The trash is empty.");
            }
            show_trash(&r, &items, keep, all);
        }
        Cmd::Restore { path, version } => match Remote::open(&path)?.restore(version)? {
            0 => line("There was nothing to restore."),
            n => line(&format!("Files restored on the server: {n}. They reach the disk with the next synchronization (watch does it right away).")),
        },
        Cmd::EmptyTrash { folder } => {
            let mut r = Remote::open(&folder)?;
            r.path.clear(); // always the whole connected folder
            let items = r.trash()?.0;
            if items.is_empty() {
                say(Mood::Happy, "The trash is empty.");
                return Ok(());
            }
            let total = items.iter().map(|v| v.size).sum();
            line(&format!("Files in the trash of the whole connected folder: {} ({}). They cannot be recovered after deletion.", items.len(), size(total)));
            print!("{}", tr("Type YES to delete permanently: "));
            std::io::stdout().flush()?;
            let mut s = String::new();
            std::io::stdin().read_line(&mut s)?;
            if s.trim() == tr("YES") {
                line(&format!("Files deleted: {}. The server will free the space during cleanup.", r.empty_trash()?));
            } else {
                line("Nothing was deleted.");
            }
        }
    }
    Ok(())
}
