//! Pages of PDF files drawn by the server: the panel asks for the part of a page that is on the screen, in exactly the
//! size it has there. So nobody downloads a drawing of hundreds of megabytes to see one corner of it, and it is sharp at
//! every zoom.
//!
//! The drawing happens in a separate process, started for one document. A damaged or malicious file can at worst stop that
//! process, never the server; its time and memory are limited, and everything it took is given back when it ends.
use super::files::{File, Res, Scope};
use super::web::{common, header, refuse, Blocks, Panel, Reply};
use super::*;
use crate::accounts::may;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::{interpret_page, hayro_cmap::BfString, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings};
use hayro::hayro_syntax::object::{Array, Dict, Name, ObjRef, Object, String as Text};
use hayro::hayro_syntax::{page::Page, LoadPdfError, Pdf, PdfData};
use hayro::vello_cpu::kurbo::{Affine, BezPath, Point, Rect};
use hayro::vello_cpu::{color::palette::css::WHITE, Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{render_into, RenderCache, RenderSettings};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{BufRead, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Condvar, OnceLock};

/// The argument with which the server starts itself for drawing.
pub const ARG: &str = "--draw-sheets";
/// Larger files are left to the browser.
const FILE_MAX: u64 = 1 << 30;
/// How many documents can be open at once, and how long an unused one waits.
const OPEN_MAX: usize = 6;
const IDLE: Duration = Duration::from_secs(180);
/// The longest drawing of one picture. The heaviest sheets of buildings take about two seconds.
const PATIENCE: Duration = Duration::from_secs(60);
/// Points of one picture, also in one direction.
const PIXELS: u32 = 24_000_000;
const SIDE: u32 = 16_384;

// ---- the server's side ----

type Answer = std::result::Result<Vec<u8>, String>;

/// A document open in its own process.
struct Reader {
    child: Mutex<Child>,
    orders: Mutex<ChildStdin>,
    waiting: Mutex<Option<HashMap<u32, mpsc::Sender<Answer>>>>,
    next: AtomicU32,
    used: Mutex<Instant>,
    about: OnceLock<Value>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        let mut c = self.child.lock().unwrap();
        let _ = c.kill();
        let _ = c.wait();
    }
}

type Slot = Arc<Mutex<Option<Arc<Reader>>>>;

#[derive(Default)]
pub(super) struct Sheets(Arc<Mutex<HashMap<blake3::Hash, Slot>>>);

/// The program of the server. In tests the server runs inside another program, which lies in some folder below the real one.
fn program() -> Result<std::path::PathBuf> {
    let me = std::env::current_exe()?;
    if me.file_stem().is_some_and(|n| n == "broc-server") {
        return Ok(me);
    }
    let name = format!("broc-server{}", std::env::consts::EXE_SUFFIX);
    Ok(me.ancestors().skip(1).take(6).map(|d| d.join(&name)).find(|p| p.is_file()).unwrap_or(me))
}

/// Whoever asked gets only the code of the refusal, and turns to the browser.
fn stopped() -> anyhow::Error {
    anyhow::Error::msg("the drawing stopped")
}

impl Reader {
    fn open(sh: &Arc<Shared>, c: Content) -> Result<Arc<Reader>> {
        let mut cmd = Command::new(program()?);
        cmd.arg(ARG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_4000); // no window, lower priority
        let mut child = cmd.spawn()?;
        let (mut orders, mut answers) = (child.stdin.take().unwrap(), std::io::BufReader::new(child.stdout.take().unwrap()));
        let r = Arc::new(Reader { child: Mutex::new(child), waiting: Mutex::new(Some(HashMap::new())), next: AtomicU32::new(1), used: Mutex::new(Instant::now()), about: OnceLock::new(), orders: {
            orders.write_all(&c.size.to_le_bytes())?;
            // A broken pipe means that the process gave up; the reason comes in its answer, if it managed to send one.
            let _ = std::io::copy(&mut Blocks::new(sh.clone(), c.chunks), &mut orders);
            Mutex::new(orders)
        } });
        let (tell, about) = mpsc::channel();
        r.waiting.lock().unwrap().as_mut().unwrap().insert(0, tell);
        let weak = Arc::downgrade(&r);
        std::thread::spawn(move || {
            let mut next = || -> std::io::Result<(u32, Answer)> {
                let mut h = [0; 9];
                answers.read_exact(&mut h)?;
                let mut b = vec![0; u32::from_le_bytes(h[5..].try_into().unwrap()) as usize];
                answers.read_exact(&mut b)?;
                Ok((u32::from_le_bytes(h[..4].try_into().unwrap()), if h[4] == 1 { Ok(b) } else { Err(String::from_utf8_lossy(&b).into_owned()) }))
            };
            while let Ok((id, a)) = next() {
                let Some(r) = weak.upgrade() else { return };
                let to = r.waiting.lock().unwrap().as_mut().and_then(|w| w.remove(&id));
                if let Some(to) = to {
                    let _ = to.send(a);
                }
            }
            // The process is gone: everybody waiting learns it at once.
            if let Some(r) = weak.upgrade() {
                r.waiting.lock().unwrap().take();
            }
        });
        let about = about.recv_timeout(PATIENCE).map_err(|_| anyhow::Error::msg("the document could not be read"))?.map_err(anyhow::Error::msg)?;
        let _ = r.about.set(serde_json::from_slice(&about)?);
        Ok(r)
    }

