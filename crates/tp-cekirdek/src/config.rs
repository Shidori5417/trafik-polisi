//! TOML yapılandırması. Alan adları Türkçedir; bilinmeyen alanlar hatadır
//! (yazım hatası sessizce yutulmasın diye).

use std::{collections::BTreeSet, path::Path};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::{eslesme::Desen, hiz::serde_hiz};

pub const VARSAYILAN_CGROUP_KOK: &str = "/sys/fs/cgroup/trafik-polisi";
pub const VARSAYILAN_SOKET: &str = "/run/trafik-polisi/trafik-polisi.sock";
pub const VARSAYILAN_YOL: &str = "/etc/trafik-polisi/config.toml";

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Genel {
    /// Yönetilen cgroup'ların kökü. Daemon kapanırken tamamen silinir.
    pub cgroup_kok: String,
    /// Süreç listesinin yoklanma aralığı (ms).
    pub yoklama_ms: u64,
    /// `["otomatik"]` = varsayılan rotası olan arayüzler; ya da `["eth0", "wlan0"]`.
    pub arayuzler: Vec<String>,
    /// IPC Unix soketi.
    pub soket: String,
    /// Öncelikli süreç kapandıktan sonra limitin ne kadar daha sürdüğü (sn).
    pub oncelik_cikis_gecikmesi_sn: u64,
    /// Eşleşen sürecin mevcut alt süreçleri de aynı sınıfa alınsın mı?
    pub alt_surecler: bool,
    /// Bir paket bu kadar ms'den fazla ertelenecekse düşürülür.
    pub ufuk_ms: u64,
}

impl Default for Genel {
    fn default() -> Self {
        Self {
            cgroup_kok: VARSAYILAN_CGROUP_KOK.into(),
            yoklama_ms: 1000,
            arayuzler: vec!["otomatik".into()],
            soket: VARSAYILAN_SOKET.into(),
            oncelik_cikis_gecikmesi_sn: 5,
            alt_surecler: true,
            ufuk_ms: 2000,
        }
    }
}

/// Süreç çalıştığı sürece her zaman uygulanan sabit limit.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LimitKurali {
    pub ad: String,
    pub comm: Vec<String>,
    #[serde(with = "serde_hiz")]
    pub hiz: u64,
}

/// `comm` listesindeki herhangi bir süreç çalışırken `hedef` listesindekilere `hiz` uygular.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OncelikKurali {
    pub ad: String,
    /// Öncelikli (korunan) süreç adları.
    pub comm: Vec<String>,
    /// Öncelikli süreç varken kısılacak süreç adları.
    pub hedef: Vec<String>,
    #[serde(with = "serde_hiz")]
    pub hiz: u64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub genel: Genel,
    pub limit: Vec<LimitKurali>,
    pub oncelik: Vec<OncelikKurali>,
}

