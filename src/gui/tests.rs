//! The windows with a real server behind them, driven like a person would do it: by what is written on them. With the
//! variable BROCCOLINO_PICTURES set to a folder, their pictures are saved there.
use super::service::{Mood, Row};
use super::*;
use crate::client::update::{check, Host, News};
use crate::client::{init, login, Client, Config};
use crate::i18n::Lang;
use crate::server::{Keep, Server};
use crate::util::to_hex;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, TestRenderer};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Mutex;

/// The language belongs to the whole program, so tests that depend on it take turns.
pub static LANGUAGE: Mutex<()> = Mutex::new(());

/// The test harness adds an empty edge around each window.
const EDGE: f32 = 8.0;

const PASS: &str = "a test password";

struct World {
    dir: tempfile::TempDir,
    root: PathBuf,
    server: String,
}

/// A request to the panel; gives the answer and the cookie.
fn ask(web: std::net::SocketAddr, cookie: &str, path: &str, body: Value) -> (Value, String) {
    let mut s = std::net::TcpStream::connect(web).unwrap();
    let body = body.to_string();
    write!(s, "POST {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nX-Broccolino: 1\r\nCookie: {cookie}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut b = String::new();
    s.read_to_string(&mut b).unwrap();
    let (head, body) = b.split_once("\r\n\r\n").unwrap();
    assert!(head.contains(" 200 "), "{path}: {b}");
    let cookie = head.split("Set-Cookie: ").nth(1).map_or(cookie, |c| c.split(';').next().unwrap());
    (serde_json::from_str(body).unwrap(), cookie.into())
}

impl World {
    /// Ada has a connected folder; Eve has an account.
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let s = Server::bind(&dir.path().join("server"), "127.0.0.1:0", Keep::default()).unwrap();
        let (server, key, web) = (s.addr().to_string(), s.key(), s.web("127.0.0.1:0").unwrap());
        std::thread::spawn(move || s.run());
        let (_, ada) = ask(web, "", "/api/setup", json!({ "key": to_hex(&key), "email": "ada@example.com", "name": "Ada", "password": PASS }));
        for (mail, name) in [("eve@example.com", "Eve Moss"), ("evan@example.com", "Evan Reed")] {
            let (code, _) = ask(web, &ada, "/api/admin/add_user", json!({ "email": mail, "name": name, "quota": null }));
            ask(web, "", "/api/use_code", json!({ "code": code["code"], "password": PASS }));
        }
        let root = dir.path().join("Broccolino");
        for d in ["Photos/Lake", "Work"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for (f, n) in [("Photos/Lake/morning.jpg", 2_400_000usize), ("Photos/Lake/boat.jpg", 1_900_000), ("Work/report.docx", 48_000), ("Work/budget.xlsx", 21_500), ("notes.txt", 900)] {
            std::fs::write(root.join(f), crate::util::random::<16>().repeat(n / 16)).unwrap();
        }
        let key = login(&server, "ada@example.com", PASS, "laptop").unwrap();
        init(&root, &Config { server: server.clone(), remote: "/".into(), device: "laptop".into(), key }).unwrap();
        let w = World { dir, root, server };
        w.sync();
        std::fs::write(w.root.join("notes.txt"), "the second version").unwrap();
        std::fs::remove_file(w.root.join("Photos/Lake/boat.jpg")).unwrap();
        w.sync();
        w
    }

    fn sync(&self) {
        Client::open(&self.root).unwrap().sync().unwrap();
    }
}

#[derive(Default, Clone)]
struct Paint(Arc<Mutex<raster::Textures>>);

impl TestRenderer for Paint {
    fn handle_delta(&mut self, d: &mut egui::TexturesDelta) {
        self.0.lock().unwrap().load(d);
        self.0.lock().unwrap().free(d);
    }
}

struct Shown_ {
    h: Harness<'static, Box<dyn View>>,
    paint: Paint,
    height: Arc<Mutex<f32>>,
}

impl Shown_ {
    fn new(view: impl View + 'static) -> Shown_ {
        let (paint, height) = (Paint::default(), Arc::new(Mutex::new(0.0)));
        let (size, h2, mut ready) = (view.size(), height.clone(), false);
        let h = Harness::builder().with_size([size.width + 2.0 * EDGE, size.height.unwrap_or(400.0) + 2.0 * EDGE]).with_pixels_per_point(1.5).renderer(paint.clone()).build_ui_state(
            move |ui, v: &mut Box<dyn View>| {
                if !std::mem::replace(&mut ready, true) {
                    theme::apply(ui.ctx());
                    ui.ctx().request_repaint();
                    return; // the font works from the next frame
                }
                *h2.lock().unwrap() = frame(v.as_mut(), ui);
            },
            Box::new(view) as Box<dyn View>,
        );
        Shown_ { h, paint, height }
    }

    /// Goes on until the text is on the screen.
    fn wait(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.h.query_all_by_label_contains(text).next().is_none() {
            assert!(Instant::now() < end, "there is no {text:?} in {:#?}", self.h.root());
            self.h.step();
            std::thread::sleep(Duration::from_millis(5));
        }
        self.fit();
    }

    /// Makes the window as high as its content, like the program does.
    fn fit(&mut self) {
        for _ in 0..3 {
            if self.h.state().size().height.is_none() {
                let size = egui::vec2(self.h.state().size().width, self.height.lock().unwrap().ceil()) + egui::Vec2::splat(2.0 * EDGE);
                self.h.set_size(size);
            }
            self.h.run_steps(2);
        }
    }

    fn click(&mut self, text: &str) {
        self.wait(text);
        let all: Vec<_> = self.h.query_all_by_label(text).filter(|n| clickable(n)).collect();
        match all.first() {
            Some(n) => n.click(),
            None => self.h.query_all_by_label_contains(text).find(|n| clickable(n)).unwrap_or_else(|| panic!("{text:?} cannot be clicked")).click(),
        }
        self.h.run_steps(3);
    }

    fn type_in(&mut self, nth: usize, text: &str) {
        let n = self.h.query_all_by_role(egui::accesskit::Role::TextInput).chain(self.h.query_all_by_role(egui::accesskit::Role::PasswordInput)).nth(nth).expect("no such field");
        n.focus();
        n.type_text(text);
        self.h.run_steps(3);
    }

    /// Long texts of some languages must not push the buttons onto each other or out of the window.
    fn check_buttons(&self, name: &str) {
        let all: Vec<_> = self.h.query_all_by_role(egui::accesskit::Role::Button).chain(self.h.query_all_by_role(egui::accesskit::Role::ComboBox)).map(|n| (n.accesskit_node().label().unwrap_or_default(), n.rect())).collect();
        let width = self.h.ctx.content_rect().right() - EDGE;
        for (i, (text, r)) in all.iter().enumerate() {
            assert!(r.left() >= EDGE - 1.0 && r.right() <= width + 1.0, "{name}, {}: {text:?} does not fit", Lang::own().code());
            for (other, o) in &all[..i] {
                assert!(!r.shrink(1.0).intersects(o.shrink(1.0)), "{name}, {}: {text:?} covers {other:?}", Lang::own().code());
            }
        }
    }

    fn picture(&mut self, name: &str) {
        self.check_buttons(name);
        let Ok(to) = std::env::var("BROCCOLINO_PICTURES") else { return };
        self.fit();
        let (size, scale) = (self.h.ctx.content_rect().size(), 1.5);
        let (w, h) = ((size.x * scale) as usize, (size.y * scale) as usize);
        let all = self.h.ctx.tessellate(self.h.output().shapes.clone(), scale);
        let mut px = vec![0u32; w * h];
        raster::draw(&mut px, w, h, scale, theme::bg(), &all, &self.paint.0.lock().unwrap());
        let cut = (EDGE * scale) as usize;
        let file = std::fs::File::create(PathBuf::from(to).join(format!("{name}-{}.png", Lang::own().code()))).unwrap();
        let mut e = png::Encoder::new(file, (w - 2 * cut) as u32, (h - 2 * cut) as u32);
        e.set_color(png::ColorType::Rgb);
        let rows = px.chunks(w).skip(cut).take(h - 2 * cut);
        let rgb: Vec<u8> = rows.flat_map(|r| &r[cut..w - cut]).flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        e.write_header().unwrap().write_image_data(&rgb).unwrap();
    }
}

/// The longest piece of a translated text without its gaps, which some languages have at the very start.
fn part(text: &str) -> String {
    crate::i18n::tr(text).split("{}").max_by_key(|p| p.len()).unwrap().to_string()
}

fn in_all_languages(test: impl Fn()) {
    let _turn = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    for l in Lang::all() {
        l.make_own();
        test();
    }
}

/// Gives every language a world of its own. Making one takes longer than the test, so a few are made at a time.
fn in_all_worlds(test: impl Fn(World)) {
    let (ready, worlds) = std::sync::mpsc::sync_channel(1);
    let left = Arc::new(Mutex::new(Lang::all().count()));
    for _ in 0..4 {
        let (ready, left) = (ready.clone(), left.clone());
        std::thread::spawn(move || loop {
            let more = {
                let mut n = left.lock().unwrap();
                let more = *n > 0;
                *n -= more as usize;
                more
            };
            if !more || ready.send(World::new()).is_err() {
                return;
            }
        });
    }
    drop(ready);
    in_all_languages(|| test(worlds.recv().unwrap()));
}

#[test]
fn sharing() {
    use crate::i18n::tr;
    in_all_worlds(|w| {
        let mut s = Shown_::new(Share::new(vec![w.root.join("Photos")]));
        s.wait(&tr("With whom?"));
        s.type_in(0, "eve");
        s.wait("Eve Moss");
        s.click(&tr("Can edit"));
        s.picture("share-person");
        s.click(&tr("Share"));
        s.wait(&crate::i18n::fill("Shared with: {}.", &["Eve Moss"]));
        s.click(&tr("Public link"));
        s.click(&tr("Copy link"));
        s.wait(&tr("Link copied."));
        s.picture("share-link");
        // Both are on the list now, and access can be taken back.
        s.click("Eve Moss");
        s.click(&tr("Take access away"));
        s.wait(&crate::i18n::fill("{} no longer has access.", &["Eve Moss"]));
        assert!(s.h.query_all_by_label_contains("Eve Moss,").next().is_none());
    });
}

#[test]
fn restoring_a_version() {
    use crate::i18n::tr;
    in_all_worlds(|w| {
        let mut s = Shown_::new(Versions::new(w.root.join("notes.txt")));
        s.wait("laptop");
        s.picture("versions");
        s.click(&tr("Restore"));
        s.wait(&part("The version from {} was restored. It will reach all devices."));
        w.sync();
        assert_eq!(std::fs::metadata(w.root.join("notes.txt")).unwrap().len(), 896);
        // A file from outside is refused in the language of the user.
        let mut s = Shown_::new(Versions::new(w.dir.path().join("else.txt")));
        s.wait(&part("{} is not in a folder connected with a server"));
    });
}

#[test]
fn pages() {
    use crate::i18n::tr;
    in_all_worlds(|w| {
        let mut s = Shown_::new(Page::new(What::Recent, w.root.clone()));
        s.wait("Work/report.docx");
        s.click("notes.txt");
        s.picture("recent");
        let mut s = Shown_::new(Page::new(What::Trash, w.root.clone()));
        s.click("Photos/Lake/boat.jpg");
        s.picture("trash");
        s.click(&tr("Restore"));
        s.wait(&part("Restored: {}. They will reach all devices."));
        w.sync();
        assert!(w.root.join("Photos/Lake/boat.jpg").exists());
        std::fs::remove_file(w.root.join("Work/budget.xlsx")).unwrap();
        w.sync();
        let mut s = Shown_::new(Page::new(What::Trash, w.root.clone()));
        s.wait("Work/budget.xlsx");
        s.click(&tr("Empty trash"));
        s.wait(&tr("Cancel"));
        s.picture("trash-question");
        s.h.key_press(egui::Key::Escape);
        s.h.run_steps(3);
        assert!(s.h.query_by_label(&tr("Cancel")).is_none());
        s.wait("Work/budget.xlsx");
        s.click(&tr("Empty trash"));
        s.wait(&tr("Cancel"));
        // The button in the question is the last one with this text.
        s.h.query_all_by_label(&tr("Empty trash")).last().unwrap().click();
        s.wait(&tr("The trash is empty."));
        let mut s = Shown_::new(Page::new(What::Shares, w.root.clone()));
        s.wait(&tr("Public links"));
        s.picture("shares");
    });
}

#[test]
fn connecting() {
    use crate::i18n::tr;
    in_all_worlds(|w| {
        let mut s = Shown_::new(Setup::new(None));
        s.wait(&tr("Server address"));
        s.picture("setup");
        s.click(&tr("Connect"));
        s.wait(&tr("Fill in all the fields; the folder needs its full path."));
        let linked = setup::Linked { root: w.root.clone(), server: w.server.clone(), email: "ada@example.com".into(), device: "laptop".into() };
        let mut s = Shown_::new(Setup::new(Some(linked)));
        s.wait(&tr("Disconnect"));
        s.picture("setup-connected");
        s.click(&tr("Disconnect"));
        s.wait(&tr("The files on the server will not change."));
        s.picture("setup-question");
        s.click(&tr("Cancel"));
        assert!(w.root.join(".broccolino").exists());
        let mut s = Shown_::new(Notice(tr("the windows cannot be shown")));
        s.wait(&tr("Close"));
        s.picture("notice");
    });
}

/// A PNG file 128 × 128, with a sign when `sign`, otherwise like a photograph.
fn drawing(sign: bool) -> Vec<u8> {
    let px: Vec<u8> = (0..128 * 128).flat_map(|i| {
        let (x, y) = ((i % 128) as f32 - 63.5, (i / 128) as f32 - 63.5);
        if sign {
            [47, 111, 222, if x.hypot(y) < 62.0 && (x + y).abs() > 14.0 { 255 } else { 0 }]
        } else {
            [(120.0 + y) as u8, 90, (120.0 - x) as u8, 255]
        }
    }).collect();
    let mut file = Vec::new();
    let mut e = png::Encoder::new(&mut file, 128, 128);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&px).unwrap();
    file
}