    fn alive(&self) -> bool {
        self.waiting.lock().unwrap().is_some()
    }

    fn ask(&self, what: What) -> Result<Vec<u8>> {
        *self.used.lock().unwrap() = Instant::now();
        let id = self.next.fetch_add(1, Relaxed);
        let (tell, answer) = mpsc::channel();
        self.waiting.lock().unwrap().as_mut().ok_or_else(stopped)?.insert(id, tell);
        let mut line = serde_json::to_vec(&Job { id, what })?;
        line.push(b'\n');
        self.orders.lock().unwrap().write_all(&line)?;
        let a = answer.recv_timeout(PATIENCE);
        if let Err(mpsc::RecvTimeoutError::Timeout) = a {
            // Something turns in circles. The next request starts the process again.
            let _ = self.child.lock().unwrap().kill();
        }
        *self.used.lock().unwrap() = Instant::now();
        a.map_err(|_| stopped())?.map_err(anyhow::Error::msg)
    }
}

impl Sheets {
    fn get(&self, sh: &Arc<Shared>, c: Content) -> Res<Arc<Reader>> {
        let mut h = blake3::Hasher::new();
        c.chunks.iter().for_each(|x| { h.update(&x.hash); });
        let key = h.finalize();
        let slot = {
            let mut all = self.0.lock().unwrap();
            if !all.contains_key(&key) && all.len() >= OPEN_MAX {
                // The one unused the longest makes room, unless somebody is just looking at all of them.
                let old = all.iter().filter_map(|(k, s)| Some((*k, *s.try_lock().ok()?.as_ref()?.used.lock().unwrap()))).min_by_key(|x| x.1);
                match old.filter(|x| x.1.elapsed() > Duration::from_secs(5)) {
                    Some((k, _)) => all.remove(&k),
                    None => return refuse(422, "too many documents are open at once"),
                };
            }
            if all.is_empty() {
                self.watch();
            }
            all.entry(key).or_default().clone()
        };
        let mut s = slot.lock().unwrap();
        if let Some(r) = s.as_ref().filter(|r| r.alive()) {
            return Ok(r.clone());
        }
        match Reader::open(sh, c) {
            Ok(r) => Ok(s.insert(r).clone()),
            Err(e) => {
                *s = None;
                drop(s);
                self.0.lock().unwrap().remove(&key);
                refuse(422, &format!("{e:#}"))
            }
        }
    }

    /// Closes unused documents, and ends when none is left.
    fn watch(&self) {
        let all = Arc::downgrade(&self.0);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            let Some(all) = all.upgrade() else { return };
            let mut all = all.lock().unwrap();
            // A slot that is locked is just being opened.
            all.retain(|_, s| s.try_lock().map_or(true, |s| s.as_ref().is_some_and(|r| r.alive() && r.used.lock().unwrap().elapsed() < IDLE)));
            if all.is_empty() {
                return;
            }
        });
    }
}

impl Panel {
    fn sheets_of(&self, s: &Scope, rel: &str) -> Res<(u64, Arc<Reader>)> {
        let p = s.need(&self.sh, rel, may::VIEW)?;
        let Some((rev, c)) = s.space.meta.entry(&p)?.filter(|e| e.1.kind == Kind::File) else { return refuse(404, "there is no such file") };
        if c.size > FILE_MAX {
            return refuse(422, "this file is too large to be opened here");
        }
        self.hold(std::iter::once(&c))?;
        Ok((rev, self.sheets.get(&self.sh, c)?))
    }

