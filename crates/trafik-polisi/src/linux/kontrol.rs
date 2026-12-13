//! `trafik-polisi kontrol`: sistemin gereksinimleri karşılayıp karşılamadığına bakar.

use std::{fs, path::Path};

use super::cgroup;

pub struct Madde {
    pub ad: &'static str,
    pub tamam: bool,
    pub ayrinti: String,
}

pub fn calistir() -> Vec<Madde> {
    // SAFETY: argümansız, her zaman başarılı olan sistem çağrısı.
    let root = unsafe { libc::geteuid() } == 0;
    let btf = Path::new("/sys/kernel/btf/vmlinux").exists();
    let v2 = cgroup::v2_mi();
    let surum = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let fq_yuklu = Path::new("/sys/module/sch_fq").exists();
    let fq_dosya = fs::read_dir(format!("/lib/modules/{}/kernel/net/sched", surum.trim()))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("sch_fq.ko"))
        })
        .unwrap_or(false);
    let rotalar = super::proc::varsayilan_rota_arayuzleri();
    vec![
        Madde {
            ad: "root yetkisi (CAP_BPF, CAP_NET_ADMIN, CAP_SYS_ADMIN)",
            tamam: root,
            ayrinti: if root {
                "evet".into()
            } else {
                "hayır: sudo ile çalıştırın".into()
            },
        },
        Madde {
            ad: "cgroup v2 (/sys/fs/cgroup)",
            tamam: v2,
            ayrinti: if v2 {
                "birleşik hiyerarşi".into()
            } else {
                "bulunamadı (systemd.unified_cgroup_hierarchy=1)".into()
            },
        },
        Madde {
            ad: "çekirdek BTF (/sys/kernel/btf/vmlinux)",
            tamam: btf,
            ayrinti: if btf {
                "var (izle komutu için gerekli)".into()
            } else {
                "yok: yalnızca `izle` etkilenir, limit çalışır".into()
            },
        },
        Madde {
            ad: "fq qdisc (sch_fq)",
            tamam: fq_yuklu || fq_dosya,
            ayrinti: if fq_yuklu {
                "yüklü".into()
            } else if fq_dosya {
                "modül mevcut (gerektiğinde otomatik yüklenir)".into()
            } else {
                "modül bulunamadı: yerleşik olabilir; yoksa limitler uygulanmaz".into()
            },
        },
        Madde {
            ad: "varsayılan rotalı arayüz",
            tamam: !rotalar.is_empty(),
            ayrinti: if rotalar.is_empty() {
                "yok (genel.arayuzler ile elle belirtin)".into()
            } else {
                rotalar.join(", ")
            },
        },
    ]
}
