//! Egress EDT programının yüklenmesi, bağlanması ve haritalarla konuşma.

use std::{fs::File, path::Path};

use anyhow::{Context, Result};
use aya::{
    Ebpf, include_bytes_aligned,
    maps::{HashMap, MapData, PerCpuHashMap},
    programs::{CgroupAttachMode, CgroupSkb, CgroupSkbAttachType},
};
use tp_ortak::{Sayac, Sinif};

const PROGRAM: &[u8] = include_bytes_aligned!(concat!(env!("OUT_DIR"), "/tp-ebpf-egress"));

pub struct EgressEbpf {
    siniflar: HashMap<MapData, u64, Sinif>,
    sayaclar: PerCpuHashMap<MapData, u64, Sayac>,
    // Tutulması gerekir: düşürülünce program ve cgroup bağlantısı çekirdekten kalkar.
    _ebpf: Ebpf,
}

impl EgressEbpf {
    /// Programı yükler ve `kok` cgroup'una (tüm alt cgroup'ları kapsayacak şekilde) bağlar.
    pub fn ac(kok: &Path) -> Result<Self> {
        let mut ebpf = Ebpf::load(PROGRAM).context(
            "eBPF nesnesi yüklenemedi. Root (CAP_BPF + CAP_SYS_ADMIN) gerekir; çekirdek BPF/cgroup-BPF desteklemeli",
        )?;
        let program: &mut CgroupSkb = ebpf
            .program_mut("tp_egress")
            .context("tp_egress eBPF nesnesinde yok")?
            .try_into()?;
        program.load().context(
            "cgroup_skb programı doğrulayıcıdan geçmedi (çekirdek günlüğüne bakın: dmesg)",
        )?;
        let cgroup = File::open(kok).with_context(|| format!("{} açılamadı", kok.display()))?;
        program
            .attach(
                cgroup,
                CgroupSkbAttachType::Egress,
                // bpf_link_create cgroup bağlantılarında flag kabul etmez (EINVAL); link'ler
                // çekirdekte her zaman çoklu (BPF_F_ALLOW_MULTI) olarak bağlanır. Single = flag 0.
                CgroupAttachMode::Single,
            )
            .context("cgroup v2 egress programı bağlanamadı")?;
        let siniflar =
            HashMap::try_from(ebpf.take_map("SINIFLAR").context("SINIFLAR haritası yok")?)?;
        let sayaclar =
            PerCpuHashMap::try_from(ebpf.take_map("SAYACLAR").context("SAYACLAR haritası yok")?)?;
        Ok(Self {
            siniflar,
            sayaclar,
            _ebpf: ebpf,
        })
    }

    pub fn sinif_yaz(&mut self, cgroup_id: u64, sinif: Sinif) -> Result<()> {
        self.siniflar
            .insert(&cgroup_id, &sinif, 0)
            .context("sınıf haritasına yazılamadı")
    }

    pub fn sinif_sil(&mut self, cgroup_id: u64) {
        // Anahtar zaten yoksa sorun değil.
        let _ = self.siniflar.remove(&cgroup_id);
        let _ = self.sayaclar.remove(&cgroup_id);
    }

    /// CPU'lar üzerinden toplanmış sayaçlar.
    pub fn sayac_oku(&self, cgroup_id: u64) -> Sayac {
        let mut toplam = Sayac::default();
        if let Ok(degerler) = self.sayaclar.get(&cgroup_id, 0) {
            for d in degerler.iter() {
                toplam.gecen_bayt = toplam.gecen_bayt.wrapping_add(d.gecen_bayt);
                toplam.gecen_paket = toplam.gecen_paket.wrapping_add(d.gecen_paket);
                toplam.ertelenen_paket = toplam.ertelenen_paket.wrapping_add(d.ertelenen_paket);
                toplam.dusen_paket = toplam.dusen_paket.wrapping_add(d.dusen_paket);
            }
        }
        toplam
    }
}