/// The program takes the colours, the name and the icon of a company from the server, and the photograph of the user.
#[test]
fn another_look() {
    use crate::i18n::tr;
    let _turn = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    Lang::ENGLISH.make_own();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("server");
    let s = Server::bind(&data, "127.0.0.1:0", Keep::default()).unwrap();
    let (server, key, web) = (s.addr().to_string(), s.key(), s.web("127.0.0.1:0").unwrap());
    std::thread::spawn(move || s.run());
    let (_, ada) = ask(web, "", "/api/setup", json!({ "key": to_hex(&key), "email": "ada@example.com", "name": "Ada", "password": PASS }));
    let root = dir.path().join("files");
    std::fs::create_dir_all(&root).unwrap();
    init(&root, &Config { server: server.clone(), remote: "/".into(), device: "a".into(), key: login(&server, "ada@example.com", PASS, "a").unwrap() }).unwrap();
    let mut r = crate::client::remote::Remote::open(&root).unwrap();
    let base = |b: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b);

    let first = r.account().unwrap().avatar;
    look::ask(&mut r, &first);
    assert!(service::summary().1.starts_with("Broccolino: ") && !root.join(".broccolino/look.bin").exists());
    assert_eq!(*look::avatar(&first), crate::broccoli::avatar(&first));

    ask(web, &ada, "/api/avatar", json!({ "picture": base(&drawing(false)) }));
    ask(web, &ada, "/api/admin/brand", json!({ "name": "Blue Lake", "main": "#2f6fde", "tint": "#5b6b84", "icon": base(&drawing(true)) }));
    let a = r.account().unwrap();
    look::ask(&mut r, &a.avatar);
    let branded = || service::summary().1.starts_with("Blue Lake: ") && service::picture(32, None)[32 * 4 * 8 + 10 * 4..][..4] == [47, 111, 222, 255];
    assert!(branded());
    assert_eq!(look::avatar(&a.avatar).side, 128);
    assert_eq!(Host::ask(&root).unwrap(), Host { version: crate::VERSION.into(), admin: true });
    // After the next start it looks the same before the server answers.
    look::wear("", None, None);
    assert!(!branded());
    look::recall(&root);
    assert!(branded());

    #[cfg(windows)]
    {
        let item = |t: &str| Row::Item(service::Command::Quit, t.into());
        let (w, px) = traymenu::sketch(vec![Row::Account(a), Row::Status(Mood::Fine, "Everything is up to date".into()), Row::Line, item("Recent changes"), item("Shares"), item("Trash"), Row::Line, item("Configuration")], 4);
        // The photograph, on its place.
        assert_eq!(px[40 * w + 50] & 0xff00, 90 << 8);
        if let Ok(to) = std::env::var("BROCCOLINO_PICTURES") {
            let mut e = png::Encoder::new(std::fs::File::create(PathBuf::from(to).join("look-menu-en.png")).unwrap(), w as u32, (px.len() / w) as u32);
            e.set_color(png::ColorType::Rgb);
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            e.write_header().unwrap().write_image_data(&rgb).unwrap();
        }
    }
    let mut s = Shown_::new(Setup::new(None));
    s.wait(&tr("Server address"));
    s.picture("look-setup");
    let mut s = Shown_::new(Notice("Everything is ready.".into()));
    s.wait(&tr("Close"));
    s.picture("look-notice");

    ask(web, &ada, "/api/admin/brand", json!({ "logo": null, "logo_dark": null, "icon": null }));
    look::ask(&mut r, &first);
    assert!(service::summary().1.starts_with("Broccolino: ") && service::picture(32, None)[3] == 0);
}

