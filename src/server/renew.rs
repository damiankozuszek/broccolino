//! The backup server follows the version of the main one by itself. The program that was started only watches over another
//! process, which keeps the copy. That process learns the version of the main server, downloads the same one from the
//! releases into `program` in the data directory and ends with the code `AGAIN`; then the newest program is started. One
//! that does not start is left aside until the next start, and the previous one goes on.
//!
//! Only the number comes from the main server, never the program: someone who breaks into it cannot run anything here.
use super::*;
use crate::client::update::{self, numbers};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;

/// Set for the process that keeps the copy: versions that did not start, with commas. Newer programs are started by older
/// ones, so its meaning and that of `AGAIN` and of the closed input cannot change.
const WATCHED: &str = "BROCCOLINO_WATCHED";
/// For tests: the program takes itself for another version.
const PRETEND: &str = "BROCCOLINO_VERSION";
const AGAIN: i32 = 75;
const NAME: &str = "broc-server-";
/// A program that ends sooner did not start.
const TRIAL: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(600);

type Number = [u32; 3];

fn own() -> Number {
    std::env::var(PRETEND).ok().and_then(|v| numbers(&v)).or(numbers(crate::VERSION)).unwrap_or_default()
}

fn text(n: Number) -> String {
    n.map(|n| n.to_string()).join(".")
}

fn place(data: &Path, n: Number) -> PathBuf {
    data.join("program").join(format!("{NAME}{}{}", text(n), std::env::consts::EXE_SUFFIX))
}

/// The downloaded programs.
fn programs(data: &Path) -> Vec<(Number, PathBuf)> {
    let all = std::fs::read_dir(data.join("program")).into_iter().flatten().flatten();
    all.filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        Some((numbers(name.strip_prefix(NAME)?.strip_suffix(std::env::consts::EXE_SUFFIX)?)?, e.path()))
    })
    .collect()
}

/// Removes everything but these programs. One that is running cannot be removed on Windows; the next time it can.
fn clean(data: &Path, keep: impl Fn(Number) -> bool) {
    let good: Vec<PathBuf> = programs(data).into_iter().filter(|p| keep(p.0)).map(|p| p.1).collect();
    for e in std::fs::read_dir(data.join("program")).into_iter().flatten().flatten().filter(|e| !good.contains(&e.path())) {
        let _ = std::fs::remove_file(e.path());
    }
}

/// Starts the newest program again and again. Returns only in the process that is to keep the copy.
pub fn watch(data: &Path) -> Result<()> {
    if std::env::var_os(WATCHED).is_some() {
        // The input closes when the watching process is gone.
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            std::process::exit(0);
        });
        return Ok(());
    }
    let mut failed: Vec<Number> = Vec::new();
    clean(data, |n| n > own());
    loop {
        let newer = programs(data).into_iter().filter(|p| p.0 > own() && !failed.contains(&p.0)).max();
        let mut c = Command::new(match &newer {
            Some(p) => p.1.clone(),
            None => std::env::current_exe()?,
        });
        c.args(std::env::args_os().skip(1)).stdin(Stdio::piped()).env(WATCHED, failed.iter().map(|n| text(*n)).collect::<Vec<_>>().join(","));
        if newer.is_some() {
            c.env_remove(PRETEND);
        }
        let begin = Instant::now();
        let end = c.spawn().and_then(|mut c| {
            let _input = c.stdin.take();
            c.wait()
        });
        match (end, newer) {
            (Ok(s), _) if s.code() == Some(AGAIN) => {}
            (end, Some((n, _))) if end.is_err() || begin.elapsed() < TRIAL => {
                eprintln!("version {} does not start ({}), so the previous one goes on", text(n), end.map_or_else(|e| e.to_string(), |s| s.to_string()));
                failed.push(n);
            }
            (end, _) => std::process::exit(end?.code().unwrap_or(1)),
        }
    }
}

/// Watches over the version in the process that keeps the copy.
pub(super) struct Renewal {
    data: PathBuf,
    on: bool,
    own: Number,
    failed: Vec<Number>,
    tried: Option<Instant>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    busy: AtomicBool,
    ready: AtomicBool,
    trouble: Mutex<String>,
}

impl Renewal {
    /// Without a watching process there is nobody to start the new program.
    pub fn new(data: &Path) -> Renewal {
        let failed = std::env::var(WATCHED);
        Renewal { data: data.into(), on: failed.is_ok(), own: own(), failed: failed.unwrap_or_default().split(',').filter_map(numbers).collect(), tried: None, state: Default::default() }
    }

    /// The version of this program, and why it is not that of the main server.
    pub fn report(&self) -> (String, String) {
        (text(self.own), self.state.trouble.lock().unwrap().clone())
    }

    /// Between two steps of the work: the new program takes over.
    pub fn pass_on(&self) {
        if self.state.ready.load(Relaxed) {
            std::process::exit(AGAIN);
        }
    }

    /// The main server has this version. The download goes on beside the work.
    pub fn want(&mut self, version: &str) {
        let Some(n) = numbers(version).filter(|n| self.on && *n > self.own) else {
            return self.state.trouble.lock().unwrap().clear();
        };
        if self.failed.contains(&n) {
            *self.state.trouble.lock().unwrap() = "this version does not start on this computer".into();
            return;
        }
        if self.tried.is_some_and(|t| t.elapsed() < PAUSE) || self.state.ready.load(Relaxed) || self.state.busy.swap(true, Relaxed) {
            return;
        }
        self.tried = Some(Instant::now());
        let (data, state, own) = (self.data.clone(), self.state.clone(), self.own);
        std::thread::spawn(move || {
            println!("downloading version {}, the same as on the main server", text(n));
            let r = download(&data, n);
            *state.trouble.lock().unwrap() = match &r {
                Ok(()) => String::new(),
                Err(e) => format!("{e:#}"),
            };
            match r {
                Ok(()) => state.ready.store(true, Relaxed),
                Err(e) => eprintln!("version {} could not be installed: {e:#}", text(n)),
            }
            clean(&data, |x| x == n || x == own);
            state.busy.store(false, Relaxed);
        });
    }
}

fn download(data: &Path, n: Number) -> Result<()> {
    let to = place(data, n);
    let dir = to.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let (packed, new) = (dir.join("new.zst"), dir.join(format!("new{}", std::env::consts::EXE_SUFFIX)));
    let name = format!("broc-server-{}-{}-{}.zst", text(n), std::env::consts::OS, std::env::consts::ARCH);
    update::server_program(&text(n), &name, &packed)?;
    let mut out = File::create(&new)?;
    zstd::stream::copy_decode(File::open(&packed)?, &mut out)?;
    #[cfg(unix)]
    out.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    out.sync_all()?;
    drop(out);
    if !answers(&new, &text(n)) {
        bail!("this version does not start on this computer");
    }
    Ok(std::fs::rename(new, to)?)
}

/// Whether the program works here and is what it should be.
fn answers(program: &Path, version: &str) -> bool {
    let run = || -> Result<bool> {
        let mut c: Child = Command::new(program).arg("--version").env_remove(PRETEND).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let end = Instant::now() + Duration::from_secs(20);
        while c.try_wait()?.is_none() {
            if Instant::now() > end {
                c.kill()?;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut said = String::new();
        c.stdout.take().unwrap().read_to_string(&mut said)?;
        Ok(c.wait()?.success() && said.split_whitespace().last() == Some(version))
    };
    run().unwrap_or(false)
}