    /// The sizes of pages of a PDF.
    pub(super) fn sheets(&self, s: &Scope, rel: &str) -> Reply {
        let (rev, r) = self.sheets_of(s, rel)?;
        Ok(json!({ "rev": rev, "pages": r.about.get() }))
    }

    /// The text and links of a page, or the nearest page with the searched words.
    pub(super) fn sheet_text(&self, s: &Scope, rel: &str, page: usize, find: Option<(String, bool)>) -> Reply {
        let what = match find {
            Some((words, back)) => What::Find { from: page.min(u32::MAX as usize), words, back },
            None => What::Text { page },
        };
        let (_, r) = self.sheets_of(s, rel)?;
        let Ok(b) = r.ask(what) else { return refuse(422, "this page could not be drawn") };
        Ok(serde_json::from_slice(&b)?)
    }

    /// A part of a page as a picture.
    pub(super) fn sheet(&self, s: &Scope, rel: &str, page: usize, part: Part) -> Res<File> {
        if part.w == 0 || part.h == 0 || part.w > SIDE || part.h > SIDE || part.w * part.h > PIXELS || ![part.scale, part.x, part.y].iter().all(|n| n.is_finite()) || part.scale <= 0. {
            return refuse(400, "this page could not be drawn");
        }
        let (_, r) = self.sheets_of(s, rel)?;
        let Ok(b) = r.ask(What::Draw { page, part }) else { return refuse(422, "this page could not be drawn") };
        let mut head = common();
        head.push(header("Content-Type", "image/png"));
        Ok(File { head, size: b.len() as u64, body: Box::new(std::io::Cursor::new(b)) })
    }
}

// ---- the side of the drawing process ----

#[derive(Serialize, Deserialize)]
struct Job {
    id: u32,
    what: What,
}

/// A window of `w` × `h` points, whose corner is at `x`, `y` of the page enlarged `scale` times.
#[derive(Serialize, Deserialize, Clone, Copy)]
pub(super) struct Part {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    pub w: u32,
    pub h: u32,
}

#[derive(Serialize, Deserialize)]
enum What {
    Draw { page: usize, part: Part },
    Text { page: usize },
    Find { from: usize, words: String, back: bool },
}

impl What {
    fn page(&self) -> Option<usize> {
        match self {
            What::Draw { page, .. } | What::Text { page } => Some(*page),
            What::Find { .. } => None,
        }
    }
}

/// Counts large pieces of memory and refuses above the limit, which ends the process. In the server itself there is no limit.
pub struct Fence;
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static TAKEN: AtomicUsize = AtomicUsize::new(0);
const LARGE: usize = 64 << 10;

impl Fence {
    fn take(n: usize) -> bool {
        n < LARGE || TAKEN.fetch_add(n, Relaxed).saturating_add(n) <= LIMIT.load(Relaxed) || {
            TAKEN.fetch_sub(n, Relaxed);
            false
        }
    }

    fn give(n: usize) {
        if n >= LARGE {
            TAKEN.fetch_sub(n, Relaxed);
        }
    }
}

