//! Sistemde yapılan her değişikliği günlükten geri alır. Hem normal kapanışta
//! (`Uygulayici::temizle`) hem de çökme sonrası `trafik-polisi temizle` komutunda
//! kullanılan **tek** geri alma yoludur.

use std::{collections::BTreeMap, fs, path::Path};

use tp_cekirdek::{journal::Gunluk, surec::stat_ayristir};

use super::{cgroup, netlink_soket::Soket, proc, qdisc};

#[derive(Debug, Default)]
pub struct Rapor {
    pub tasinan: usize,
    pub silinen_cgroup: usize,
    pub geri_alinan_qdisc: usize,
    pub hatalar: Vec<String>,
}

/// Süreç atalarından birinin kayıtlı özgün cgroup'unu bulur (yoksa kök).
pub fn ozgun_bul(pid: u32, kayit: &BTreeMap<u32, String>) -> String {
    let mut p = pid;
    for _ in 0..32 {
        if let Some(y) = kayit.get(&p) {
            return y.clone();
        }
        let Ok(stat) = fs::read(format!("/proc/{p}/stat")) else {
            break;
        };
        match stat_ayristir(&stat) {
            Some((_, ppid, _)) if ppid > 1 => p = ppid,
            _ => break,
        }
    }
    "/".to_string()
}

/// Bir sürecin şu anki cgroup'u bizim kökümüzün altında mı?
fn bizde_mi(pid: u32, kok_goreli: &str) -> bool {
    proc::cgroup_yolu(pid).is_some_and(|y| y.starts_with(kok_goreli))
}

pub fn calistir(g: &mut Gunluk, kok: &Path, soket: Option<&mut Soket>) -> Rapor {
    let mut r = Rapor::default();
    let kok_goreli = kok
        .strip_prefix(cgroup::CGROUP_MONTAJ)
        .map(|p| format!("/{}", p.display()))
        .unwrap_or_default();
    let kayit = g.kokenler.clone();

    // 1. Günlükte kayıtlı süreçleri özgün cgroup'larına geri taşı.
    for (pid, ozgun) in &kayit {
        if !proc::var_mi(*pid) || !bizde_mi(*pid, &kok_goreli) {
            // ölmüş ya da (PID yeniden kullanımı) bizim cgroup'umuzda değil: dokunma
            g.kokenler.remove(pid);
            continue;
        }
        match cgroup::geri_tasi(*pid, ozgun) {
            Ok(_) => {
                r.tasinan += 1;
                g.kokenler.remove(pid);
            }
            Err(e) => r.hatalar.push(format!("pid {pid} geri taşınamadı: {e}")),
        }
    }

    // 2. Kök altındaki tüm alt cgroup'ları boşalt (çocuk süreçler dahil) ve sil.
    if let Ok(girisler) = fs::read_dir(kok) {
        for giris in girisler.flatten() {
            if !giris.path().is_dir() {
                continue;
            }
            for pid in cgroup::pidler(&giris.path()) {
                let ozgun = ozgun_bul(pid, &kayit);
                if let Err(e) = cgroup::geri_tasi(pid, &ozgun) {
                    r.hatalar
                        .push(format!("pid {pid} (alt süreç) geri taşınamadı: {e}"));
                } else {
                    r.tasinan += 1;
                }
            }
            match cgroup::sil(&giris.path()) {
                Ok(()) => {
                    r.silinen_cgroup += 1;
                    g.siniflar
                        .remove(&giris.file_name().to_string_lossy().to_string());
                }
                Err(e) => r
                    .hatalar
                    .push(format!("{} silinemedi: {e}", giris.path().display())),
            }
        }
    }
    match cgroup::sil(kok) {
        Ok(()) => {
            g.siniflar.clear();
        }
        Err(e) => r.hatalar.push(format!("{} silinemedi: {e}", kok.display())),
    }

    // 3. qdisc'leri geri al.
    if !g.qdiscler.is_empty() {
        let mut yerel;
        let soket: Option<&mut Soket> = match soket {
            Some(s) => Some(s),
            None => match Soket::ac() {
                Ok(s) => {
                    yerel = s;
                    Some(&mut yerel)
                }
                Err(e) => {
                    r.hatalar.push(format!("netlink açılamadı: {e:#}"));
                    None
                }
            },
        };
        if let Some(s) = soket {
            let mut kalan = Vec::new();
            for k in std::mem::take(&mut g.qdiscler) {
                match qdisc::geri_al(s, &k) {
                    Ok(()) => r.geri_alinan_qdisc += 1,
                    Err(e) => {
                        r.hatalar
                            .push(format!("{} qdisc geri alınamadı: {e:#}", k.arayuz));
                        kalan.push(k);
                    }
                }
            }
            g.qdiscler = kalan;
        }
    }
    r
}
