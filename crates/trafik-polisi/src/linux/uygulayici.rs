//! Politika motorunun ürettiği **planı** sisteme uygular (cgroup + eBPF + qdisc) ve
//! kapanışta hepsini geri alır. Her değişiklik önce günlüğe (journal) işlenir; daemon
//! çökerse `trafik-polisi temizle` bu günlükten sistemi eski haline getirir.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use tp_cekirdek::{
    ipc::{ArayuzDurumu, SinifRaporu},
    journal::Gunluk,
    motor::Plan,
    rota::arayuz_adi_gecerli,
};
use tp_ortak::Sinif;

use super::{cgroup, ebpf::EgressEbpf, geri_al, netlink_soket::Soket, proc, qdisc};

pub struct Ayar {
    pub kok: PathBuf,
    pub arayuzler: Vec<String>,
    pub ufuk_ns: u64,
    pub gunluk_yolu: PathBuf,
}

struct SinifDurumu {
    id: u64,
    hiz: u64,
    neden: String,
}

pub struct Uygulayici {
    ayar: Ayar,
    ebpf: EgressEbpf,
    soket: Soket,
    gunluk: Gunluk,
    siniflar: BTreeMap<String, SinifDurumu>,
    /// PID -> (sınıf adı, `/proc/<pid>/stat` başlangıç zamanı).
    atamalar: BTreeMap<u32, (String, Option<u64>)>,
    /// Üzerinde fq doğrulanmış arayüzler (kurduğumuz + zaten fq olanlar).
    fq_hazir: BTreeSet<String>,
    /// Hata/uyarı tekrarını önlemek için.
    uyarilanlar: BTreeSet<String>,
    qdisc_notlari: BTreeMap<String, String>,
    kirli: bool,
    temiz: bool,
}

impl Uygulayici {
    pub fn yeni(ayar: Ayar) -> Result<Self> {
        if !cgroup::v2_mi() {
            bail!("cgroup v2 (birleşik hiyerarşi) /sys/fs/cgroup altında bulunamadı");
        }
        cgroup::dizin_olustur(&ayar.kok)?;
        let gunluk = Gunluk {
            daemon_pid: std::process::id(),
            cgroup_kok: ayar.kok.display().to_string(),
            ..Default::default()
        };
        // Günlüğü eBPF'ten ÖNCE yaz: yükleme yarıda kalsa bile kök dizin temizlenebilsin.
        gunluk.yaz(&ayar.gunluk_yolu)?;
        let ebpf = match EgressEbpf::ac(&ayar.kok) {
            Ok(e) => e,
            Err(e) => {
                let _ = cgroup::sil(&ayar.kok);
                let _ = std::fs::remove_file(&ayar.gunluk_yolu);
                return Err(e);
            }
        };
        let soket = Soket::ac()?;
        Ok(Self {
            ayar,
            ebpf,
            soket,
            gunluk,
            siniflar: BTreeMap::new(),
            atamalar: BTreeMap::new(),
            fq_hazir: BTreeSet::new(),
            uyarilanlar: BTreeSet::new(),
            qdisc_notlari: BTreeMap::new(),
            kirli: false,
            temiz: false,
        })
    }

    pub fn arayuzleri_ayarla(&mut self, arayuzler: Vec<String>) {
        self.ayar.arayuzler = arayuzler;
    }

    pub fn ufku_ayarla(&mut self, ufuk_ns: u64) {
        self.ayar.ufuk_ns = ufuk_ns;
    }

    fn uyar_bir_kez(&mut self, anahtar: String, mesaj: &str) {
        if self.uyarilanlar.insert(anahtar) {
            log::warn!("{mesaj}");
        }
    }

    fn hedef_arayuzler(&self) -> Vec<String> {
        let mut liste: BTreeSet<String> = BTreeSet::new();
        for a in &self.ayar.arayuzler {
            if a == "otomatik" {
                liste.extend(proc::varsayilan_rota_arayuzleri());
            } else if arayuz_adi_gecerli(a) {
                liste.insert(a.clone());
            }
        }
        liste.into_iter().collect()
    }

    /// Etkin sınıf varken tüm hedef arayüzlerde fq'nun kurulu olduğundan emin olur.
    fn fq_garanti(&mut self) {
        for ad in self.hedef_arayuzler() {
            if self.fq_hazir.contains(&ad) {
                continue;
            }
            match qdisc::fq_kur(&mut self.soket, &ad) {
                Ok(qdisc::Sonuc::Kuruldu(kayit)) => {
                    log::info!("{ad}: kök qdisc '{}' -> fq", kayit.onceki);
                    self.gunluk.qdiscler.push(kayit);
                    self.fq_hazir.insert(ad);
                    self.kirli = true;
                }
                Ok(qdisc::Sonuc::ZatenFq) => {
                    self.fq_hazir.insert(ad);
                }
                Ok(qdisc::Sonuc::Atlandi(tur)) => {
                    self.qdisc_notlari
                        .insert(ad.clone(), format!("kök qdisc '{tur}' özel olduğu için değiştirilmedi; limit bu arayüzde etkisiz"));
                    self.uyar_bir_kez(
                        format!("atla-{ad}"),
                        &format!("{ad}: kök qdisc '{tur}' kullanıcıya ait görünüyor, dokunulmadı. Bu arayüzde limit UYGULANMAZ"),
                    );
                }
                Err(e) => {
                    self.uyar_bir_kez(format!("hata-{ad}"), &format!("{ad}: {e:#}"));
                }
            }
        }
    }

