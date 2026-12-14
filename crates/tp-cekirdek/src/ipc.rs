//! Daemon <-> istemci protokolü: Unix soketi üzerinde satır başına bir JSON nesnesi.
//! Bir bağlantı = bir istek + bir yanıt.

use std::io::{BufRead, Write};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::motor::{Hedef, OncelikDurumu};

/// Tek satır için üst sınır (kötü niyetli/bozuk istemciye karşı).
pub const MAKS_SATIR: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "komut", rename_all = "snake_case")]
pub enum Istek {
    /// Manuel limit ekle/güncelle.
    Limit {
        hedef: Hedef,
        hiz_bayt_sn: u64,
    },
    /// `hedef = None`: tüm manuel limitleri kaldır.
    Kaldir {
        hedef: Option<Hedef>,
    },
    Durum,
    /// Daemon'u temiz kapat.
    Dur,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "sonuc", rename_all = "snake_case")]
pub enum Yanit {
    Tamam { mesaj: String },
    Hata { mesaj: String },
    Durum(DurumRaporu),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DurumRaporu {
    pub surum: String,
    pub arayuzler: Vec<ArayuzDurumu>,
    pub siniflar: Vec<SinifRaporu>,
    pub oncelik: Vec<OncelikDurumu>,
    pub manuel: Vec<ManuelRapor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArayuzDurumu {
    pub ad: String,
    /// Önceki kök qdisc; `None` ise biz dokunmadık / fq zaten vardı.
    pub onceki_qdisc: Option<String>,
    pub fq_kurulu: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SinifRaporu {
    pub ad: String,
    pub hiz_bayt_sn: u64,
    pub neden: String,
    pub pidler: Vec<u32>,
    pub gecen_bayt: u64,
    pub gecen_paket: u64,
    pub ertelenen_paket: u64,
    pub dusen_paket: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManuelRapor {
    pub hedef: Hedef,
    pub hiz_bayt_sn: u64,
}

/// Tek satır JSON yazar.
pub fn yaz<T: Serialize>(w: &mut impl Write, deger: &T) -> Result<()> {
    let mut b = serde_json::to_vec(deger)?;
    b.push(b'\n');
    w.write_all(&b)?;
    w.flush()?;
    Ok(())
}

/// Tek satır JSON okur (sınırlı uzunlukta).
pub fn oku<T: for<'de> Deserialize<'de>>(r: &mut impl BufRead) -> Result<T> {
    let mut satir = Vec::new();
    let mut sinirli = std::io::Read::take(&mut *r, MAKS_SATIR + 1);
    let n = sinirli.read_until(b'\n', &mut satir)?;
    if n == 0 {
        bail!("bağlantı veri göndermeden kapandı");
    }
    if satir.len() as u64 > MAKS_SATIR {
        bail!("satır çok uzun");
    }
    serde_json::from_slice(&satir).context("geçersiz JSON")
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn istek_gidis_donus() {
        let ornekler = [
            Istek::Limit {
                hedef: Hedef::Comm("steam".into()),
                hiz_bayt_sn: 125_000,
            },
            Istek::Limit {
                hedef: Hedef::Pid(42),
                hiz_bayt_sn: 1_000,
            },
            Istek::Kaldir { hedef: None },
            Istek::Kaldir {
                hedef: Some(Hedef::Pid(7)),
            },
            Istek::Durum,
            Istek::Dur,
        ];
        for i in ornekler {
            let mut tampon = Vec::new();
            yaz(&mut tampon, &i).unwrap();
            assert!(tampon.ends_with(b"\n"));
            let geri: Istek = oku(&mut tampon.as_slice()).unwrap();
            assert_eq!(geri, i);
        }
    }

    #[test]
    fn yanit_gidis_donus() {
        let sinif_adi = Hedef::Comm("a b".into()).etiket();
        let y = Yanit::Durum(DurumRaporu {
            surum: "0.1.0".into(),
            siniflar: vec![SinifRaporu {
                ad: sinif_adi,
                hiz_bayt_sn: 1,
                neden: "manuel".into(),
                pidler: vec![1, 2],
                gecen_bayt: 3,
                gecen_paket: 4,
                ertelenen_paket: 5,
                dusen_paket: 6,
            }],
            ..Default::default()
        });
        let mut t = Vec::new();
        yaz(&mut t, &y).unwrap();
        assert_eq!(oku::<Yanit>(&mut t.as_slice()).unwrap(), y);
        let h = Yanit::Hata { mesaj: "x".into() };
        let mut t = Vec::new();
        yaz(&mut t, &h).unwrap();
        assert_eq!(oku::<Yanit>(&mut t.as_slice()).unwrap(), h);
    }

    #[test]
    fn bozuk_girdi_reddedilir() {
        assert!(oku::<Istek>(&mut &b""[..]).is_err());
        assert!(oku::<Istek>(&mut &b"{\"komut\":\"yok\"}\n"[..]).is_err());
        assert!(oku::<Istek>(&mut &b"not json\n"[..]).is_err());
        let dev = vec![b'a'; (MAKS_SATIR + 10) as usize];
        assert!(oku::<Istek>(&mut dev.as_slice()).is_err());
    }
}
