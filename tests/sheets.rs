//! Pages of PDF files drawn by the server.
use broccolino::server::{Keep, Server};
use serde_json::json;

mod common;
use common::Http;

fn build(objects: &[String]) -> Vec<u8> {
    let (mut out, mut at) = (b"%PDF-1.4\n".to_vec(), vec![]);
    for (i, o) in objects.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).into_bytes());
    }
    let x = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1).into_bytes());
    at.iter().for_each(|a| out.extend(format!("{a:010} 00000 n \n").into_bytes()));
    out.extend(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{x}\n%%EOF", at.len() + 1).into_bytes());
    out
}

/// A tiny file that claims to contain an enormous picture.
fn greedy() -> Vec<u8> {
    build(&[
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>".into(),
        "<</Length 27>>stream\n100 0 0 100 0 0 cm /I Do   \nendstream".into(),
        "<</Type/XObject/Subtype/Image/Width 65000/Height 65000/BitsPerComponent 8/ColorSpace/DeviceRGB/Length 4>>stream\nabcd\nendstream".into(),
    ])
}

/// A small document: two pages, one turned, with text, a link to an address and a link by a name.
fn document() -> Vec<u8> {
    let stream = |t: &str| {
        let s = format!("BT /F 24 Tf 60 200 Td ({t}) Tj ET 1 0 0 rg 0 0 50 50 re f");
        format!("<</Length {}>>stream\n{s}\nendstream", s.len())
    };
    let objects = [
        "<</Type/Catalog/Pages 2 0 R/Names<</Dests<</Names[(second)[4 0 R/Fit]]>>>>>>".to_string(),
        "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 300]/Contents 5 0 R/Resources<</Font<</F 7 0 R>>>>/Annots[<</Subtype/Link/Rect[60 195 300 225]/Dest(second)>><</Subtype/Link/Rect[10 10 30 30]/A<</S/URI/URI(https://example.com/a)>>>><</Subtype/Link/Rect[1 1 2 2]/A<</S/Launch/F(a.exe)>>>>]>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 300]/Rotate 90/Contents 6 0 R/Resources<</Font<</F 7 0 R>>>>>>".into(),
        stream("Green broccoli"),
        stream("Second   sheet"),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
    ];
    build(&objects)
}

#[test]
fn pages_are_drawn_by_the_server() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::bind(&d.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let mut h = Http(s.web("127.0.0.1:0").unwrap(), String::new());
    std::thread::spawn(move || s.run());
    let (code, _, head) = h.post("/api/setup", json!({ "email": "ja@example.com", "password": "test password" }));
    assert_eq!(code, 200);
    let guest = Http(h.0, String::new());
    h.1 = head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
    let doc = document();
    assert_eq!(h.raw("PUT", "/api/put?path=a.pdf", "X-Broccolino: 1\r\n", std::str::from_utf8(&doc).unwrap()).0, 200);
    assert_eq!(h.raw("PUT", "/api/put?path=bad.pdf", "X-Broccolino: 1\r\n", "%PDF-1.4 nothing more").0, 200);

    for p in ["sheets?path=a.pdf", "sheet?path=a.pdf&page=0&scale=1&x=0&y=0&w=9&h=9", "sheet_text?path=a.pdf&page=0"] {
        assert_eq!(guest.get(&format!("/api/{p}")).0, 401, "{p}");
    }
    let (code, v) = h.get("/api/sheets?path=a.pdf");
    assert_eq!((code, &v["pages"]), (200, &json!([[400.0, 300.0], [300.0, 400.0]])), "the turned page lies on its side");

    // A window of a page enlarged ten times: its left half is the red square, and the right one the white paper.
    let (code, head, png) = h.raw("GET", "/api/sheet?path=a.pdf&page=0&scale=10&x=450.0&y=2700&w=100&h=60", "", "");
    assert!(code == 200 && head.contains("image/png") && head.contains("nosniff"), "{head}");
    let mut r = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    let mut b = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut b).unwrap();
    assert_eq!((i.width, i.height), (100, 60));
    let point = |x: usize, y: usize| [0, 1, 2].map(|c| b[y * i.line_size + x * 3 + c]);
    assert_eq!((point(0, 30), point(49, 30), point(50, 30), point(99, 30)), ([255, 0, 0], [255, 0, 0], [255; 3], [255; 3]));

    let v = h.get("/api/sheet_text?path=a.pdf&page=0").1;
    let t = &v["text"][0];
    assert_eq!((&t["t"], &t["x"], &t["y"], &t["a"]), (&json!("Green broccoli"), &json!(60.0), &json!(100.0), &json!(0.0)));
    assert!(t["w"].as_f64().unwrap() > 100. && (t["h"].as_f64().unwrap() - 24.).abs() < 0.1, "{t}");
    assert_eq!(v["links"], json!([{ "at": [60.0, 75.0, 240.0, 30.0], "to": { "page": 1 } }, { "at": [10.0, 270.0, 20.0, 20.0], "to": { "url": "https://example.com/a" } }]));
    for (q, from, page) in [("GREEN%20%20broc", 0, json!(0)), ("sheet", 0, json!(1)), ("second%20sheet&back=1", 1, json!(1)), ("green", 1, json!(0)), ("carrot", 0, json!(null))] {
        assert_eq!(h.get(&format!("/api/sheet_text?path=a.pdf&page={from}&q={q}")).1, page, "{q}");
    }

    // Wrong orders and damaged files are refused, and the server draws on.
    for p in ["page=0&scale=1&x=0&y=0&w=0&h=9", "page=0&scale=1&x=0&y=0&w=16000&h=16000", "page=0&scale=NaN&x=0&y=0&w=9&h=9", "page=0&scale=-1&x=0&y=0&w=9&h=9", "page=0"] {
        assert_eq!(h.get(&format!("/api/sheet?path=a.pdf&{p}")).0, 400, "{p}");
    }
    assert_eq!(h.get("/api/sheet?path=a.pdf&page=2&scale=1&x=0&y=0&w=9&h=9").0, 422);
    assert_eq!(h.get("/api/sheets?path=bad.pdf").0, 422, "the browser will try it on its own");
    assert_eq!(h.get("/api/sheets?path=none.pdf").0, 404);
    assert_eq!(h.raw("PUT", "/api/put?path=greedy.pdf", "X-Broccolino: 1\r\n", std::str::from_utf8(&greedy()).unwrap()).0, 200);
    assert!(matches!(h.get("/api/sheet?path=greedy.pdf&page=0&scale=1&x=0&y=0&w=99&h=99").0, 200 | 422));
    let all: Vec<_> = (0..24).map(|i| {
        let (to, cookie) = (h.0, h.1.clone());
        std::thread::spawn(move || Http(to, cookie).raw("GET", &format!("/api/sheet?path=a.pdf&page={}&scale=2&x=0&y=0&w=600&h=600", i % 2), "", "").0)
    }).collect();
    assert!(all.into_iter().all(|t| t.join().unwrap() == 200));
}