/// Kural/cgroup adı olarak güvenli mi? (`/`, `..`, boşluk yok)
#[must_use]
pub fn ad_gecerli(ad: &str) -> bool {
    !ad.is_empty()
        && ad.len() <= 48
        && ad
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Config {
    pub fn metinden(metin: &str) -> Result<Self> {
        let cfg: Self = toml::from_str(metin).context("TOML ayrıştırılamadı")?;
        cfg.dogrula()?;
        Ok(cfg)
    }

    pub fn dosyadan(yol: &Path) -> Result<Self> {
        let metin =
            std::fs::read_to_string(yol).with_context(|| format!("{} okunamadı", yol.display()))?;
        Self::metinden(&metin).with_context(|| format!("{} geçersiz", yol.display()))
    }

    pub fn dogrula(&self) -> Result<()> {
        let g = &self.genel;
        ensure!(
            g.cgroup_kok.starts_with("/sys/fs/cgroup/")
                && g.cgroup_kok.len() > "/sys/fs/cgroup/".len(),
            "genel.cgroup_kok, /sys/fs/cgroup/ altında bir alt dizin olmalı (kök cgroup'a asla bağlanmayız)"
        );
        ensure!(
            !g.cgroup_kok.contains(".."),
            "genel.cgroup_kok '..' içeremez"
        );
        ensure!(
            (100..=60_000).contains(&g.yoklama_ms),
            "genel.yoklama_ms 100..60000 olmalı"
        );
        ensure!(
            (10..=60_000).contains(&g.ufuk_ms),
            "genel.ufuk_ms 10..60000 olmalı"
        );
        ensure!(!g.arayuzler.is_empty(), "genel.arayuzler boş olamaz");
        let mut adlar = BTreeSet::new();
        for l in &self.limit {
            ensure!(
                ad_gecerli(&l.ad),
                "limit adı geçersiz: '{}' (harf, rakam, - ve _)",
                l.ad
            );
            ensure!(
                adlar.insert(format!("limit-{}", l.ad)),
                "tekrarlanan limit adı: {}",
                l.ad
            );
            ensure!(!l.comm.is_empty(), "limit '{}': comm boş", l.ad);
            self::bos_desen_yok(&l.comm, &l.ad)?;
        }
        for o in &self.oncelik {
            ensure!(ad_gecerli(&o.ad), "oncelik adı geçersiz: '{}'", o.ad);
            ensure!(
                adlar.insert(format!("oncelik-{}", o.ad)),
                "tekrarlanan oncelik adı: {}",
                o.ad
            );
            ensure!(!o.comm.is_empty(), "oncelik '{}': comm boş", o.ad);
            if o.hedef.is_empty() {
                bail!(
                    "oncelik '{}': hedef boş. 'Diğer her şeyi kıs' bilinçli olarak desteklenmiyor \
                     (ssh/DNS gibi sistem süreçlerini kesebilir); kısılacak süreçleri açıkça yazın",
                    o.ad
                );
            }
            self::bos_desen_yok(&o.comm, &o.ad)?;
            self::bos_desen_yok(&o.hedef, &o.ad)?;
        }
        Ok(())
    }
}

fn bos_desen_yok(liste: &[String], kural: &str) -> Result<()> {
    for d in liste {
        ensure!(!d.trim().is_empty(), "kural '{kural}': boş süreç adı");
        ensure!(
            d.trim() != "*",
            "kural '{kural}': tek başına '*' tüm süreçleri kapsar, izin verilmez"
        );
    }
    Ok(())
}

pub fn desenler(liste: &[String]) -> Vec<Desen> {
    liste.iter().map(|s| Desen::yeni(s.trim())).collect()
}

#[cfg(test)]
mod testler {
    use super::*;

    const ORNEK: &str = include_str!("../../../docs/config.ornek.toml");

    #[test]
    fn ornek_yapilandirma_gecerli() {
        let c = Config::metinden(ORNEK).unwrap();
        assert!(!c.limit.is_empty());
        assert!(!c.oncelik.is_empty());
        assert_eq!(c.oncelik[0].comm[0], "Discord");
    }

    #[test]
    fn bos_metin_varsayilan() {
        let c = Config::metinden("").unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.genel.arayuzler, ["otomatik"]);
    }

    #[test]
    fn bilinmeyen_alan_hata() {
        assert!(Config::metinden("[genel]\nyoklama = 5").is_err());
        assert!(Config::metinden("[[limit]]\nad='a'\ncomm=['x']\nhiz='1mbit'\nfoo=1").is_err());
    }

    #[test]
    fn kok_cgroup_korumasi() {
        assert!(Config::metinden("[genel]\ncgroup_kok = '/sys/fs/cgroup'").is_err());
        assert!(Config::metinden("[genel]\ncgroup_kok = '/sys/fs/cgroup/'").is_err());
        assert!(Config::metinden("[genel]\ncgroup_kok = '/etc'").is_err());
        assert!(Config::metinden("[genel]\ncgroup_kok = '/sys/fs/cgroup/../etc'").is_err());
        assert!(Config::metinden("[genel]\ncgroup_kok = '/sys/fs/cgroup/benim'").is_ok());
    }

    #[test]
    fn kural_dogrulamalari() {
        let temel = "[[limit]]\nad='{}'\ncomm=['x']\nhiz='1mbit'\n";
        assert!(Config::metinden(&temel.replace("{}", "iyi_ad-1")).is_ok());
        assert!(Config::metinden(&temel.replace("{}", "../kotu")).is_err());
        assert!(Config::metinden(&temel.replace("{}", "")).is_err());
        let iki = format!("{0}{0}", temel.replace("{}", "a"));
        assert!(Config::metinden(&iki).is_err(), "aynı ad iki kez");
        assert!(Config::metinden("[[limit]]\nad='a'\ncomm=[]\nhiz='1mbit'").is_err());
        assert!(Config::metinden("[[limit]]\nad='a'\ncomm=['*']\nhiz='1mbit'").is_err());
        assert!(Config::metinden("[[limit]]\nad='a'\ncomm=['x']\nhiz='1bit'").is_err());
    }

    #[test]
    fn oncelik_hedefsiz_reddedilir() {
        let t = "[[oncelik]]\nad='o'\ncomm=['discord']\nhedef=[]\nhiz='1mbit'";
        let e = Config::metinden(t).unwrap_err().to_string();
        assert!(e.contains("hedef boş"), "{e}");
    }
}
