//! Süreç adı (`comm`) eşleme. Linux `comm` alanı en fazla 15 bayttır; desenler de
//! aynı şekilde kırpılır, harf büyüklüğü yok sayılır. Desen `*` joker içerebilir
//! (`steam_app_*`, `*helper`).

use std::borrow::Cow;

/// `comm` en çok bu kadar bayttır (çekirdekte TASK_COMM_LEN = 16, sonda NUL).
pub const COMM_MAKS_BAYT: usize = 15;

/// Ham `comm` baytlarını ilk 15 bayta kırpıp metne çevirir (kesik UTF-8 `�` olur).
#[must_use]
pub fn comm_adi(ham: &[u8]) -> Cow<'_, str> {
    let ham = &ham[..ham.len().min(COMM_MAKS_BAYT)];
    let son = ham.iter().position(|&b| b == 0).unwrap_or(ham.len());
    String::from_utf8_lossy(&ham[..son])
}

/// Derlenmiş bir süreç adı deseni.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desen {
    kaynak: String,
    norm: String,
    joker: bool,
}

impl Desen {
    #[must_use]
    pub fn yeni(desen: &str) -> Self {
        let joker = desen.contains('*');
        let norm = if joker {
            desen.to_ascii_lowercase()
        } else {
            comm_adi(desen.as_bytes()).to_ascii_lowercase()
        };
        Self {
            kaynak: desen.to_string(),
            norm,
            joker,
        }
    }

    #[must_use]
    pub fn kaynak(&self) -> &str {
        &self.kaynak
    }

    #[must_use]
    pub fn eslesir(&self, comm: &str) -> bool {
        let comm = comm_adi(comm.as_bytes()).to_ascii_lowercase();
        if self.joker {
            joker_eslesir(&self.norm, &comm)
        } else {
            self.norm == comm
        }
    }
}

/// Yalnızca `*` (sıfır veya daha çok karakter) destekleyen basit joker eşleme.
fn joker_eslesir(desen: &str, metin: &str) -> bool {
    let d: Vec<char> = desen.chars().collect();
    let m: Vec<char> = metin.chars().collect();
    let (mut i, mut j) = (0, 0);
    let (mut yildiz, mut isaret) = (None, 0);
    while j < m.len() {
        if i < d.len() && d[i] == '*' {
            yildiz = Some(i);
            isaret = j;
            i += 1;
        } else if i < d.len() && d[i] == m[j] {
            i += 1;
            j += 1;
        } else if let Some(y) = yildiz {
            i = y + 1;
            isaret += 1;
            j = isaret;
        } else {
            return false;
        }
    }
    while i < d.len() && d[i] == '*' {
        i += 1;
    }
    i == d.len()
}

/// Desen listesinden herhangi biri eşleşir mi?
#[must_use]
pub fn herhangi(desenler: &[Desen], comm: &str) -> bool {
    desenler.iter().any(|d| d.eslesir(comm))
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn tam_eslesme_harf_duyarsiz() {
        let d = Desen::yeni("Discord");
        assert!(d.eslesir("discord"));
        assert!(d.eslesir("DISCORD"));
        assert!(!d.eslesir("discord-canary"));
        assert!(!d.eslesir("cord"));
    }

    #[test]
    fn uzun_adlar_15_bayta_kirpilir() {
        let d = Desen::yeni("chromium-browser");
        assert!(d.eslesir("chromium-browse"));
        assert!(d.eslesir("chromium-browser"));
    }

    #[test]
    fn kesik_utf8_karakter() {
        // 2, 3 ve 4 baytlık UTF-8 dizileri 15 bayt sınırında bölünse bile geçerli UTF-8 üretir.
        let d = Desen::yeni("12345678901234ş-app");
        assert!(d.eslesir("12345678901234\u{FFFD}"));
        assert_eq!(
            comm_adi("12345678901234ş".as_bytes()),
            "12345678901234\u{FFFD}"
        );

        let uc_bayt = "1234567890123€x"; // 13 + 3 = 16 bayt (€ iki baytı kalır)
        let d3 = Desen::yeni(uc_bayt);
        assert!(d3.eslesir(uc_bayt));
        assert_eq!(comm_adi(uc_bayt.as_bytes()), "1234567890123\u{FFFD}");

        let dort_bayt = "123456789012🚀x"; // 12 + 4 = 16 bayt (🚀 üç baytı kalır)
        let d4 = Desen::yeni(dort_bayt);
        assert!(d4.eslesir(dort_bayt));
        assert_eq!(comm_adi(dort_bayt.as_bytes()), "123456789012\u{FFFD}");

        // Tam sığan çok baytlı Türkçe ad kesilmez.
        let turkce = "çğışöü"; // 12 bayt
        assert_eq!(comm_adi(turkce.as_bytes()), turkce);
        assert!(Desen::yeni(turkce).eslesir(turkce));
    }

    #[test]
    fn joker() {
        let d = Desen::yeni("steam_app_*");
        assert!(d.eslesir("steam_app_730"));
        assert!(d.eslesir("steam_app_"));
        assert!(!d.eslesir("steam"));
        let d = Desen::yeni("*helper");
        assert!(d.eslesir("steamwebhelper"));
        assert!(!d.eslesir("helper2"));
        let d = Desen::yeni("a*b*c");
        assert!(d.eslesir("aXXbYYc"));
        assert!(d.eslesir("abc"));
        assert!(!d.eslesir("aXXbYY"));
        assert!(Desen::yeni("*").eslesir("herhangi"));
    }

    #[test]
    fn comm_adi_nul_ve_uzunluk() {
        assert_eq!(comm_adi(b"abc\0\0\0"), "abc");
        assert_eq!(comm_adi(b"1234567890123456789"), "123456789012345");
    }

    #[test]
    fn herhangi_listesi() {
        let l = [Desen::yeni("a"), Desen::yeni("b*")];
        assert!(herhangi(&l, "A"));
        assert!(herhangi(&l, "bxx"));
        assert!(!herhangi(&l, "c"));
        assert!(!herhangi(&[], "a"));
    }
}
