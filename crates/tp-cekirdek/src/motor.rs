//! Politika motoru: süreç listesi + kurallar + manuel limitler -> **Plan**.
//!
//! Saf mantıktır (I/O yok, zaman dışarıdan verilir); bu yüzden her platformda
//! birim testlenir. Planı sisteme uygulamak `linux::uygulayici` işidir.
//!
//! Öncelik durum makinesi (kural başına):
//!
//! ```text
//!            öncelikli süreç görüldü
//!   Normal ───────────────────────────▶ Aktif ──┐ (görüldükçe son_gorulme tazelenir)
//!      ▲                                  │     │
//!      └──────────────────────────────────┘ ◀───┘
//!        son görülmeden beri >= çıkış gecikmesi
//! ```

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    config::{Config, desenler},
    eslesme::{Desen, herhangi},
    hiz,
    surec::{Surec, kendisi_ve_atalar},
};

/// Platform ve sürüm bağımsız kısa kararlı özet (64-bit FNV-1a -> 32-bit katlama).
fn kisa_ozet(girdi: &str) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in girdi.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    ((h >> 32) ^ h) as u32
}

/// Manuel limitin hedefi: tek bir PID ya da süreç adı.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hedef {
    Pid(u32),
    Comm(String),
}

impl Hedef {
    /// Yalnızca rakamlardan oluşuyorsa PID, değilse süreç adı.
    #[must_use]
    pub fn ayristir(s: &str) -> Self {
        let s = s.trim();
        match s.parse::<u32>() {
            Ok(pid) if pid > 0 => Self::Pid(pid),
            _ => Self::Comm(s.to_string()),
        }
    }

