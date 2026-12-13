//! eBPF programı ile kullanıcı alanı arasında paylaşılan veri düzeni ve
//! **saf** EDT (Earliest Departure Time) zamanlama mantığı.
//!
//! `no_std` olduğu için aynı kod hem çekirdekteki `cgroup_skb` programında
//! hem de Windows/Linux birim testlerinde çalışır. Böylece zamanlama
//! hesabı çekirdeğe yüklenmeden doğrulanabilir; eBPF tarafı yalnızca ince
//! bir yapıştırıcı olarak kalır.
#![no_std]

/// Aynı anda yönetilebilecek en fazla sınıf (cgroup) sayısı.
pub const MAKS_SINIF: u32 = 256;

/// Bir paketin gönderimi bu süreden daha fazla ertelenecekse düşürülür.
/// (Cilium Bandwidth Manager varsayılanıyla aynı: 2 sn.)
pub const VARSAYILAN_UFUK_NS: u64 = 2_000_000_000;

const NS_SANIYE: u64 = 1_000_000_000;

/// `cgroup_skb` programının dönüş değerleri.
pub mod donus {
    /// Paketi geçir.
    pub const GEC: i32 = 1;
    /// Paketi sessizce düşür ve gönderene "ağ tıkanıklığı" (NET_XMIT_CN) bildir.
    /// 0 döndürmek `sendto()`'ya EPERM verirdi; 2 ise UDP uygulamalarını bozmaz
    /// ve TCP'yi tıkanıklık olarak yorumlatır.
    pub const DUSUR: i32 = 2;
}

/// Bir cgroup sınıfı için hız ayarı ve pacing durumu.
///
/// Kullanıcı alanı `hiz_bayt_sn` ve `ufuk_ns` alanlarını yazar, `sonraki_ns`
/// alanını eBPF programı günceller (kullanıcı alanı 0 yazarsa "şimdi" sayılır).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Sinif {
    /// Saniyedeki izin verilen bayt (IP paket uzunluğuyla ölçülür).
    pub hiz_bayt_sn: u64,
    /// Sıradaki paketin en erken çıkış zamanı (CLOCK_MONOTONIC, ns).
    pub sonraki_ns: u64,
    /// Bundan daha uzun süre ertelenecek paket düşürülür.
    pub ufuk_ns: u64,
}

/// CPU başına istatistik sayaçları (yalnızca gösterim içindir).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Sayac {
    pub gecen_bayt: u64,
    pub gecen_paket: u64,
    pub ertelenen_paket: u64,
    pub dusen_paket: u64,
}

/// Bir paket için zamanlama kararı.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Karar {
    /// Paketi `cikis_ns` anında bırak. `cikis_ns <= simdi` ise bekleme yoktur.
    Gec { cikis_ns: u64 },
    /// Paketi düşür (ufuk aşıldı).
    Dusur,
}

/// Tek bir paketin çıkış zamanını hesaplar ve sınıfın durumunu ilerletir.
///
/// Mantık: paket, sınıfın "hat boşalma" zamanı (`sonraki_ns`) ile şimdinin
/// büyüğünde çıkar; hat ardından `uzunluk / hız` kadar meşgul sayılır. Bu,
/// hızın üzerinde gelen trafiği kuyrukta (fq) bekletir, altındaki trafiğe
/// dokunmaz. Hız 0 ise 1 bayt/sn kabul edilir (sıfıra bölme yok).
#[must_use]
pub fn zamanla(sinif: &mut Sinif, simdi_ns: u64, uzunluk: u32) -> Karar {
    let hiz = if sinif.hiz_bayt_sn == 0 {
        1
    } else {
        sinif.hiz_bayt_sn
    };
    let baslangic = if sinif.sonraki_ns > simdi_ns {
        sinif.sonraki_ns
    } else {
        simdi_ns
    };
    if baslangic - simdi_ns > sinif.ufuk_ns {
        return Karar::Dusur;
    }
    let sure = (uzunluk as u64).saturating_mul(NS_SANIYE) / hiz;
    sinif.sonraki_ns = baslangic.saturating_add(sure);
    Karar::Gec {
        cikis_ns: baslangic,
    }
}

/// Süreç başına TCP/UDP sayaçları (trafikci'den taşındı; `izle` TUI'si kullanır).
pub mod sayac {
    /// Kimlik, yeniden kullanılan PID'lerin sayaçlarını ayırır.
    #[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    #[repr(C)]
    pub struct ProcessKey {
        pub cgroup_id: u64,
        pub start_boottime_ns: u64,
        pub pid: u32,
        #[cfg_attr(feature = "serde", serde(skip))]
        pub reserved: u32,
    }

    /// CPU başına sayaç ve süreç etiketi.
    #[derive(Clone, Copy, Debug, Default)]
    #[repr(C)]
    pub struct Traffic {
        pub rx_bytes: u64,
        pub tx_bytes: u64,
        pub last_seen_ns: u64,
        pub comm: [u8; 16],
    }

    #[cfg(feature = "user")]
    // SAFETY: repr(C), yalnızca tamsayı alanları ve açık dolgu.
    unsafe impl aya::Pod for ProcessKey {}