    fn fq_geri_al(&mut self) {
        if self.gunluk.qdiscler.is_empty() {
            self.fq_hazir.clear();
            return;
        }
        let mut kalan = Vec::new();
        for k in std::mem::take(&mut self.gunluk.qdiscler) {
            match qdisc::geri_al(&mut self.soket, &k) {
                Ok(()) => log::info!("{}: kök qdisc geri alındı ({})", k.arayuz, k.onceki),
                Err(e) => {
                    log::warn!("{}: qdisc geri alınamadı: {e:#}", k.arayuz);
                    kalan.push(k);
                }
            }
        }
        self.gunluk.qdiscler = kalan;
        self.fq_hazir.clear();
        self.uyarilanlar.clear();
        self.kirli = true;
    }

    fn sinif_dizini(&self, ad: &str) -> PathBuf {
        self.ayar.kok.join(ad)
    }

    /// Planı sisteme uygular. Tek tek süreç hataları günlüğe yazılır, uygulamayı durdurmaz.
    pub fn uygula(&mut self, plan: &Plan) -> Result<()> {
        // 1. Yeni sınıfların cgroup'larını oluştur.
        for ad in plan.siniflar.keys() {
            if self.siniflar.contains_key(ad) {
                continue;
            }
            let dizin = self.sinif_dizini(ad);
            cgroup::dizin_olustur(&dizin)?;
            let id = cgroup::id_oku(&dizin)?;
            self.siniflar.insert(
                ad.clone(),
                SinifDurumu {
                    id,
                    hiz: 0,
                    neden: String::new(),
                },
            );
            self.gunluk.siniflar.insert(ad.clone());
            self.kirli = true;
        }

        // 2. fq'yu EDT'den önce hazırla; sonra hız haritasını yaz.
        if !plan.siniflar.is_empty() {
            self.fq_garanti();
        }
        let ufuk = self.ayar.ufuk_ns;
        for (ad, p) in &plan.siniflar {
            let Some(d) = self.siniflar.get_mut(ad) else {
                continue;
            };
            d.neden.clone_from(&p.neden);
            if d.hiz != p.hiz_bayt_sn {
                self.ebpf.sinif_yaz(
                    d.id,
                    Sinif {
                        hiz_bayt_sn: p.hiz_bayt_sn,
                        sonraki_ns: 0,
                        ufuk_ns: ufuk,
                    },
                )?;
                d.hiz = p.hiz_bayt_sn;
            }
        }

        // 3. Süreçleri taşı.
        for (pid, sinif) in &plan.atamalar {
            let baslangic = proc::baslangic_zamani(*pid);
            if let Some((onceki_sinif, onceki_baslangic)) = self.atamalar.get(pid) {
                if onceki_sinif == sinif && *onceki_baslangic == baslangic && baslangic.is_some() {
                    continue;
                }
                if *onceki_baslangic != baslangic {
                    // PID başka bir süreçle yeniden kullanılmış: eski köken kaydını sil.
                    self.gunluk.kokenler.remove(pid);
                }
            }
            let ozgun = proc::cgroup_yolu(*pid);
            let dizin = self.sinif_dizini(sinif);
            match cgroup::tasi(&dizin, *pid) {
                Ok(true) => {
                    if !self.gunluk.kokenler.contains_key(pid) {
                        // Kalıtılan (fork ile zaten bizim cgroup'umuzda doğan) süreçte özgün yol atasından bulunur.
                        let kok_goreli = format!(
                            "/{}",
                            self.ayar
                                .kok
                                .strip_prefix(cgroup::CGROUP_MONTAJ)
                                .unwrap_or(&self.ayar.kok)
                                .display()
                        );
                        let yol = ozgun
                            .filter(|y| !y.starts_with(&kok_goreli))
                            .unwrap_or_else(|| geri_al::ozgun_bul(*pid, &self.gunluk.kokenler));
                        self.gunluk.kokenler.insert(*pid, yol);
                    }
                    self.atamalar.insert(*pid, (sinif.clone(), baslangic));
                    self.kirli = true;
                }
                Ok(false) => {} // süreç yoldayken öldü
                Err(e) => {
                    self.uyar_bir_kez(
                        format!("tasi-{pid}"),
                        &format!("pid {pid} '{sinif}' sınıfına taşınamadı: {e}"),
                    );
                }
            }
        }

        // 4. Artık plana girmeyen süreçleri geri taşı.
        let kok_goreli = format!(
            "/{}",
            self.ayar
                .kok
                .strip_prefix(cgroup::CGROUP_MONTAJ)
                .unwrap_or(&self.ayar.kok)
                .display()
        );
        let birakilacak: Vec<u32> = self
            .atamalar
            .keys()
            .filter(|p| !plan.atamalar.contains_key(p))
            .copied()
            .collect();
        for pid in birakilacak {
            self.atamalar.remove(&pid);
            // PID yeniden kullanıldıysa (süreç bizde değilse) dokunma.
            let bizde = proc::cgroup_yolu(pid).is_some_and(|y| y.starts_with(&kok_goreli));
            if bizde {
                let ozgun = self
                    .gunluk
                    .kokenler
                    .get(&pid)
                    .cloned()
                    .unwrap_or_else(|| "/".into());
                if let Err(e) = cgroup::geri_tasi(pid, &ozgun) {
                    log::warn!("pid {pid} geri taşınamadı: {e}");
                    continue;
                }
            }
            self.gunluk.kokenler.remove(&pid);
            self.kirli = true;
        }

        // 5. Kalkan sınıfları sil (önce hızı durdur, sonra süreç kalıntılarını boşalt).
        let kalkan: Vec<String> = self
            .siniflar
            .keys()
            .filter(|a| !plan.siniflar.contains_key(*a))
            .cloned()
            .collect();
        for ad in kalkan {
            let Some(d) = self.siniflar.remove(&ad) else {
                continue;
            };
            self.ebpf.sinif_sil(d.id);
            let dizin = self.sinif_dizini(&ad);
            for pid in cgroup::pidler(&dizin) {
                // Atamalarda olmayan alt süreçler (fork ile kalıtılan).
                let ozgun = self
                    .gunluk
                    .kokenler
                    .get(&pid)
                    .cloned()
                    .unwrap_or_else(|| "/".into());
                let _ = cgroup::geri_tasi(pid, &ozgun);
                self.gunluk.kokenler.remove(&pid);
            }
            if let Err(e) = cgroup::sil(&dizin) {
                log::warn!("{} silinemedi: {e}", dizin.display());
            } else {
                self.gunluk.siniflar.remove(&ad);
            }
            self.kirli = true;
        }

        // 6. Hiç sınıf kalmadıysa sistemi boşta eski haline döndür (fq'yu geri al).
        if self.siniflar.is_empty() && !self.gunluk.qdiscler.is_empty() {
            self.fq_geri_al();
        }

        if self.kirli {
            self.gunluk
                .yaz(&self.ayar.gunluk_yolu)
                .context("günlük yazılamadı")?;
            self.kirli = false;
        }
        Ok(())
    }