/// A page that pretends to be the list of versions; the installer comes slowly.
fn releases() -> std::net::SocketAddr {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let head = crate::net::read_head(&mut s).unwrap();
                let version = head.strip_prefix("GET /tags/v").and_then(|h| h.split(' ').next()).unwrap_or("99.1.0").to_string();
                if head.starts_with("GET /file ") {
                    write!(s, "HTTP/1.0 200 OK\r\nContent-Length: 10000000\r\n\r\n").unwrap();
                    s.write_all(&[0; 4_200_000]).unwrap();
                    return std::thread::sleep(Duration::from_secs(5));
                }
                let names = ["Broccolino-client-V.exe", "Broccolino-client-V.dmg", "broccolino-client_V_amd64.deb", "broccolino-client_V_arm64.deb"];
                let files: Vec<Value> = names.iter().map(|n| json!({ "name": n.replace('V', &version), "size": 10_000_000, "digest": "sha256:00", "browser_download_url": format!("http://{at}/file") })).collect();
                write!(s, "HTTP/1.0 200 OK\r\n\r\n{}", json!({ "tag_name": format!("v{version}"), "assets": files })).unwrap();
            });
        }
    });
    at
}

#[test]
fn updating() {
    use crate::i18n::{fill, tr};
    // No other test reads it.
    std::env::set_var("BROCCOLINO_UPDATES", format!("http://{}/latest", releases()));
    in_all_languages(|| {
        let mut s = Shown_::new(Update::new());
        s.wait("99.1.0");
        assert!(s.h.query_by_label(&tr("Update")).is_none(), "this copy was not installed");
        s.wait(&tr("Download page"));
        let mut u = Update::new();
        u.able = |_| true;
        let mut s = Shown_::new(u);
        s.wait("99.1.0");
        s.picture("update");
        s.click(&tr("Update"));
        s.wait(&fill("Downloading: {} of {}", &[&crate::util::size(4_200_000), &crate::util::size(10_000_000)]));
        assert!(s.h.state().stays());
        s.picture("update-progress");

        // The server goes first, and the program takes the version of the server.
        let on = |version: &str, admin| Some(Host { version: version.into(), admin });
        let (same, old) = (on(crate::VERSION, true), on("", true));
        for h in [&same, &old] {
            assert_eq!(check(h.as_ref()).unwrap(), Some(News::Server("99.1.0".into())));
        }
        assert!(matches!(check(on("98.0.0", false).as_ref()).unwrap(), Some(News::Program(r)) if r.version == "98.0.0"));
        assert_eq!(check(on("99.1.0", false).as_ref()).unwrap().map(|n| matches!(n, News::Program(_))), Some(true));
        // Once the server is up to date, there is nothing more to say about it. Servers 0.5.3 and 0.5.4 put a "v" before the number.
        assert_eq!(check(on("v99.1.0", true).as_ref()).unwrap().map(|n| matches!(n, News::Program(r) if r.version == "99.1.0")), Some(true));
        assert_eq!(check(on(crate::VERSION, true).as_ref()).unwrap(), Some(News::Server("99.1.0".into())));
        assert!(crate::VERSION.split('.').all(|n| n.parse::<u32>().is_ok()), "{}", crate::VERSION);
        let with = |host| {
            let mut u = Update::new();
            u.host = host;
            Shown_::new(u)
        };
        let mut s = with(|| Ok(Some(Host { version: crate::VERSION.into(), admin: true })));
        s.wait(&fill("Version {} of the server is available.", &["99.1.0"]));
        assert!(s.h.query_by_label(&tr("Update")).is_none() && s.h.query_by_label(&tr("What is new")).is_some());
        assert!(matches!(update::offered(), Some(News::Server(_))));
        s.picture("update-server");
        let mut s = with(|| Ok(Some(Host { version: crate::VERSION.into(), admin: false })));
        s.wait(&fill("This is version {}. A newer one will be offered when the server has it.", &[crate::VERSION]));
        assert!(update::offered().is_none());
    });
}

#[test]
fn menu() {
    in_all_languages(|| {
        // No folder is connected in tests: the menu offers to connect one and to quit.
        let rows = service::rows();
        assert!(matches!(&rows[0], Row::Status(Mood::Busy, _)));
        assert_eq!(rows.iter().filter(|r| matches!(r, Row::Item(..))).count(), 2 + update::offered().is_some() as usize);
        assert!(service::summary().1.starts_with("Broccolino: "));
    });
}

fn clickable(n: &egui_kittest::Node<'_>) -> bool {
    n.accesskit_node().data().supports_action(egui::accesskit::Action::Click)
}
