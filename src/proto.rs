//! Typy wspólne dla klienta i serwera oraz komunikaty protokołu.
use serde::{Deserialize, Serialize};

/// Zwiększaj, gdy bez nowych komunikatów klient nie może synchronizować. Te, bez których się
/// obejdzie (`Me`, `Window`), po prostu nie działają ze starszym serwerem. Serwer aktualizuje się pierwszy i nadal
/// obsługuje klientów od `MIN_PROTO`, więc nowe warianty `Req` i `Resp` dopisuj wyłącznie
/// na końcu, a istniejących nie zmieniaj. Klient nie może dostać wariantu, którego nie zna.
/// Gdy zgodności nie da się zachować, podnieś też `MIN_PROTO`.
pub const PROTO: u32 = 5;
pub const MIN_PROTO: u32 = 3;

/// Pliki do tego rozmiaru podróżują razem z listą zmian lub commitem, bez osobnej rundy.
pub const INLINE_FILE: u64 = 64 << 10;
pub const INLINE_TOTAL: u64 = 256 << 10;
pub type Hash = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkRef {
    pub hash: Hash,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Dir,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Content {
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64, // ns od epoki
    pub chunks: Vec<ChunkRef>,
}

impl Content {
    /// Ta sama treść; czas modyfikacji nie ma znaczenia.
    pub fn same(&self, kind: Kind, chunks: &[ChunkRef]) -> bool {
        self.kind == kind && self.chunks == chunks
    }
}

/// Aktualny stan ścieżki na serwerze. `content == None` oznacza usunięcie.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub rev: u64,
    pub content: Option<Content>,
}

/// Zmiana zgłaszana przez klienta. `base` to rewizja, na której klient pracował.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Op {
    pub path: String,
    pub base: u64,
    pub content: Option<Content>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpResult {
    Accepted(u64),
    Conflict,
    /// Na koncie nie ma już miejsca. Dostają to tylko urządzenia połączone przez logowanie.
    Full,
    /// Folder udostępniono tylko do odczytu.
    Denied,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Req {
    /// Idzie w pierwszym komunikacie uzgadniania klucza. Z `since` serwer od razu
    /// dosyła też odpowiedź jak na `Changes`. `folder` to miejsce na serwerze: `/` albo
    /// `/Dom/Zdjęcia`; bez ukośnika na początku to nazwa biblioteki sprzed wersji 0.3.
    /// Ścieżki i rewizje w dalszych komunikatach są liczone względem tego folderu.
    Hello { proto: u32, folder: String, device: String, since: Option<u64> },
    /// Których z tych bloków serwer nie ma?
    Have(Vec<Hash>),
    /// Potwierdź przetworzenie wszystkich wysłanych dotąd bloków.
    Barrier,
    Get(Vec<Hash>),
    Commit(Vec<Op>),
    Changes { since: u64 },
    Watch { since: u64 },
    /// Zapisane wersje pliku, także sprzed zmiany nazwy.
    Versions(String),
    Trash,
    /// Przywraca wskazaną wersję albo, bez `rev`, wszystko z kosza pod tą ścieżką.
    Restore { path: String, rev: Option<u64> },
    EmptyTrash,
    /// Ile miejsca zajmuje to konto i ile mu przydzielono?
    Room,
    /// To urządzenie odłącza się od konta na stałe.
    Forget,
    /// Czyje to konto i ile zajmuje?
    Me,
    /// Jednorazowe wejście do panelu dla okna otwieranego przez program.
    Window,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Resp {
    Hello { folder_id: [u8; 16], rev: u64 },
    Have(Vec<bool>),
    Done,
    Committed { before: u64, after: u64, results: Vec<OpResult> },
    /// Po tym komunikacie następuje `inline` ramek z treścią małych plików.
    Changes { items: Vec<Change>, more: bool, inline: u32 },
    Rev(u64),
    /// Commit wskazuje na bloki, których serwer już nie ma; klient musi je wysłać.
    Missing,
    Versions { items: Vec<Version>, keep_secs: u64 },
    Count(u64),
    Err(String),
    /// `room`: ile jeszcze się zmieści. `shared`: cudze foldery, ich prawo zapisu i miejsce u właściciela.
    Room { room: Option<u64>, shared: Vec<(String, bool, Option<u64>)> },
    Me { name: String, email: String, avatar: String, used: u64, limit: Option<u64> },
    /// `path`: gdzie w całym drzewie leży folder klienta. `port`: panelu na serwerze, `address`: z ustawień poczty.
    Window { code: String, path: String, port: u16, address: Option<String> },
}

/// Logowanie nowego urządzenia hasłem. Samo hasło nie opuszcza urządzenia: obie strony
/// dowodzą tylko, że znają jego skrót, a dowód jest ważny w tym jednym połączeniu.
#[derive(Debug, Serialize, Deserialize)]
pub enum Login {
    Start { proto: u32, email: String, device: String },
    Proof([u8; 32]),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum LoginReply {
    Salt { salt: [u8; 16], iterations: u32 },
    /// Klucz urządzenia. `proof` potwierdza, że to prawdziwy serwer, a nie ktoś po drodze.
    Welcome { id: [u8; 16], key: [u8; 32], proof: [u8; 32] },
    Refused(String),
}

/// Zapisana wersja pliku.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub path: String,
    pub rev: u64,
    pub kind: Kind,
    pub size: u64,
    /// Kiedy i z jakiego urządzenia ją zapisano (sekundy od epoki).
    pub time: i64,
    pub device: String,
    /// Kiedy przestała być aktualna; `None` oznacza bieżącą.
    pub until: Option<i64>,
}

/// Blok w postaci, w jakiej leży na dysku serwera i podróżuje siecią.
#[derive(Clone, Debug)]
pub struct Packed {
    pub hash: Hash,
    pub zstd: bool,
    pub raw_len: u32,
    pub data: Vec<u8>,
}

/// Katalog roboczy klienta w synchronizowanym folderze.
pub const META_DIR: &str = ".broccolino";

/// Ścieżki przychodzą z sieci, więc obie strony sprawdzają je przed użyciem.
pub fn valid_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 4096
        && !p.contains(['\\', '\0'])
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != ".." && !c.eq_ignore_ascii_case(META_DIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zainstalowani klienci znają dokładnie ten układ bajtów.
    #[test]
    fn wire_format_is_stable() {
        let req = |r: Req| postcard::to_stdvec(&r).unwrap();
        let hello = Req::Hello { proto: 3, folder: "ab".into(), device: "c".into(), since: Some(300) };
        assert_eq!(req(hello), [0, 3, 2, b'a', b'b', 1, b'c', 1, 0xac, 2]);
        let content = Content { kind: Kind::Dir, size: 1, mtime: -1, chunks: vec![] };
        assert_eq!(req(Req::Commit(vec![Op { path: "p".into(), base: 5, content: Some(content) }])), [4, 1, 1, b'p', 5, 1, 1, 1, 1, 0]);
        assert_eq!((req(Req::EmptyTrash), req(Req::Me), req(Req::Window)), (vec![10], vec![13], vec![14]));
        let resp = |r: Resp| postcard::to_stdvec(&r).unwrap()[0];
        assert_eq!([resp(Resp::Rev(1)), resp(Resp::Missing), resp(Resp::Count(1)), resp(Resp::Err("".into()))], RESP);
    }
    const RESP: [u8; 4] = [5, 6, 8, 9];
}