// SAFETY: everything is passed on to the allocator of the system with the same arguments; a refusal is a null pointer, which
// the contract of these functions allows.
unsafe impl GlobalAlloc for Fence {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if !Fence::take(l.size()) {
            return std::ptr::null_mut();
        }
        let p = System.alloc(l);
        if p.is_null() {
            Fence::give(l.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if !Fence::take(l.size()) {
            return std::ptr::null_mut();
        }
        let p = System.alloc_zeroed(l);
        if p.is_null() {
            Fence::give(l.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        Fence::give(l.size());
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if !Fence::take(n) {
            return std::ptr::null_mut();
        }
        let q = System.realloc(p, l, n);
        Fence::give(if q.is_null() { n } else { l.size() });
        q
    }
}

fn answer(id: u32, a: Answer) {
    let (ok, b) = match a {
        Ok(b) => (1, b),
        Err(e) => (0, e.into_bytes()),
    };
    let mut h = id.to_le_bytes().to_vec();
    h.push(ok);
    h.extend((b.len() as u32).to_le_bytes());
    let mut out = std::io::stdout().lock();
    if out.write_all(&h).and_then(|_| out.write_all(&b)).and_then(|_| out.flush()).is_err() {
        std::process::exit(0); // the server is gone
    }
}

/// The whole life of the drawing process: it gets the document, then orders, one in a line.
pub fn work() -> ! {
    let mut input = std::io::stdin().lock();
    let mut n = [0; 8];
    if input.read_exact(&mut n).is_err() {
        std::process::exit(0);
    }
    let n = (u64::from_le_bytes(n) as usize).min(FILE_MAX as usize);
    LIMIT.store(n * 2 + (2 << 30), Relaxed);
    let mut data = vec![0; n];
    if input.read_exact(&mut data).is_err() {
        std::process::exit(0);
    }
    let data = PdfData::from(data);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(2, 8);
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(16 << 20).build_global();
    let opened = quiet(|| match Pdf::new(data.clone()) {
        Ok(pdf) => Ok(pdf.pages().iter().map(|p| p.render_dimensions()).collect::<Vec<_>>()),
        Err(LoadPdfError::Decryption(_)) => Err("the document has a password".into()),
        Err(_) => Err("the document is damaged".into()),
    });
    let pages = match opened.and_then(|p| if p.is_empty() { Err("the document has no pages".into()) } else { Ok(p) }) {
        Ok(p) => p,
        Err(e) => {
            answer(0, Err(e));
            std::process::exit(0);
        }
    };
    let words: Vec<OnceLock<String>> = pages.iter().map(|_| OnceLock::new()).collect();
    let (jobs, ready) = (Mutex::new(Vec::<Job>::new()), Condvar::new());
    answer(0, Ok(serde_json::to_vec(&pages).unwrap()));
    std::thread::scope(|s| {
        for _ in 0..threads {
            let (data, jobs, ready, words) = (&data, &jobs, &ready, &words);
            let run = move || draw_all(data, jobs, ready, words);
            std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(s, run).unwrap();
        }
        for line in input.lines() {
            let Ok(Ok(job)) = line.map(|l| serde_json::from_str::<Job>(&l)) else { break };
            jobs.lock().unwrap().push(job);
            ready.notify_all();
        }
        std::process::exit(0);
    })
}

/// A mistake in the reading of one page is the answer to one order, not the end of the process.
fn quiet<T>(f: impl FnOnce() -> std::result::Result<T, String>) -> std::result::Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err("the page could not be read".into()))
}

/// Draws one order after another. A thread stays with its page, because the fonts and pictures of the page are already read
/// there; going to another page it forgets everything, so memory does not grow with the number of pages seen.
fn draw_all(data: &PdfData, jobs: &Mutex<Vec<Job>>, ready: &Condvar, words: &[OnceLock<String>]) {
    let next = |mine: Option<usize>| {
        let mut q = jobs.lock().unwrap();
        loop {
            if !q.is_empty() {
                let i = q.iter().position(|j| mine.is_some() && j.what.page() == mine).unwrap_or(0);
                return q.remove(i);
            }
            q = ready.wait(q).unwrap();
        }
    };
    let mut job = next(None);
    loop {
        let Ok(pdf) = Pdf::new(data.clone()) else { return };
        let (cache, page) = (RenderCache::new(), job.what.page());
        loop {
            answer(job.id, quiet(|| match &job.what {
                What::Find { from, words: w, back } => Ok(serde_json::to_vec(&find(data, words, *from, w, *back)).unwrap()),
                What::Draw { page, part } => draw(pdf.pages().get(*page).ok_or("there is no such page")?, &cache, part),
                What::Text { page } => Ok(read(&pdf, *page).ok_or("there is no such page")?.to_string().into_bytes()),
            }));
            job = next(page);
            if job.what.page() != page {
                break;
            }
        }
    }
}

fn draw<'a>(page: &'a Page<'a>, cache: &RenderCache<'a>, p: &Part) -> Answer {
    let (w, h) = (p.w as u16, p.h as u16);
    let mut c = RenderContext::new(w, h);
    let at = Affine::translate((-p.x, -p.y)) * Affine::scale(p.scale) * Affine::new(page.initial_transform(true).as_coeffs());
    render_into(page, cache, &InterpreterSettings::default(), &RenderSettings::default(), &mut c, at);
    c.flush();
    let mut m = Pixmap::new(w, h);
    c.render_with(&mut m, &mut Resources::default(), RasterizerSettings { target_init: TargetInit::Clear(WHITE), ..Default::default() });
    // The paper is white, so nothing is left transparent.
    let rgb: Vec<u8> = m.data_as_u8_slice().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, p.w, p.h);
    e.set_color(png::ColorType::Rgb);
    e.set_compression(png::Compression::Fast);
    e.write_header().and_then(|mut w| w.write_image_data(&rgb)).map_err(|e| e.to_string())?;
    Ok(out)
}

