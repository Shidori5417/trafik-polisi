//! `trafik-polisi calistir`: politika döngüsü, IPC sunucusu ve temiz kapanış.

use std::{
    fs,
    io::{self, BufReader},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, bail};
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    flag,
};
use tp_cekirdek::{
    config::{Config, VARSAYILAN_YOL},
    eslesme::Desen,
    hiz,
    ipc::{self, DurumRaporu, Istek, ManuelRapor, Yanit},
    journal::{GUNLUK_YOLU, Gunluk},
    motor::{Hedef, Motor},
    surec::Surec,
};

use super::{
    geri_al, proc,
    uygulayici::{Ayar, Uygulayici},
};

fn root_mu() -> bool {
    // SAFETY: argümansız, her zaman başarılı olan sistem çağrısı.
    unsafe { libc::geteuid() == 0 }
}

/// Yapılandırmayı okur: açık yol > `/etc/trafik-polisi/config.toml` > varsayılanlar.
pub fn config_yukle(acik: Option<&Path>) -> Result<(Config, Option<PathBuf>)> {
    if let Some(y) = acik {
        return Ok((Config::dosyadan(y)?, Some(y.to_path_buf())));
    }
    let varsayilan = Path::new(VARSAYILAN_YOL);
    if varsayilan.exists() {
        return Ok((
            Config::dosyadan(varsayilan)?,
            Some(varsayilan.to_path_buf()),
        ));
    }
    Ok((Config::default(), None))
}

fn degisim_zamani(yol: &Option<PathBuf>) -> Option<SystemTime> {
    fs::metadata(yol.as_ref()?).ok()?.modified().ok()
}

/// Önceki oturumdan kalan değişiklikleri (çökme) geri alır. Başka bir daemon çalışıyorsa hata verir.
pub fn artik_temizle(kok_varsayilan: &Path) -> Result<bool> {
    let yol = Path::new(GUNLUK_YOLU);
    let Some(mut g) = Gunluk::oku(yol)? else {
        // Günlük yok ama kök dizin kalmış olabilir (günlükten önce çökmüş).
        if kok_varsayilan.exists() {
            let mut bos = Gunluk::default();
            let r = geri_al::calistir(&mut bos, kok_varsayilan, None);
            for h in &r.hatalar {
                log::warn!("temizlik: {h}");
            }
            return Ok(r.silinen_cgroup > 0 || r.tasinan > 0);
        }
        return Ok(false);
    };
    if g.daemon_pid != std::process::id() && proc::var_mi(g.daemon_pid) {
        let comm = fs::read_to_string(format!("/proc/{}/comm", g.daemon_pid)).unwrap_or_default();
        if comm.trim() == "trafik-polisi" {
            bail!(
                "başka bir trafik-polisi daemon'u çalışıyor (pid {}). Önce `trafik-polisi dur` deyin",
                g.daemon_pid
            );
        }
    }
    let kok = if g.cgroup_kok.is_empty() {
        kok_varsayilan.to_path_buf()
    } else {
        PathBuf::from(&g.cgroup_kok)
    };
    // Günlükteki yol yalnızca /sys/fs/cgroup altındaysa güvenilir.
    if !kok.starts_with("/sys/fs/cgroup/") || kok.components().any(|c| c.as_os_str() == "..") {
        bail!("günlükteki cgroup yolu güvenilir değil: {}", kok.display());
    }
    let r = geri_al::calistir(&mut g, &kok, None);
    for h in &r.hatalar {
        log::warn!("temizlik: {h}");
    }
    if g.bos_mu() {
        let _ = fs::remove_file(yol);
    } else {
        g.yaz(yol)?;
    }
    log::info!(
        "önceki oturumdan kalanlar geri alındı: {} süreç, {} cgroup, {} qdisc",
        r.tasinan,
        r.silinen_cgroup,
        r.geri_alinan_qdisc
    );
    Ok(true)
}

struct Daemon {
    motor: Motor,
    uyg: Uygulayici,
    config_yolu: Option<PathBuf>,
    config_zamani: Option<SystemTime>,
    surecler: Vec<Surec>,
    baslangic: Instant,
    dur: Arc<AtomicBool>,
    hemen: bool,
}

impl Daemon {
    fn tur(&mut self) {
        match proc::surecleri_oku() {
            Ok(s) => self.surecler = s,
            Err(e) => {
                log::error!("/proc okunamadı: {e}");
                return;
            }
        }
        let plan = self.motor.hesapla(self.baslangic.elapsed(), &self.surecler);
        if let Err(e) = self.uyg.uygula(&plan) {
            log::error!("plan uygulanamadı: {e:#}");
        }
    }