    pub fn sinif_raporlari(&self) -> Vec<SinifRaporu> {
        self.siniflar
            .iter()
            .map(|(ad, d)| {
                let sayac = self.ebpf.sayac_oku(d.id);
                SinifRaporu {
                    ad: ad.clone(),
                    hiz_bayt_sn: d.hiz,
                    neden: d.neden.clone(),
                    pidler: cgroup::pidler(&self.sinif_dizini(ad)),
                    gecen_bayt: sayac.gecen_bayt,
                    gecen_paket: sayac.gecen_paket,
                    ertelenen_paket: sayac.ertelenen_paket,
                    dusen_paket: sayac.dusen_paket,
                }
            })
            .collect()
    }

    pub fn arayuz_durumlari(&self) -> Vec<ArayuzDurumu> {
        let mut liste = Vec::new();
        for ad in self.hedef_arayuzler() {
            let kayit = self.gunluk.qdiscler.iter().find(|q| q.arayuz == ad);
            liste.push(ArayuzDurumu {
                fq_kurulu: self.fq_hazir.contains(&ad),
                onceki_qdisc: kayit
                    .map(|k| k.onceki.clone())
                    .or_else(|| self.qdisc_notlari.get(&ad).cloned()),
                ad,
            });
        }
        liste
    }

    /// Her şeyi geri alır. Tekrar çağrılması zararsızdır.
    pub fn temizle(&mut self) {
        if self.temiz {
            return;
        }
        self.temiz = true;
        // Önce hızı durdur: bundan sonra hiçbir paket ertelenmez.
        for d in self.siniflar.values() {
            self.ebpf.sinif_sil(d.id);
        }
        let rapor = geri_al::calistir(&mut self.gunluk, &self.ayar.kok, Some(&mut self.soket));
        for h in &rapor.hatalar {
            log::error!("temizlik: {h}");
        }
        log::info!(
            "temizlik: {} süreç geri taşındı, {} cgroup silindi, {} qdisc geri alındı",
            rapor.tasinan,
            rapor.silinen_cgroup,
            rapor.geri_alinan_qdisc
        );
        self.siniflar.clear();
        self.atamalar.clear();
        if self.gunluk.bos_mu() {
            let _ = std::fs::remove_file(&self.ayar.gunluk_yolu);
        } else {
            // Tamamlanamayan kısımlar `trafik-polisi temizle` için günlükte kalır.
            let _ = self.gunluk.yaz(&self.ayar.gunluk_yolu);
        }
    }
}

impl Drop for Uygulayici {
    fn drop(&mut self) {
        self.temizle();
    }
}