// ---- text and links ----

/// A piece of text in one line: where its base line begins, which way it goes, how long and how high it is.
#[derive(Serialize)]
struct Run {
    t: String,
    x: f32,
    y: f32,
    /// The angle in radians, clockwise.
    a: f32,
    w: f32,
    h: f32,
}

/// Instead of drawing it writes down the text.
#[derive(Default)]
struct Writer {
    runs: Vec<Run>,
    /// Where the next letter would stand if the line went on.
    pen: Point,
}

impl<'a> Device<'a> for Writer {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_clip_rect(&mut self, _: &Rect) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<hayro::hayro_interpret::SoftMask<'a>>, _: hayro::hayro_interpret::BlendMode, _: bool, _: bool) {}
    fn draw_rect(&mut self, _: &Rect, _: DrawProps<'a>, _: &DrawMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        // Letters that are filled and outlined come twice.
        if matches!(mode, DrawMode::Stroke(_)) && run.glyphs().last().is_some_and(|g| self.end(g, &props).1.distance(self.pen) < 0.01) {
            return;
        }
        for g in run.glyphs() {
            let Some(t) = g.as_unicode() else { continue };
            let t = match t {
                BfString::Char(c) => c.to_string(),
                BfString::String(s) => s,
            };
            let (from, to, h) = self.end(g, &props);
            if t.chars().all(char::is_control) || !from.is_finite() || !to.is_finite() || h < 0.01 || !h.is_finite() {
                continue;
            }
            let way = to - from;
            let a = if way.hypot() < 1e-6 { self.runs.last().map_or(0., |r| r.a) } else { way.atan2() as f32 };
            let gap = from - self.pen;
            let (sin, cos) = (a as f64).sin_cos();
            let (along, across) = (gap.x * cos + gap.y * sin, gap.y * cos - gap.x * sin);
            match self.runs.last_mut().filter(|r| (r.a - a).abs() < 0.02 && (r.h as f64 / h - 1.).abs() < 0.1 && across.abs() < h * 0.2 && along > -h * 0.3 && along < h * 0.9 && r.t.len() < 4000) {
                Some(r) => {
                    if along > h * 0.15 && !r.t.ends_with(' ') && t != " " {
                        r.t.push(' ');
                    }
                    r.t += &t;
                    r.w = (to - Point::new(r.x as f64, r.y as f64)).hypot() as f32;
                }
                None => self.runs.push(Run { t, x: from.x as f32, y: from.y as f32, a, w: way.hypot() as f32, h: h as f32 }),
            }
            self.pen = to;
        }
    }
}

impl Writer {
    /// Where a letter begins and ends on the page, and how high it is.
    fn end(&self, g: &hayro::hayro_interpret::font::PositionedGlyph<'_>, props: &DrawProps<'_>) -> (Point, Point, f64) {
        let t = props.transform * g.transform();
        let w = match &**g {
            Glyph::Outline(o) => o.advance_width(),
            Glyph::Type3(o) => o.advance_width(),
        };
        let from = t * Point::ZERO;
        (from, t * Point::new(w.unwrap_or(500.) as f64, 0.), (t * Point::new(0., 1000.) - from).hypot())
    }
}

fn runs(page: &Page<'_>) -> Vec<Run> {
    let mut w = Writer::default();
    let (a, b) = page.render_dimensions();
    let mut c = Context::new(Affine::new(page.initial_transform(true).as_coeffs()), Rect::new(0., 0., a as f64, b as f64), &InterpreterCache::new(), page.xref(), InterpreterSettings::default());
    interpret_page(page, &mut c, &mut w);
    w.runs.retain(|r| !r.t.trim().is_empty());
    w.runs
}