    fn config_tazele(&mut self) {
        let simdi = degisim_zamani(&self.config_yolu);
        if simdi == self.config_zamani {
            return;
        }
        self.config_zamani = simdi;
        let Some(yol) = self.config_yolu.clone() else {
            return;
        };
        match Config::dosyadan(&yol) {
            Ok(c) => {
                self.motor.yapilandir(&c);
                self.uyg.arayuzleri_ayarla(c.genel.arayuzler.clone());
                self.uyg.ufku_ayarla(c.genel.ufuk_ms * 1_000_000);
                self.hemen = true;
                log::info!("yapılandırma yeniden yüklendi: {}", yol.display());
            }
            Err(e) => log::error!("yapılandırma yüklenemedi, eskisi sürüyor: {e:#}"),
        }
    }

    fn rapor(&self) -> DurumRaporu {
        DurumRaporu {
            surum: env!("CARGO_PKG_VERSION").to_string(),
            arayuzler: self.uyg.arayuz_durumlari(),
            siniflar: self.uyg.sinif_raporlari(),
            oncelik: self.motor.oncelik_durumlari(),
            manuel: self
                .motor
                .manuel_limitler()
                .iter()
                .map(|m| ManuelRapor {
                    hedef: m.hedef.clone(),
                    hiz_bayt_sn: m.hiz_bayt_sn,
                })
                .collect(),
        }
    }

    fn eslesen_sayisi(&self, hedef: &Hedef) -> usize {
        match hedef {
            Hedef::Pid(p) => usize::from(self.surecler.iter().any(|s| s.pid == *p)),
            Hedef::Comm(c) => {
                let d = Desen::yeni(c);
                self.surecler
                    .iter()
                    .filter(|s| !s.cekirdek && d.eslesir(&s.comm))
                    .count()
            }
        }
    }

    fn isle(&mut self, istek: Istek) -> Yanit {
        match istek {
            Istek::Limit { hedef, hiz_bayt_sn } => {
                if !(hiz::MIN_HIZ..=hiz::MAKS_HIZ).contains(&hiz_bayt_sn) {
                    return Yanit::Hata {
                        mesaj: format!(
                            "hız {} .. {} aralığında olmalı",
                            hiz::bicimle(hiz::MIN_HIZ),
                            hiz::bicimle(hiz::MAKS_HIZ)
                        ),
                    };
                }
                if let Hedef::Pid(p) = hedef {
                    if !proc::var_mi(p) {
                        return Yanit::Hata {
                            mesaj: format!("pid {p} yok"),
                        };
                    }
                    if p == 1 || p == std::process::id() {
                        return Yanit::Hata {
                            mesaj: format!("pid {p} korunuyor, sınırlanamaz"),
                        };
                    }
                }
                if let Hedef::Comm(c) = &hedef
                    && (c.trim().is_empty() || c.trim() == "*")
                {
                    return Yanit::Hata {
                        mesaj: "süreç adı boş ya da '*' olamaz".into(),
                    };
                }
                self.motor.manuel_ekle(hedef.clone(), hiz_bayt_sn);
                self.hemen = true;
                let n = self.eslesen_sayisi(&hedef);
                Yanit::Tamam {
                    mesaj: format!(
                        "{hedef}: {} limit ayarlandı ({n} süreç şu an eşleşiyor)",
                        hiz::bicimle(hiz_bayt_sn)
                    ),
                }
            }
            Istek::Kaldir { hedef } => {
                let n = self.motor.manuel_kaldir(hedef.as_ref());
                self.hemen = true;
                if n == 0 {
                    Yanit::Hata { mesaj: "kaldırılacak manuel limit bulunamadı (yapılandırma dosyasındaki kurallar için dosyayı düzenleyin)".into() }
                } else {
                    Yanit::Tamam {
                        mesaj: format!("{n} manuel limit kaldırıldı"),
                    }
                }
            }
            Istek::Durum => Yanit::Durum(self.rapor()),
            Istek::Dur => {
                self.dur.store(true, Ordering::Relaxed);
                Yanit::Tamam {
                    mesaj: "kapatılıyor; tüm değişiklikler geri alınacak".into(),
                }
            }
        }
    }

