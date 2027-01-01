//! A new version of the desktop program: finding it, downloading it, and putting it in the place of this one. The server
//! goes first: the program takes the version its server has, and only tells about newer ones.
use super::*;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/damiankozuszek/broccolino/releases/latest";
/// The page for those who have to update by hand.
pub const PAGE: &str = "https://github.com/damiankozuszek/broccolino/releases/latest";
/// What is new in a version.
pub fn notes(version: &str) -> String {
    format!("https://github.com/damiankozuszek/broccolino/releases/tag/v{version}")
}
const PREFIX: &str = "broccolino-update-";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The installer for this system: its name, address, size and SHA-256.
    file: Option<(String, String, u64, String)>,
}

/// The server the program is connected with. Servers up to 0.5.2 do not tell their version, and here it is empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub version: String,
    pub admin: bool,
}

impl Host {
    pub fn ask(root: &Path) -> Result<Host> {
        let mut r = remote::Remote::open(root)?;
        // Only administrators have no limit, or those they trust.
        let free = r.account()?.limit.is_none();
        match r.version() {
            Ok((version, admin)) => Ok(Host { version, admin }),
            Err(e) if e.downcast_ref::<std::io::Error>().is_some() => Err(e),
            Err(_) => Ok(Host { version: String::new(), admin: free }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The program can be updated.
    Program(Release),
    /// The server has to be updated first.
    Server(String),
}

/// Servers 0.5.3 and 0.5.4 tell their version with the "v" of the release tag.
fn bare(v: &str) -> &str {
    v.trim_start_matches('v')
}

pub(crate) fn numbers(v: &str) -> Option<[u32; 3]> {
    let v: Vec<u32> = bare(v).split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok()
}

/// Another address of the list of versions, for tests.
fn other_place() -> Option<String> {
    std::env::var("BROCCOLINO_UPDATES").ok().filter(|v| !v.is_empty())
}

/// Downloads into `out`; `step` gets the number of bytes and says whether to go on.
fn get(url: &str, limit: u64, out: &mut impl Write, mut step: impl FnMut(u64) -> bool) -> Result<()> {
    let mut url = url.to_string();
    for _ in 0..5 {
        if !url.starts_with("https://") && other_place().is_none() {
            bail!("unexpected answer");
        }
        let (mut link, host) = crate::net::dial(&url)?;
        let path = url.splitn(4, '/').nth(3).unwrap_or("");
        // In version 1.0 the answer always comes in one piece.
        write!(link, "GET /{path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: broccolino\r\nAccept: */*\r\n\r\n")?;
        link.flush()?;
        let head = crate::net::read_head(&mut link)?;
        let field = |name: &str| head.lines().filter_map(|l| l.split_once(':')).find(|l| l.0.eq_ignore_ascii_case(name)).map(|l| l.1.trim().to_string());
        match head.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0) {
            200 => {}
            301 | 302 | 303 | 307 | 308 => {
                url = field("location").context("unexpected answer")?;
                continue;
            }
            code => bail!("{host} answered with error {code}"),
        }
        let size: Option<u64> = field("content-length").and_then(|l| l.parse().ok());
        let (mut b, mut n) = (vec![0; 1 << 16], 0);
        while size.is_none_or(|s| n < s) {
            let k = match link.read(&mut b) {
                Ok(0) => break,
                Err(e) if size.is_none() && e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                r => r?,
            };
            n += k as u64;
            if n > limit {
                bail!("unexpected answer");
            }
            out.write_all(&b[..k])?;
            if !step(n) {
                bail!("cancelled");
            }
        }
        if size.is_some_and(|s| s != n) {
            bail!("the downloaded file is damaged");
        }
        return Ok(());
    }
    bail!("unexpected answer")
}

fn parse(json: &[u8]) -> Result<Release> {
    let v: serde_json::Value = serde_json::from_slice(json)?;
    let version = bare(v["tag_name"].as_str().unwrap_or("")).to_string();
    numbers(&version).context("unexpected answer")?;
    let name = if cfg!(windows) {
        format!("Broccolino-client-{version}.exe")
    } else if cfg!(target_os = "macos") {
        format!("Broccolino-client-{version}.dmg")
    } else {
        format!("broccolino-client_{version}_{}.deb", if cfg!(target_arch = "x86_64") { "amd64" } else { "arm64" })
    };
    let file = attached(&v, name);
    Ok(Release { version, file })
}

fn attached(v: &serde_json::Value, name: String) -> Option<(String, String, u64, String)> {
    let a = v["assets"].as_array()?.iter().find(|a| a["name"] == name.as_str())?;
    let sum = a["digest"].as_str()?.strip_prefix("sha256:")?;
    Some((name, a["browser_download_url"].as_str()?.into(), a["size"].as_u64()?, sum.to_ascii_lowercase()))
}

/// Downloads a program of the server, for a backup server.
pub(crate) fn server_program(version: &str, name: &str, to: &Path) -> Result<()> {
    let mut b = Vec::new();
    get(&address(Some(version)), 4 << 20, &mut b, |_| true)?;
    let file = attached(&serde_json::from_slice(&b)?, name.into());
    save(&file.context("there is no program of this version for this kind of computer; update the backup server by hand")?, to, |_| true)
}

/// The downloaded file has to be exactly the one from the list.
fn save((_, url, size, sum): &(String, String, u64, String), to: &Path, step: impl FnMut(u64) -> bool) -> Result<()> {
    let mut out = Summed(File::create(to)?, ring::digest::Context::new(&ring::digest::SHA256));
    get(url, *size, &mut out, step)?;
    out.0.sync_all()?;
    if out.0.metadata()?.len() != *size || util::to_hex(out.1.finish().as_ref()) != *sum {
        bail!("the downloaded file is damaged");
    }
    Ok(())
}

fn address(version: Option<&str>) -> String {
    let mut url = other_place().unwrap_or(LATEST.into());
    if let Some(v) = version {
        url = format!("{}tags/v{}", url.strip_suffix("latest").unwrap_or(&url), bare(v));
    }
    url
}

fn release(version: Option<&str>) -> Result<Release> {
    let mut b = Vec::new();
    get(&address(version), 4 << 20, &mut b, |_| true)?;
    parse(&b)
}

/// What there is to do. Without a server the newest version is right.
pub fn check(host: Option<&Host>) -> Result<Option<News>> {
    let own = numbers(crate::VERSION);
    if let Some(h) = host.filter(|h| numbers(&h.version) > own) {
        return Ok(Some(News::Program(release(Some(&h.version))?)));
    }
    let r = release(None)?;
    Ok(match host {
        Some(h) => (numbers(&r.version) > numbers(&h.version)).then_some(News::Server(r.version)),
        None => (numbers(&r.version) > own).then_some(News::Program(r)),
    })
}

impl Release {
    /// Whether the program can install it by itself. A copy unpacked by hand has to be replaced by hand.
    pub fn installable(&self) -> bool {
        self.file.is_some() && installed().is_some()
    }

    pub fn size(&self) -> u64 {
        self.file.as_ref().map_or(0, |f| f.2)
    }

    /// Downloads the installer into a new temporary folder.
    pub fn download(&self, step: impl FnMut(u64) -> bool) -> Result<PathBuf> {
        let file = self.file.as_ref().context("unexpected answer")?;
        let dir = std::env::temp_dir().join(format!("{PREFIX}{}", util::to_hex(&util::random::<8>())));
        new_folder(&dir)?;
        if let Err(e) = save(file, &dir.join(&file.0), step) {
            clean(&dir);
            return Err(e);
        }
        Ok(dir)
    }

    /// Installs what was downloaded. Afterwards a new process stops this one, removes the files and goes on with its
    /// work. On Windows this one is stopped by the installer.
    pub fn install(&self, dir: &Path) -> Result<()> {
        let r = (|| {
            let file = dir.join(&self.file.as_ref().context("unexpected answer")?.0);
            let at = installed().context("unexpected answer")?;
            sys::install(&file, &at, dir, &self.version)
        })();
        if r.is_err() {
            clean(dir);
        }
        r
    }
}

/// Nobody else may look into it or change anything there.
fn new_folder(p: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(p);
    #[cfg(not(unix))]
    std::fs::create_dir(p)
}

/// Everything without a window, for `--update`. `false`: there is no newer version.
pub fn all_at_once() -> Result<bool> {
    let host = settings::folders()?.first().map(|f| Host::ask(f)).transpose()?;
    let Some(News::Program(r)) = check(host.as_ref())? else { return Ok(false) };
    if !r.installable() {
        bail!("this copy of the program was not installed; download the new version from {PAGE}");
    }
    r.install(&r.download(|_| true)?)?;
    Ok(true)
}

struct Summed(File, ring::digest::Context);

impl Write for Summed {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.update(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Removes the temporary folder, and only one of ours. The program that installed may still be closing.
fn clean(dir: &Path) {
    let ours = dir.parent() == Some(&std::env::temp_dir()) && dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(PREFIX));
    for _ in 0..40 {
        if !ours || std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The first steps of a freshly installed program: `--updated FOLDER VERSION`. Says whether it is that version.
pub fn finish(dir: &Path, version: &str) -> bool {
    if let Err(e) = autostart::stop() {
        eprintln!("{e:#}");
    }
    let dir = dir.to_path_buf();
    std::thread::spawn(move || clean(&dir));
    version == crate::VERSION
}

fn start(program: &Path, dir: &Path, version: &str) -> Result<()> {
    let mut c = Command::new(program);
    c.arg("--updated").arg(dir).arg(version).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    autostart::detach(&mut c);
    c.spawn().with_context(|| format!("cannot start {}", program.display()))?;
    Ok(())
}

/// The program, when it was put in its place by an installer.
fn installed() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?;
    sys::installed(&p).then_some(p)
}

/// For the copy of the program in the temporary folder: `--install INSTALLER PROGRAM VERSION`.
#[cfg(windows)]
pub fn run_installer(file: &Path, program: &Path, version: &str) -> Result<()> {
    let done = Command::new(file).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]).status();
    if !done.as_ref().is_ok_and(|s| s.success()) {
        eprintln!("the installer failed: {done:?}");
    }
    // Also after a failure: the old program goes on working, and says what happened.
    start(program, file.parent().context("no folder")?, version)
}

#[cfg(windows)]
mod sys {
    use super::*;

    pub fn installed(program: &Path) -> bool {
        program.with_file_name("unins000.exe").exists()
    }

    /// The installer replaces the running program, so a copy of it has to watch over that.
    pub fn install(file: &Path, program: &Path, dir: &Path, version: &str) -> Result<()> {
        let copy = dir.join("broccolino-update.exe");
        std::fs::copy(program, &copy)?;
        let mut c = Command::new(&copy);
        c.arg("--install").arg(file).arg(program).arg(version).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        autostart::detach(&mut c);
        c.spawn().with_context(|| format!("cannot start {}", copy.display()))?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::*;

    /// $1: the application in the disk image, $2: the installed one.
    const SWAP: &str = r#"set -e
new="${2%/*}/.Broccolino-new.app" old="${2%/*}/.Broccolino-old.app"
rm -rf "$new" "$old"
ditto "$1" "$new"
codesign --verify --deep --strict "$new"
mv "$2" "$old"
mv "$new" "$2" || { mv "$old" "$2"; exit 1; }
rm -rf "$old""#;
    const ASK: &str = "on run a\ndo shell script \"/bin/sh -c \" & quoted form of item 1 of a & \" sh \" & quoted form of item 2 of a & \" \" & quoted form of item 3 of a with administrator privileges\nend run";

    fn app(program: &Path) -> Option<&Path> {
        program.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app"))
    }

    /// Not when it was started straight from the disk image, or from the place where macOS puts unknown programs.
    pub fn installed(program: &Path) -> bool {
        app(program).is_some_and(|a| !a.starts_with("/Volumes") && !a.to_string_lossy().contains("/AppTranslocation/"))
    }

    pub fn install(file: &Path, program: &Path, dir: &Path, version: &str) -> Result<()> {
        let app = app(program).context("no folder")?;
        let image = dir.join("image");
        run(Command::new("hdiutil").args(["attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint"]).arg(&image).arg(file))?;
        let new = image.join("Broccolino.app");
        let free = |p: &Path| Command::new("test").arg("-w").arg(p).status().is_ok_and(|s| s.success());
        let r = if free(app) && app.parent().is_some_and(free) {
            run(Command::new("/bin/sh").args(["-c", SWAP, "sh"]).arg(new).arg(app))
        } else {
            run(Command::new("osascript").args(["-e", ASK, SWAP]).arg(new).arg(app))
        };
        let _ = run(Command::new("hdiutil").args(["detach", "-quiet", "-force"]).arg(&image));
        r?;
        start(program, dir, version)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod sys {
    use super::*;

    /// Only from the package; then the system knows where the program came from.
    pub fn installed(program: &Path) -> bool {
        let o = Command::new("dpkg-query").arg("-S").arg(program).stderr(Stdio::null()).output();
        o.is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"broccolino-client"))
    }

    pub fn install(file: &Path, program: &Path, dir: &Path, version: &str) -> Result<()> {
        // The system asks for the password in a window of its own.
        let mut c = Command::new(if is_root() { "env" } else { "pkexec" });
        run(c.args(["apt-get", "install", "-qy", "--reinstall"]).arg(file))?;
        start(program, dir, version)
    }

    fn is_root() -> bool {
        std::fs::metadata("/proc/self").is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == 0)
    }
}

/// Runs a command to its end. Its words go into the error.
#[cfg(not(windows))]
fn run(c: &mut Command) -> Result<()> {
    let name = c.get_program().to_string_lossy().into_owned();
    let o = c.stdin(Stdio::null()).output().with_context(|| format!("cannot start {name}"))?;
    let said = String::from_utf8_lossy(&o.stderr).trim().to_string();
    // 126 and 127: pkexec without the password; -128: the same in macOS.
    if name == "pkexec" && matches!(o.status.code(), Some(126 | 127)) || said.ends_with("(-128)") {
        bail!("the password was not given, so nothing has changed");
    }
    if !o.status.success() {
        eprintln!("{name}: {said}");
        bail!("the new version could not be installed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(numbers("0.10.0") > numbers("0.9.9"));
        assert_eq!([numbers("0.5"), numbers("0.5.2-beta"), numbers("")], [None; 3]);
        assert!(parse(br#"{"tag_name":"v1.2.3","assets":[]}"#).unwrap().file.is_none());
        assert!(parse(br#"{"message":"rate limit"}"#).is_err());
    }

    #[test]
    fn only_our_folders_are_removed() {
        let d = tempfile::tempdir().unwrap();
        clean(d.path());
        assert!(d.path().exists());
    }

    /// cargo test --lib real_release -- --ignored
    #[test]
    #[ignore = "uses the network"]
    fn real_release() {
        let mut b = Vec::new();
        get(LATEST, 4 << 20, &mut b, |_| true).unwrap();
        let r = parse(&b).unwrap();
        let mut steps = 0;
        let dir = r.download(|_| { steps += 1; true }).unwrap();
        assert!(steps > 10 && std::fs::read_dir(&dir).unwrap().count() == 1);
        assert!(r.download(|n| n < 1 << 20).unwrap_err().to_string().contains("cancelled"));
        let bad = Release { file: r.file.clone().map(|f| (f.0, f.1, f.2, "00".into())), ..r };
        assert!(bad.download(|_| true).unwrap_err().to_string().contains("damaged"));
        clean(&dir);
        assert!(!dir.exists());
    }
}
