//! Kalıcı değişiklik günlüğü (`/run/trafik-polisi/gunluk.json`).
//!
//! Daemon sistemde ne değiştirdiyse (taşıdığı süreçlerin özgün cgroup'ları, değiştirdiği
//! qdisc'ler, oluşturduğu cgroup'lar) buraya yazar. Daemon çökerse `trafik-polisi temizle`
//! bu günlükten her şeyi eski haline getirir.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const GUNLUK_YOLU: &str = "/run/trafik-polisi/gunluk.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QdiscKaydi {
    pub arayuz: String,
    pub ifindex: i32,
    /// Biz fq kurmadan önceki kök qdisc türü (`noqueue`, `fq_codel`, `mq`, ...).
    pub onceki: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gunluk {
    pub daemon_pid: u32,
    pub cgroup_kok: String,
    /// Yönetilen cgroup adları (kök altındaki dizinler).
    pub siniflar: BTreeSet<String>,
    /// Taşınan PID -> özgün cgroup yolu (`/user.slice/...`).
    pub kokenler: BTreeMap<u32, String>,
    pub qdiscler: Vec<QdiscKaydi>,
}

impl Gunluk {
    pub fn bos_mu(&self) -> bool {
        self.siniflar.is_empty() && self.kokenler.is_empty() && self.qdiscler.is_empty()
    }

    /// Atomik yazma: geçici dosya + rename, izinler 0600.
    pub fn yaz(&self, yol: &Path) -> Result<()> {
        if let Some(dizin) = yol.parent() {
            fs::create_dir_all(dizin)
                .with_context(|| format!("{} oluşturulamadı", dizin.display()))?;
        }
        let gecici = yol.with_extension("json.tmp");
        {
            let mut f = fs::OpenOptions::new();
            f.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut f, 0o600);
            let mut f = f
                .open(&gecici)
                .with_context(|| format!("{} açılamadı", gecici.display()))?;
            f.write_all(&serde_json::to_vec_pretty(self)?)?;
            f.sync_all()?;
        }
        fs::rename(&gecici, yol).context("günlük yeniden adlandırılamadı")?;
        Ok(())
    }

    /// Dosya yoksa `None`.
    pub fn oku(yol: &Path) -> Result<Option<Self>> {
        match fs::read(yol) {
            Ok(b) => Ok(Some(serde_json::from_slice(&b).context("günlük bozuk")?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("{} okunamadı", yol.display())),
        }
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn yaz_oku_ve_yoksa_none() {
        let dizin = std::env::temp_dir().join(format!("tp-gunluk-test-{}", std::process::id()));
        let yol = dizin.join("alt/gunluk.json");
        assert_eq!(Gunluk::oku(&yol).unwrap(), None);
        let mut g = Gunluk {
            daemon_pid: 7,
            cgroup_kok: "/sys/fs/cgroup/tp".into(),
            ..Default::default()
        };
        assert!(g.bos_mu());
        g.siniflar.insert("limit-a".into());
        g.siniflar
            .insert(crate::motor::Hedef::Comm("a b".into()).etiket());
        g.siniflar
            .insert(crate::motor::Hedef::Comm("a_b".into()).etiket());
        assert_eq!(g.siniflar.len(), 3);
        g.kokenler.insert(10, "/user.slice/x.scope".into());
        g.qdiscler.push(QdiscKaydi {
            arayuz: "eth0".into(),
            ifindex: 2,
            onceki: "mq".into(),
        });
        assert!(!g.bos_mu());
        g.yaz(&yol).unwrap();
        assert_eq!(Gunluk::oku(&yol).unwrap(), Some(g));
        assert!(!yol.with_extension("json.tmp").exists());
        std::fs::write(&yol, b"{bozuk").unwrap();
        assert!(Gunluk::oku(&yol).is_err());
        let _ = std::fs::remove_dir_all(dizin);
    }
}
