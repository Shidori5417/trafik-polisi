//! Hız birimi ayrıştırma ve biçimleme. Dahili birim her zaman **bayt/saniye**.
//!
//! Kabul edilen biçimler (büyük/küçük harf fark etmez, boşluk serbest):
//!
//! | Yazım | Anlam |
//! | --- | --- |
//! | `500kbit`, `2mbit`, `1gbit`, `1.5Mbps`, `256kbps` | bit/sn (10 tabanlı; `bps` = bit/sn) |
//! | `100KB/s`, `2MB`, `1.5mb/s` | bayt/sn (10 tabanlı: 1 KB = 1000 B) |
//! | `64KiB/s`, `2MiB` | bayt/sn (2 tabanlı: 1 KiB = 1024 B) |
//! | `250000` (birimsiz) | bayt/sn |

use std::fmt;

/// Kendini yanlışlıkla kilitlemeyi önleyen alt sınır: 1 KB/sn (8 kbit/sn).
pub const MIN_HIZ: u64 = 1_000;
/// Mantıklı üst sınır: 100 Gbit/sn.
pub const MAKS_HIZ: u64 = 12_500_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HizHatasi(pub String);

impl fmt::Display for HizHatasi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HizHatasi {}

/// `"2mbit"` gibi bir metni bayt/sn'ye çevirir.
pub fn ayristir(girdi: &str) -> Result<u64, HizHatasi> {
    let metin = girdi.trim();
    let sayi_sonu = metin
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(metin.len());
    let (sayi, birim) = metin.split_at(sayi_sonu);
    if sayi.is_empty() {
        return Err(HizHatasi(format!(
            "'{girdi}' bir hız değil (örnek: 2mbit, 500KB/s)"
        )));
    }
    let deger: f64 = sayi
        .parse()
        .map_err(|_| HizHatasi(format!("'{sayi}' geçerli bir sayı değil")))?;
    let birim = birim.trim().to_ascii_lowercase();
    let birim = birim.strip_suffix("/s").unwrap_or(&birim);
    let bayt_carpan: f64 = match birim {
        "" | "b" | "byte" => 1.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "bit" | "bps" => 1.0 / 8.0,
        "kbit" | "kbps" => 1e3 / 8.0,
        "mbit" | "mbps" => 1e6 / 8.0,
        "gbit" | "gbps" => 1e9 / 8.0,
        diger => {
            return Err(HizHatasi(format!(
                "bilinmeyen hız birimi '{diger}' (kbit, mbit, gbit, KB/s, MB/s, KiB/s, MiB/s)"
            )));
        }
    };
    let bayt = (deger * bayt_carpan).round();
    if !bayt.is_finite() || bayt < MIN_HIZ as f64 {
        return Err(HizHatasi(format!(
            "'{girdi}' çok düşük: en az {} gerekir",
            bicimle(MIN_HIZ)
        )));
    }
    if bayt > MAKS_HIZ as f64 {
        return Err(HizHatasi(format!(
            "'{girdi}' çok yüksek (üst sınır 100 Gbit/s)"
        )));
    }
    Ok(bayt as u64)
}

/// Bayt/sn değerini okunur biçime çevirir: `2.00 Mbit/s`.
#[must_use]
pub fn bicimle(bayt_sn: u64) -> String {
    let bit = bayt_sn as f64 * 8.0;
    if bit >= 1e9 {
        format!("{:.2} Gbit/s", bit / 1e9)
    } else if bit >= 1e6 {
        format!("{:.2} Mbit/s", bit / 1e6)
    } else if bit >= 1e3 {
        format!("{:.0} kbit/s", bit / 1e3)
    } else {
        format!("{bit:.0} bit/s")
    }
}

/// `serde` için: TOML'de `hiz = "2mbit"` veya `hiz = 250000` (bayt/sn).
pub mod serde_hiz {
    use serde::{Deserialize, Deserializer, Serializer, de};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Ham {
        Sayi(u64),
        Metin(String),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let bayt = match Ham::deserialize(d)? {
            Ham::Sayi(n) => n,
            Ham::Metin(s) => super::ayristir(&s).map_err(de::Error::custom)?,
        };
        if !(super::MIN_HIZ..=super::MAKS_HIZ).contains(&bayt) {
            return Err(de::Error::custom(format!(
                "hız {} ile {} arasında olmalı",
                super::bicimle(super::MIN_HIZ),
                super::bicimle(super::MAKS_HIZ)
            )));
        }
        Ok(bayt)
    }

    #[allow(dead_code)]
    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(*v)
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn bit_birimleri() {
        assert_eq!(ayristir("8mbit"), Ok(1_000_000));
        assert_eq!(ayristir("2Mbit"), Ok(250_000));
        assert_eq!(ayristir("500 kbit"), Ok(62_500));
        assert_eq!(ayristir("1.5mbps"), Ok(187_500));
        assert_eq!(ayristir("1gbit/s"), Ok(125_000_000));
        assert_eq!(ayristir("64kbps"), Ok(8_000));
    }

    #[test]
    fn bayt_birimleri() {
        assert_eq!(ayristir("100KB/s"), Ok(100_000));
        assert_eq!(ayristir("2mb"), Ok(2_000_000));
        assert_eq!(ayristir("64KiB/s"), Ok(65_536));
        assert_eq!(ayristir("250000"), Ok(250_000));
        assert_eq!(ayristir("  1.5 MB/s "), Ok(1_500_000));
    }

    #[test]
    fn hatali_girdiler() {
        assert!(ayristir("").is_err());
        assert!(ayristir("mbit").is_err());
        assert!(ayristir("12 parsek").is_err());
        assert!(ayristir("1.2.3mbit").is_err());
        assert!(ayristir("-5mbit").is_err());
        assert!(ayristir("0").is_err());
        assert!(ayristir("100bit").is_err(), "alt sınırın altında");
        assert!(ayristir("1000gbit").is_err(), "üst sınırın üstünde");
    }

    #[test]
    fn bicimleme() {
        assert_eq!(bicimle(250_000), "2.00 Mbit/s");
        assert_eq!(bicimle(62_500), "500 kbit/s");
        assert_eq!(bicimle(125_000_000), "1.00 Gbit/s");
        assert_eq!(bicimle(10), "80 bit/s");
    }

    #[test]
    fn toml_sayi_ve_metin() {
        #[derive(serde::Deserialize)]
        struct T {
            #[serde(with = "serde_hiz")]
            hiz: u64,
        }
        let a: T = toml::from_str("hiz = \"2mbit\"").unwrap();
        assert_eq!(a.hiz, 250_000);
        let b: T = toml::from_str("hiz = 123456").unwrap();
        assert_eq!(b.hiz, 123_456);
        assert!(toml::from_str::<T>("hiz = 5").is_err());
    }
}