    fn baglanti_isle(&mut self, akim: UnixStream) {
        let _ = akim.set_nonblocking(false);
        let _ = akim.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = akim.set_write_timeout(Some(Duration::from_secs(2)));
        let mut okuyucu = BufReader::new(&akim);
        let yanit = match ipc::oku::<Istek>(&mut okuyucu) {
            Ok(i) => self.isle(i),
            Err(e) => Yanit::Hata {
                mesaj: format!("{e:#}"),
            },
        };
        let mut yazici = &akim;
        if let Err(e) = ipc::yaz(&mut yazici, &yanit) {
            log::debug!("yanıt yazılamadı: {e}");
        }
    }
}

pub fn calistir(config_yolu: Option<&Path>, soket_yolu: Option<&Path>) -> Result<()> {
    if !root_mu() {
        bail!(
            "root gerekir: `sudo trafik-polisi calistir` (eBPF yükleme, cgroup ve qdisc değişikliği için)"
        );
    }
    let (config, config_yolu) = config_yukle(config_yolu)?;
    let kok = PathBuf::from(&config.genel.cgroup_kok);
    artik_temizle(&kok)?;

    let dur = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&dur))?;
    flag::register(SIGTERM, Arc::clone(&dur))?;
    // SIGHUP: yapılandırmayı hemen yeniden oku.
    let hup = Arc::new(AtomicBool::new(false));
    flag::register(SIGHUP, Arc::clone(&hup))?;

    let soket_yolu =
        soket_yolu.map_or_else(|| PathBuf::from(&config.genel.soket), Path::to_path_buf);
    let dinleyici = soket_ac(&soket_yolu)?;

    let uyg = Uygulayici::yeni(Ayar {
        kok,
        arayuzler: config.genel.arayuzler.clone(),
        ufuk_ns: config.genel.ufuk_ms * 1_000_000,
        gunluk_yolu: PathBuf::from(GUNLUK_YOLU),
    })?;
    let mut d = Daemon {
        motor: Motor::yeni(&config, [std::process::id()]),
        uyg,
        config_zamani: degisim_zamani(&config_yolu),
        config_yolu,
        surecler: Vec::new(),
        baslangic: Instant::now(),
        dur: Arc::clone(&dur),
        hemen: true,
    };
    log::info!(
        "trafik-polisi çalışıyor (cgroup kökü {}, soket {})",
        config.genel.cgroup_kok,
        soket_yolu.display()
    );

    let yoklama = Duration::from_millis(config.genel.yoklama_ms);
    let mut sonraki = Instant::now();
    while !dur.load(Ordering::Relaxed) {
        loop {
            match dinleyici.accept() {
                Ok((akim, _)) => d.baglanti_isle(akim),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    log::warn!("IPC kabul hatası: {e}");
                    break;
                }
            }
        }
        if hup.swap(false, Ordering::Relaxed) {
            d.config_zamani = None;
        }
        if d.hemen || Instant::now() >= sonraki {
            d.config_tazele();
            d.tur();
            d.hemen = false;
            sonraki = Instant::now() + yoklama;
        }
        thread::sleep(Duration::from_millis(50));
    }

    log::info!("kapatılıyor: değişiklikler geri alınıyor");
    d.uyg.temizle();
    drop(dinleyici);
    let _ = fs::remove_file(&soket_yolu);
    Ok(())
}

fn soket_ac(yol: &Path) -> Result<UnixListener> {
    if let Some(dizin) = yol.parent() {
        fs::create_dir_all(dizin).with_context(|| format!("{} oluşturulamadı", dizin.display()))?;
        let _ = fs::set_permissions(dizin, fs::Permissions::from_mode(0o700));
    }
    if yol.exists() {
        // Yaşayan bir daemon varsa bağlantı başarılı olur; eski/ölü soketi sileriz.
        if UnixStream::connect(yol).is_ok() {
            bail!("{} üzerinde başka bir daemon dinliyor", yol.display());
        }
        fs::remove_file(yol)?;
    }
    // SAFETY: umask yalnızca bu sürecin dosya oluşturma maskesini değiştirir.
    let eski = unsafe { libc::umask(0o177) };
    let sonuc = UnixListener::bind(yol);
    // SAFETY: yukarıdaki umask çağrısıyla aynı.
    unsafe { libc::umask(eski) };
    let dinleyici = sonuc.with_context(|| format!("{} dinlenemedi", yol.display()))?;
    dinleyici.set_nonblocking(true)?;
    Ok(dinleyici)
}