    #[cfg(feature = "user")]
    // SAFETY: repr(C), dolgusuz ve bit deseni kısıtı olmayan alanlar.
    unsafe impl aya::Pod for Traffic {}

    /// LRU tablosundaki en fazla süreç ve cgroup çifti sayısı.
    pub const MAX_PROCESSES: u32 = 8192;
}

#[cfg(feature = "user")]
// SAFETY: repr(C), yalnızca u64 alanları, dolgu yok.
unsafe impl aya::Pod for Sinif {}

#[cfg(feature = "user")]
// SAFETY: repr(C), yalnızca u64 alanları, dolgu yok.
unsafe impl aya::Pod for Sayac {}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod testler {
    use super::*;

    fn sinif(hiz: u64) -> Sinif {
        Sinif {
            hiz_bayt_sn: hiz,
            sonraki_ns: 0,
            ufuk_ns: VARSAYILAN_UFUK_NS,
        }
    }

    #[test]
    fn bos_hatta_ilk_paket_beklemez() {
        let mut s = sinif(1_000_000);
        assert_eq!(zamanla(&mut s, 5_000, 1500), Karar::Gec { cikis_ns: 5_000 });
        // 1500 B @ 1 MB/s = 1.5 ms
        assert_eq!(s.sonraki_ns, 5_000 + 1_500_000);
    }

    #[test]
    fn ardisik_paketler_hiza_gore_aralanir() {
        let mut s = sinif(1_000_000);
        let t0 = 10_000_000;
        let k1 = zamanla(&mut s, t0, 1000);
        let k2 = zamanla(&mut s, t0, 1000);
        let k3 = zamanla(&mut s, t0, 1000);
        assert_eq!(k1, Karar::Gec { cikis_ns: t0 });
        assert_eq!(
            k2,
            Karar::Gec {
                cikis_ns: t0 + 1_000_000
            }
        );
        assert_eq!(
            k3,
            Karar::Gec {
                cikis_ns: t0 + 2_000_000
            }
        );
    }

    #[test]
    fn hatta_bosluk_olursa_birikmis_kredi_yok() {
        let mut s = sinif(1_000_000);
        let _ = zamanla(&mut s, 0, 1000);
        // 10 sn sonra: hat çoktan boşalmış, patlama kredisi birikmez.
        let k = zamanla(&mut s, 10_000_000_000, 1000);
        assert_eq!(
            k,
            Karar::Gec {
                cikis_ns: 10_000_000_000
            }
        );
        assert_eq!(s.sonraki_ns, 10_000_000_000 + 1_000_000);
    }

    #[test]
    fn ufuk_asilirsa_duser_ve_durum_degismez() {
        let mut s = sinif(1000); // 1 kB/sn
        s.ufuk_ns = 1_000_000_000; // 1 sn
        let mut dustu = false;
        let mut onceki;
        for _ in 0..10 {
            onceki = s;
            if zamanla(&mut s, 0, 1000) == Karar::Dusur {
                dustu = true;
                assert_eq!(s, onceki, "düşen paket durumu ilerletmemeli");
                break;
            }
        }
        assert!(dustu);
    }

    #[test]
    fn sifir_hiz_sifira_bolmez() {
        let mut s = sinif(0);
        let _ = zamanla(&mut s, 0, 100);
        assert_eq!(s.sonraki_ns, 100 * NS_SANIYE);
    }

    #[test]
    fn dev_paket_tasmaz() {
        let mut s = sinif(1);
        s.ufuk_ns = u64::MAX;
        let _ = zamanla(&mut s, u64::MAX / 2, u32::MAX);
        assert!(s.sonraki_ns >= u64::MAX / 2);
    }

    /// Uzun vadeli verim, hedef hıza (±%1) yakınsamalı.
    fn verim_olc(hiz: u64, paket: u32, gelis_araligi_ns: u64, sure_ns: u64) -> f64 {
        let mut s = sinif(hiz);
        s.ufuk_ns = u64::MAX;
        let mut simdi = 0;
        let mut son_cikis = 0;
        let mut bayt = 0u64;
        while simdi < sure_ns {
            if let Karar::Gec { cikis_ns } = zamanla(&mut s, simdi, paket) {
                son_cikis = cikis_ns;
                bayt += u64::from(paket);
            }
            simdi += gelis_araligi_ns;
        }
        bayt as f64 / (son_cikis as f64 / 1e9)
    }

    #[test]
    fn hizin_ustunde_gelen_trafik_hedef_hiza_yakinsar() {
        // 1500 B her 10 µs = 150 MB/sn gelen yük, hedef 1 MB/sn.
        let v = verim_olc(1_000_000, 1500, 10_000, 5_000_000_000);
        assert!((v - 1_000_000.0).abs() / 1_000_000.0 < 0.01, "verim {v}");
    }

    #[test]
    fn hizin_altindaki_trafik_olduğu_gibi_gecer() {
        // 1500 B her 3 ms = 0.5 MB/sn, hedef 1 MB/sn: hiç gecikme olmamalı.
        let mut s = sinif(1_000_000);
        let mut simdi = 0;
        for _ in 0..1000 {
            assert_eq!(
                zamanla(&mut s, simdi, 1500),
                Karar::Gec { cikis_ns: simdi }
            );
            simdi += 3_000_000;
        }
    }
}
