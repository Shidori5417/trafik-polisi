//! /proc okuyucuları.

use std::{fs, io, path::Path};

use tp_cekirdek::surec::{Surec, cgroup_yolu_ayristir, stat_ayristir, stat_baslangic_zamani};

/// Tüm süreçlerin anlık görüntüsü. Okuma sırasında ölen süreçler sessizce atlanır.
pub fn surecleri_oku() -> io::Result<Vec<Surec>> {
    let mut liste = Vec::new();
    for giris in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = giris
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = fs::read(giris.path().join("stat")) else {
            continue;
        };
        if let Some((comm, ppid, cekirdek)) = stat_ayristir(&stat) {
            liste.push(Surec {
                pid,
                ppid,
                comm,
                cekirdek,
            });
        }
    }
    Ok(liste)
}

/// Sürecin cgroup v2 yolu (`/user.slice/...`).
pub fn cgroup_yolu(pid: u32) -> Option<String> {
    cgroup_yolu_ayristir(&fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?)
}

pub fn var_mi(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Sürecin `/proc/<pid>/stat` başlangıç zamanı (alan 22, PID yeniden kullanımı için).
pub fn baslangic_zamani(pid: u32) -> Option<u64> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    stat_baslangic_zamani(&stat)
}

pub fn varsayilan_rota_arayuzleri() -> Vec<String> {
    let oku = |p| fs::read_to_string(p).unwrap_or_default();
    let mut kume = tp_cekirdek::rota::ipv4_varsayilan(&oku("/proc/net/route"));
    kume.extend(tp_cekirdek::rota::ipv6_varsayilan(&oku(
        "/proc/net/ipv6_route",
    )));
    kume.into_iter().collect()
}