fn read(pdf: &Pdf, n: usize) -> Option<Value> {
    let page = pdf.pages().get(n)?;
    Some(json!({ "text": runs(page), "links": links(pdf, page) }))
}

/// Small letters and single spaces, so that what is searched does not depend on how a line was broken.
fn plain(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The nearest page with these words, starting from `from`.
fn find(data: &PdfData, words: &[OnceLock<String>], from: usize, what: &str, back: bool) -> Option<usize> {
    use rayon::prelude::*;
    let (n, what) = (words.len(), plain(what));
    (0..n).into_par_iter().map(|i| (from + if back { n - i } else { i }) % n).find_first(|&p| {
        words[p].get_or_init(|| {
            let text = quiet(|| {
                let pdf = Pdf::new(data.clone()).map_err(|_| String::new())?;
                let all: Vec<String> = pdf.pages().get(p).map_or(vec![], runs).into_iter().map(|r| r.t).collect();
                Ok(plain(&all.join(" ")))
            });
            text.unwrap_or_default()
        }).contains(&what)
    })
}

/// Links of a page: to an address, or to another page of the document.
fn links(pdf: &Pdf, page: &Page<'_>) -> Vec<Value> {
    let Some(all) = page.raw().get::<Array>("Annots") else { return vec![] };
    let at = Affine::new(page.initial_transform(true).as_coeffs());
    all.iter::<Dict>().take(20_000).filter_map(|a| {
        if a.get::<Name>("Subtype")?.as_str() != "Link" {
            return None;
        }
        let r: Vec<f64> = a.get::<Array>("Rect")?.iter::<f64>().collect();
        let [x0, y0, x1, y1] = r[..] else { return None };
        let r = at.transform_rect_bbox(Rect::new(x0, y0, x1, y1).abs());
        let action = a.get::<Dict>("A");
        let to = match &action {
            Some(d) if d.get::<Name>("S")?.as_str() == "URI" => json!({ "url": String::from_utf8_lossy(d.get::<Text>("URI")?.as_bytes()) }),
            Some(d) if d.get::<Name>("S")?.as_str() == "GoTo" => json!({ "page": target(pdf, d.get("D")?)? }),
            Some(_) => return None, // it opens programs or other files, and nothing like that happens here
            None => json!({ "page": target(pdf, a.get("Dest")?)? }),
        };
        Some(json!({ "at": [r.x0, r.y0, r.width(), r.height()], "to": to }))
    }).collect()
}

/// The page to which a link leads; a place can also be given by a name kept in the document.
fn target(pdf: &Pdf, to: Object<'_>) -> Option<usize> {
    let root: Dict = pdf.xref().get(pdf.xref().root_id())?;
    let to = match to {
        Object::Name(n) => root.get::<Dict>("Dests")?.get::<Object>(n.as_str())?,
        Object::String(s) => named(&root.get::<Dict>("Names")?.get::<Dict>("Dests")?, s.as_bytes(), &mut 10_000)?,
        x => x,
    };
    let to = match to {
        Object::Dict(d) => d.get::<Array>("D")?,
        Object::Array(a) => a,
        _ => return None,
    };
    let first = to.raw_iter().next()?;
    match first.as_obj_ref() {
        Some(ObjRef { obj_number, gen_number }) => pdf.pages().iter().position(|p| p.raw().obj_id().is_some_and(|i| i.obj_number == obj_number && i.gen_number == gen_number)),
        None => to.iter::<u32>().next().map(|n| n as usize).filter(|n| *n < pdf.pages().len()),
    }
}

/// Looks for a name in a tree of names. `left` ends trees that lead in circles.
fn named<'a>(d: &Dict<'a>, name: &[u8], left: &mut u32) -> Option<Object<'a>> {
    *left = left.checked_sub(1)?;
    if let Some(l) = d.get::<Array>("Limits") {
        let l: Vec<Text> = l.iter().collect();
        if l.len() == 2 && (name < l[0].as_bytes() || name > l[1].as_bytes()) {
            return None;
        }
    }
    if let Some(n) = d.get::<Array>("Names") {
        let all: Vec<Object> = n.iter().collect();
        return all.chunks_exact(2).find(|x| matches!(&x[0], Object::String(s) if s.as_bytes() == name)).map(|x| x[1].clone());
    }
    d.get::<Array>("Kids")?.iter::<Dict>().find_map(|k| named(&k, name, left))
}