    /// Sınıf (cgroup) adında kullanılan güvenli ve çakışmasız etiket.
    #[must_use]
    pub fn etiket(&self) -> String {
        match self {
            Self::Pid(p) => format!("manuel-pid-{p}"),
            Self::Comm(c) => {
                let temiz: String = c
                    .chars()
                    .take(30)
                    .map(|ch| {
                        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                            ch.to_ascii_lowercase()
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let ozet = kisa_ozet(c);
                if temiz.is_empty() {
                    format!("manuel-comm-{ozet:08x}")
                } else {
                    format!("manuel-comm-{temiz}-{ozet:08x}")
                }
            }
        }
    }
}

impl std::fmt::Display for Hedef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pid(p) => write!(f, "pid {p}"),
            Self::Comm(c) => write!(f, "{c}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManuelLimit {
    pub hedef: Hedef,
    pub hiz_bayt_sn: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinifPlani {
    pub hiz_bayt_sn: u64,
    /// İnsan okunur kaynak: "yapılandırma limit 'torrent'", "öncelik 'oyun-modu' aktif", "manuel".
    pub neden: String,
}

/// Motorun çıktısı: hangi sınıf hangi hızda, hangi PID hangi sınıfta.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub siniflar: BTreeMap<String, SinifPlani>,
    pub atamalar: BTreeMap<u32, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OncelikDurumu {
    pub ad: String,
    pub aktif: bool,
}

struct SabitLimit {
    sinif: String,
    ad: String,
    desenler: Vec<Desen>,
    hiz: u64,
}

struct OncelikKural {
    sinif: String,
    ad: String,
    tetik: Vec<Desen>,
    hedef: Vec<Desen>,
    hiz: u64,
    aktif: bool,
    son_gorulme: Duration,
}

pub struct Motor {
    sabit: Vec<SabitLimit>,
    oncelik: Vec<OncelikKural>,
    manuel: Vec<ManuelLimit>,
    alt_surecler: bool,
    cikis_gecikmesi: Duration,
    /// Asla taşınmayacak PID'ler (daemon'un kendisi).
    muaf: HashSet<u32>,
}

impl Motor {
    #[must_use]
    pub fn yeni(config: &Config, muaf: impl IntoIterator<Item = u32>) -> Self {
        let mut m = Self {
            sabit: Vec::new(),
            oncelik: Vec::new(),
            manuel: Vec::new(),
            alt_surecler: true,
            cikis_gecikmesi: Duration::ZERO,
            muaf: muaf.into_iter().collect(),
        };
        m.yapilandir(config);
        m
    }

    /// Yapılandırmayı (yeniden) yükler. Manuel limitler ve aynı adlı öncelik
    /// kurallarının durumu korunur (sıcak yeniden yükleme).
    pub fn yapilandir(&mut self, config: &Config) {
        let eski: HashMap<String, (bool, Duration)> = self
            .oncelik
            .iter()
            .map(|o| (o.ad.clone(), (o.aktif, o.son_gorulme)))
            .collect();
        self.alt_surecler = config.genel.alt_surecler;
        self.cikis_gecikmesi = Duration::from_secs(config.genel.oncelik_cikis_gecikmesi_sn);
        self.sabit = config
            .limit
            .iter()
            .map(|l| SabitLimit {
                sinif: format!("limit-{}", l.ad),
                ad: l.ad.clone(),
                desenler: desenler(&l.comm),
                hiz: l.hiz,
            })
            .collect();
        self.oncelik = config
            .oncelik
            .iter()
            .map(|o| {
                let (aktif, son_gorulme) =
                    eski.get(&o.ad).copied().unwrap_or((false, Duration::ZERO));
                OncelikKural {
                    sinif: format!("oncelik-{}", o.ad),
                    ad: o.ad.clone(),
                    tetik: desenler(&o.comm),
                    hedef: desenler(&o.hedef),
                    hiz: o.hiz,
                    aktif,
                    son_gorulme,
                }
            })
            .collect();
    }

    /// Manuel limit ekler; aynı hedef varsa hızını günceller.
    pub fn manuel_ekle(&mut self, hedef: Hedef, hiz_bayt_sn: u64) {
        if let Some(m) = self.manuel.iter_mut().find(|m| m.hedef == hedef) {
            m.hiz_bayt_sn = hiz_bayt_sn;
        } else {
            self.manuel.push(ManuelLimit { hedef, hiz_bayt_sn });
        }
    }

    /// `None` = tüm manuel limitler. Kaldırılan sayısını döndürür.
    pub fn manuel_kaldir(&mut self, hedef: Option<&Hedef>) -> usize {
        let once = self.manuel.len();
        match hedef {
            None => self.manuel.clear(),
            Some(h) => self.manuel.retain(|m| &m.hedef != h),
        }
        once - self.manuel.len()
    }

    #[must_use]
    pub fn manuel_limitler(&self) -> &[ManuelLimit] {
        &self.manuel
    }

    #[must_use]
    pub fn oncelik_durumlari(&self) -> Vec<OncelikDurumu> {
        self.oncelik
            .iter()
            .map(|o| OncelikDurumu {
                ad: o.ad.clone(),
                aktif: o.aktif,
            })
            .collect()
    }

    fn zincirde_eslesir(
        &self,
        pid: u32,
        harita: &HashMap<u32, &Surec>,
        eslesen: impl Fn(&Surec) -> bool,
    ) -> bool {
        if self.alt_surecler {
            kendisi_ve_atalar(pid, harita).any(|s| s.pid > 1 && eslesen(s))
        } else {
            harita.get(&pid).is_some_and(|s| eslesen(s))
        }
    }

    /// Bir tur: öncelik durumlarını ilerletir ve yeni planı üretir.
    pub fn hesapla(&mut self, simdi: Duration, surecler: &[Surec]) -> Plan {
        let harita: HashMap<u32, &Surec> = surecler.iter().map(|s| (s.pid, s)).collect();

        for o in &mut self.oncelik {
            let var = surecler
                .iter()
                .any(|s| !s.cekirdek && herhangi(&o.tetik, &s.comm));
            if var {
                o.aktif = true;
                o.son_gorulme = simdi;
            } else if o.aktif && simdi.saturating_sub(o.son_gorulme) >= self.cikis_gecikmesi {
                o.aktif = false;
            }
        }

        let mut plan = Plan::default();
        for s in surecler {
            if s.cekirdek || s.pid <= 1 || self.muaf.contains(&s.pid) {
                continue;
            }
            // (hız, sınıf adı, neden): en düşük hız kazanır, eşitlikte ad sırası.
            let mut en: Option<(u64, String, String)> = None;
            let mut aday = |hiz: u64, sinif: &str, neden: String| {
                let daha_iyi = match &en {
                    None => true,
                    Some((h, c, _)) => (hiz, sinif) < (*h, c.as_str()),
                };
                if daha_iyi {
                    en = Some((hiz, sinif.to_string(), neden));
                }
            };

            for l in &self.sabit {
                if self.zincirde_eslesir(s.pid, &harita, |x| herhangi(&l.desenler, &x.comm)) {
                    aday(l.hiz, &l.sinif, format!("yapılandırma: limit '{}'", l.ad));
                }
            }
            for o in self.oncelik.iter().filter(|o| o.aktif) {
                // Öncelikli sürecin kendisi, kendi kuralının hedefi olsa bile kısılmaz.
                if herhangi(&o.tetik, &s.comm) {
                    continue;
                }
                if self.zincirde_eslesir(s.pid, &harita, |x| herhangi(&o.hedef, &x.comm)) {
                    aday(o.hiz, &o.sinif, format!("öncelik '{}' aktif", o.ad));
                }
            }
            for m in &self.manuel {
                let esle = |x: &Surec| match &m.hedef {
                    Hedef::Pid(p) => x.pid == *p,
                    Hedef::Comm(c) => Desen::yeni(c).eslesir(&x.comm),
                };
                if self.zincirde_eslesir(s.pid, &harita, esle) {
                    aday(m.hiz_bayt_sn, &m.hedef.etiket(), "manuel".to_string());
                }
            }

            if let Some((hiz, sinif, neden)) = en {
                plan.siniflar.entry(sinif.clone()).or_insert(SinifPlani {
                    hiz_bayt_sn: hiz,
                    neden,
                });
                plan.atamalar.insert(s.pid, sinif);
            }
        }
        plan
    }
}

/// Sınıf özetini insan okunur yazıya çevirir (durum çıktısı için).
#[must_use]
pub fn sinif_ozeti(ad: &str, p: &SinifPlani) -> String {
    format!("{ad} @ {} ({})", hiz::bicimle(p.hiz_bayt_sn), p.neden)
}

#[cfg(test)]
mod testler {
    use super::*;

    fn s(pid: u32, ppid: u32, comm: &str) -> Surec {
        Surec {
            pid,
            ppid,
            comm: comm.into(),
            cekirdek: false,
        }
    }

    fn sn(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn cfg(t: &str) -> Config {
        Config::metinden(t).unwrap()
    }

    const OYUN: &str = r#"
        [genel]
        oncelik_cikis_gecikmesi_sn = 5
        [[oncelik]]
        ad = "oyun"
        comm = ["Discord", "steam_app_*"]
        hedef = ["pacman", "qbittorrent"]
        hiz = "1mbit"
    "#;

    #[test]
    fn oncelik_yokken_plan_bos() {
        let mut m = Motor::yeni(&cfg(OYUN), []);
        let p = m.hesapla(sn(0), &[s(100, 1, "pacman"), s(101, 1, "bash")]);
        assert_eq!(p, Plan::default());
        assert_eq!(
            m.oncelik_durumlari()[0],
            OncelikDurumu {
                ad: "oyun".into(),
                aktif: false
            }
        );
    }

    #[test]
    fn oncelik_acilinca_hedefler_kisilir_kapaninca_gecikmeyle_kalkar() {
        let mut m = Motor::yeni(&cfg(OYUN), []);
        let hedef = s(100, 1, "pacman");
        let diger = s(101, 1, "firefox");
        let discord = s(200, 1, "Discord");

        let p = m.hesapla(sn(10), &[hedef.clone(), diger.clone(), discord.clone()]);
        assert_eq!(
            p.atamalar.get(&100).map(String::as_str),
            Some("oncelik-oyun")
        );
        assert!(
            !p.atamalar.contains_key(&101),
            "listede olmayan süreç dokunulmaz"
        );
        assert!(!p.atamalar.contains_key(&200), "öncelikli süreç kısılmaz");
        assert_eq!(p.siniflar["oncelik-oyun"].hiz_bayt_sn, 125_000);

        // Discord kapandı ama gecikme dolmadı: limit sürer.
        let p = m.hesapla(sn(12), &[hedef.clone(), diger.clone()]);
        assert!(p.atamalar.contains_key(&100));
        // Gecikme doldu (10 + 5): limit kalkar.
        let p = m.hesapla(sn(15), &[hedef.clone(), diger]);
        assert_eq!(p, Plan::default());
        // Yeniden açılınca tekrar aktif.
        let p = m.hesapla(sn(20), &[hedef, discord]);
        assert!(p.atamalar.contains_key(&100));
    }

    #[test]
    fn joker_tetikleyici() {
        let mut m = Motor::yeni(&cfg(OYUN), []);
        let p = m.hesapla(
            sn(0),
            &[
                s(1, 0, "init"),
                s(300, 1, "steam_app_730"),
                s(100, 1, "qbittorrent"),
            ],
        );
        assert!(p.atamalar.contains_key(&100));
    }

    #[test]
    fn sabit_limit_ve_en_dusuk_hiz_kazanir() {
        let c = cfg(r#"
            [[limit]]
            ad = "indirici"
            comm = ["steam"]
            hiz = "4mbit"
            [[oncelik]]
            ad = "oyun"
            comm = ["Discord"]
            hedef = ["steam"]
            hiz = "1mbit"
        "#);
        let mut m = Motor::yeni(&c, []);
        let p = m.hesapla(sn(0), &[s(10, 1, "steam")]);
        assert_eq!(p.atamalar[&10], "limit-indirici");
        let p = m.hesapla(sn(1), &[s(10, 1, "steam"), s(11, 1, "discord")]);
        assert_eq!(p.atamalar[&10], "oncelik-oyun", "daha düşük hız kazanır");
        assert_eq!(p.siniflar.len(), 1);
    }

    #[test]
    fn alt_surecler_atalarindan_kuralı_miras_alir() {
        let c = cfg(r#"
            [[limit]]
            ad = "s"
            comm = ["steam"]
            hiz = "2mbit"
        "#);
        let liste = [
            s(1, 0, "systemd"),
            s(10, 1, "steam"),
            s(11, 10, "steamwebhelper"),
            s(12, 11, "x"),
            s(50, 1, "other"),
        ];
        let mut m = Motor::yeni(&c, []);
        let p = m.hesapla(sn(0), &liste);
        assert_eq!(p.atamalar.keys().copied().collect::<Vec<_>>(), [10, 11, 12]);

        let mut c2 = c.clone();
        c2.genel.alt_surecler = false;
        m.yapilandir(&c2);
        let p = m.hesapla(sn(1), &liste);
        assert_eq!(p.atamalar.keys().copied().collect::<Vec<_>>(), [10]);
    }

    #[test]
    fn oncelikli_surec_kendi_kuralinin_hedefi_olsa_da_kisilmaz() {
        let c = cfg(r#"
            [[oncelik]]
            ad = "o"
            comm = ["steam_app_*"]
            hedef = ["steam"]
            hiz = "1mbit"
        "#);
        // oyun, steam'in çocuğu; steam ataları arasında olduğu için normalde kısılırdı.
        let liste = [
            s(10, 1, "steam"),
            s(11, 10, "steam_app_730"),
            s(12, 10, "steamwebhelper"),
        ];
        let mut m = Motor::yeni(&c, []);
        let p = m.hesapla(sn(0), &liste);
        assert!(p.atamalar.contains_key(&10));
        assert!(p.atamalar.contains_key(&12));
        assert!(!p.atamalar.contains_key(&11), "oyunun kendisi muaf");
    }

    #[test]
    fn korunan_surecler_asla_atanmaz() {
        let c = cfg(
            "[[limit]]\nad='a'\ncomm=['kthreadd','systemd','trafik-polisi','bash']\nhiz='1mbit'",
        );
        let mut kt = s(2, 0, "kthreadd");
        kt.cekirdek = true;
        let liste = [
            s(1, 0, "systemd"),
            kt,
            s(500, 1, "trafik-polisi"),
            s(600, 1, "bash"),
        ];
        let mut m = Motor::yeni(&c, [500]);
        let p = m.hesapla(sn(0), &liste);
        assert_eq!(p.atamalar.keys().copied().collect::<Vec<_>>(), [600]);
    }

    #[test]
    fn manuel_limit_ekle_guncelle_kaldir() {
        let mut m = Motor::yeni(&Config::default(), []);
        let liste = [s(10, 1, "steam"), s(11, 1, "curl")];
        m.manuel_ekle(Hedef::ayristir("steam"), 100_000);
        m.manuel_ekle(Hedef::ayristir("11"), 50_000);
        let p = m.hesapla(sn(0), &liste);
        assert_eq!(p.atamalar[&10], Hedef::Comm("steam".into()).etiket());
        assert!(p.atamalar[&10].starts_with("manuel-comm-steam-"));
        assert_eq!(p.atamalar[&11], "manuel-pid-11");
        assert_eq!(p.siniflar["manuel-pid-11"].hiz_bayt_sn, 50_000);

        m.manuel_ekle(Hedef::Comm("STEAM".into()), 1);
        assert_eq!(
            m.manuel_limitler().len(),
            3,
            "büyük/küçük harf farklı hedef sayılır"
        );
        m.manuel_ekle(Hedef::Comm("steam".into()), 200_000);
        assert_eq!(m.manuel_limitler().len(), 3, "aynı hedef güncellenir");

        assert_eq!(m.manuel_kaldir(Some(&Hedef::Pid(11))), 1);
        assert_eq!(m.manuel_kaldir(Some(&Hedef::Pid(11))), 0);
        assert_eq!(m.manuel_kaldir(None), 2);
        assert_eq!(m.hesapla(sn(1), &liste), Plan::default());
    }

    #[test]
    fn hedef_ayristirma_ve_etiket() {
        assert_eq!(Hedef::ayristir("1234"), Hedef::Pid(1234));
        assert_eq!(Hedef::ayristir("0"), Hedef::Comm("0".into()));
        assert_eq!(Hedef::ayristir("steam"), Hedef::Comm("steam".into()));
        let web = Hedef::Comm("Web Content/x".into()).etiket();
        assert!(web.starts_with("manuel-comm-web_content_x-"));
        assert_eq!(web, Hedef::Comm("Web Content/x".into()).etiket());
    }

    #[test]
    fn manuel_etiket_cakismaz_ve_guvenli_cgroup_adidir() {
        let uzun_a = format!("{}1", "a".repeat(30));
        let uzun_b = format!("{}2", "a".repeat(30));
        let hedefler = [
            Hedef::Comm("a b".into()),
            Hedef::Comm("a_b".into()),
            Hedef::Comm("a/b".into()),
            Hedef::Comm("steam".into()),
            Hedef::Comm("STEAM".into()),
            Hedef::Comm(uzun_a),
            Hedef::Comm(uzun_b),
            Hedef::Comm(String::new()),
            Hedef::Comm("..".into()),
        ];
        let mut gorulen = HashSet::new();
        for h in &hedefler {
            let e = h.etiket();
            assert!(e.starts_with("manuel-comm-"), "beklenmeyen önek: {e}");
            assert!(
                e.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'-'
                    || b == b'_'),
                "cgroup için güvensiz karakter: {e}"
            );
            assert!(!e.contains(".."), "path traversal içeremez: {e}");
            assert!(e.len() <= 64, "beklenenden uzun etiket: {e}");
            assert!(gorulen.insert(e.clone()), "çakışan etiket: {e} ({h:?})");
        }
    }

    #[test]
    fn benzer_manuel_hedefler_ayri_sinif_ve_hiz_alir() {
        let mut m = Motor::yeni(&Config::default(), []);
        m.manuel_ekle(Hedef::Comm("a b".into()), 125_000);
        m.manuel_ekle(Hedef::Comm("a_b".into()), 625_000);

        for liste in [
            [s(10, 1, "a b"), s(11, 1, "a_b")],
            [s(11, 1, "a_b"), s(10, 1, "a b")],
        ] {
            let p = m.hesapla(sn(0), &liste);
            let s10 = &p.atamalar[&10];
            let s11 = &p.atamalar[&11];
            assert_ne!(s10, s11, "iki hedef farklı sınıflara düşmeli");
            assert_eq!(p.siniflar.len(), 2);
            assert_eq!(p.siniflar[s10].hiz_bayt_sn, 125_000);
            assert_eq!(p.siniflar[s11].hiz_bayt_sn, 625_000);
        }
    }

    #[test]
    fn sicak_yeniden_yukleme_durumu_korur() {
        let mut m = Motor::yeni(&cfg(OYUN), []);
        let _ = m.hesapla(sn(0), &[s(200, 1, "Discord")]);
        assert!(m.oncelik_durumlari()[0].aktif);
        m.manuel_ekle(Hedef::Pid(5), 10_000);
        m.yapilandir(&cfg(OYUN));
        assert!(m.oncelik_durumlari()[0].aktif);
        assert_eq!(m.manuel_limitler().len(), 1);
        // kural kaldırılırsa durum da kalkar
        m.yapilandir(&Config::default());
        assert!(m.oncelik_durumlari().is_empty());
    }
}
