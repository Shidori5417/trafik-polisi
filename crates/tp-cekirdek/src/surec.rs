//! Süreç bilgisi ve /proc ayrıştırıcıları (saf; Windows'ta da derlenir/test edilir).

use std::collections::HashMap;

/// `PF_KTHREAD`: çekirdek iş parçacığı.
const PF_KTHREAD: u64 = 0x0020_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surec {
    pub pid: u32,
    pub ppid: u32,
    pub comm: String,
    /// Çekirdek iş parçacığı mı? (Hiçbir zaman taşınmaz/kısılmaz.)
    pub cekirdek: bool,
}

/// `/proc/<pid>/stat` içeriğinden `(comm, ppid, cekirdek_mi)` çıkarır.
/// `comm` parantez, boşluk ve UTF-8 olmayan bayt içerebilir; son `)` esas alınır.
#[must_use]
pub fn stat_ayristir(stat: &[u8]) -> Option<(String, u32, bool)> {
    let ac = stat.iter().position(|&b| b == b'(')?;
    let kapa = stat.iter().rposition(|&b| b == b')')?;
    if kapa <= ac {
        return None;
    }
    let comm = String::from_utf8_lossy(&stat[ac + 1..kapa]).into_owned();
    let geri = std::str::from_utf8(&stat[kapa + 1..]).ok()?;
    let mut alanlar = geri.split_ascii_whitespace();
    let _durum = alanlar.next()?;
    let ppid: u32 = alanlar.next()?.parse().ok()?;
    // pgrp, session, tty_nr, tpgid, ardından flags
    let flags: u64 = alanlar.nth(4)?.parse().ok()?;
    Some((comm, ppid, flags & PF_KTHREAD != 0))
}

/// `/proc/<pid>/stat` içeriğinden sürecin başlangıç zamanını (alan 22, clock tick) çıkarır.
/// PID yeniden kullanımını ayırt etmek için kullanılır.
#[must_use]
pub fn stat_baslangic_zamani(stat: &[u8]) -> Option<u64> {
    let ac = stat.iter().position(|&b| b == b'(')?;
    let kapa = stat.iter().rposition(|&b| b == b')')?;
    if kapa <= ac {
        return None;
    }
    let geri = std::str::from_utf8(&stat[kapa + 1..]).ok()?;
    // `)` sonrası alan 3 (state) ile başlar; alan 22 (starttime) 19. indekstedir.
    geri.split_ascii_whitespace().nth(19)?.parse().ok()
}

/// `/proc/<pid>/cgroup` içeriğinden cgroup v2 yolunu (`0::/yol`) çıkarır.
#[must_use]
pub fn cgroup_yolu_ayristir(metin: &str) -> Option<String> {
    metin
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(|y| y.trim().to_string())
        .filter(|y| y.starts_with('/'))
}

/// `pid` ve atalarını (en fazla 64 basamak, döngüye karşı korumalı) dolaşır.
pub fn kendisi_ve_atalar<'a>(
    pid: u32,
    harita: &'a HashMap<u32, &'a Surec>,
) -> impl Iterator<Item = &'a Surec> {
    let mut mevcut = harita.get(&pid).copied();
    let mut adim = 0;
    std::iter::from_fn(move || {
        let s = mevcut?;
        adim += 1;
        mevcut = if adim >= 64 || s.ppid == 0 || s.ppid == s.pid {
            None
        } else {
            harita.get(&s.ppid).copied()
        };
        Some(s)
    })
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn stat_basit() {
        let s = b"1234 (discord) S 1 1234 1234 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 100 1 2";
        assert_eq!(stat_ayristir(s), Some(("discord".into(), 1, false)));
    }

    #[test]
    fn stat_zor_comm() {
        let s = b"42 (a) b (x)) R 7 2 3 4 5 4194560 9";
        assert_eq!(stat_ayristir(s), Some(("a) b (x)".into(), 7, false)));
        assert_eq!(stat_ayristir(b"42 (bozuk"), None);
        assert_eq!(stat_ayristir(b"42 (a) R"), None);
    }

    #[test]
    fn stat_cekirdek_is_parcacigi() {
        let s = b"2 (kthreadd) S 0 0 0 0 -1 2129984 0";
        assert_eq!(stat_ayristir(s), Some(("kthreadd".into(), 0, true)));
    }

    #[test]
    fn stat_baslangic_zamani_ayristirilir() {
        let s = b"1234 (discord) S 1 1234 1234 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 987654 1 2";
        assert_eq!(stat_baslangic_zamani(s), Some(987_654));
        let parantezli = b"42 (a) b (x)) R 7 2 3 4 5 4194560 0 0 0 0 0 0 0 0 20 0 1 0 424242 1 2";
        assert_eq!(stat_baslangic_zamani(parantezli), Some(424_242));
        assert_eq!(stat_baslangic_zamani(b"42 (a) R 1 2 3"), None);
        assert_eq!(stat_baslangic_zamani(b"42 (bozuk"), None);
    }

    #[test]
    fn cgroup_yolu() {
        assert_eq!(
            cgroup_yolu_ayristir("0::/user.slice/app-x.scope\n"),
            Some("/user.slice/app-x.scope".into())
        );
        assert_eq!(cgroup_yolu_ayristir("0::/\n"), Some("/".into()));
        assert_eq!(cgroup_yolu_ayristir("12:cpu:/a\n"), None);
        assert_eq!(cgroup_yolu_ayristir(""), None);
    }

    fn s(pid: u32, ppid: u32, comm: &str) -> Surec {
        Surec {
            pid,
            ppid,
            comm: comm.into(),
            cekirdek: false,
        }
    }

    #[test]
    fn atalar_zinciri_ve_dongu_korumasi() {
        let liste = [
            s(1, 0, "init"),
            s(10, 1, "steam"),
            s(11, 10, "helper"),
            s(20, 21, "a"),
            s(21, 20, "b"),
        ];
        let h: HashMap<u32, &Surec> = liste.iter().map(|x| (x.pid, x)).collect();
        let z: Vec<_> = kendisi_ve_atalar(11, &h).map(|x| x.pid).collect();
        assert_eq!(z, [11, 10, 1]);
        assert_eq!(
            kendisi_ve_atalar(20, &h).count(),
            64,
            "döngü sınırlandırılır"
        );
        assert_eq!(kendisi_ve_atalar(999, &h).count(), 0);
    }
}
