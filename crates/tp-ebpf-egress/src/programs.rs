//! cgroup v2 egress EDT (Earliest Departure Time) pacing programı.
//!
//! Yönetilen kök cgroup'a bağlanır; alt cgroup'lardaki soketlerin paketleri
//! için `bpf_skb_cgroup_id` ile sınıf bulunur, `skb->tstamp` gelecekteki çıkış
//! zamanına ayarlanır. Paketi gerçekten bekleten şey, çıkış arayüzündeki `fq`
//! qdisc'tir. Karar mantığı `tp_ortak::zamanla` içindedir (birim testli).
use aya_ebpf::{
    bindings::{BPF_NOEXIST, __sk_buff},
    helpers::{bpf_ktime_get_ns, bpf_skb_cgroup_id},
    macros::{cgroup_skb, map},
    maps::{HashMap, PerCpuHashMap},
    programs::SkBuffContext,
    EbpfContext,
};
use tp_ortak::{donus, zamanla, Karar, Sayac, Sinif, MAKS_SINIF};

/// cgroup kimliği -> hız ayarı ve pacing durumu.
#[map]
static SINIFLAR: HashMap<u64, Sinif> = HashMap::with_max_entries(MAKS_SINIF, 0);

/// cgroup kimliği -> CPU başına istatistik.
#[map]
static SAYACLAR: PerCpuHashMap<u64, Sayac> = PerCpuHashMap::with_max_entries(MAKS_SINIF, 0);

#[cgroup_skb(egress)]
pub fn tp_egress(ctx: SkBuffContext) -> i32 {
    let skb = ctx.as_ptr() as *mut __sk_buff;
    // SAFETY: skb bu program türünde geçerli bir __sk_buff bağlamıdır.
    let cgroup_id = unsafe { bpf_skb_cgroup_id(skb) };
    let Some(sinif) = SINIFLAR.get_ptr_mut(&cgroup_id) else {
        return donus::GEC;
    };
    let uzunluk = ctx.len();
    // SAFETY: get_ptr_mut başarılı; işaretçi bu çağrı boyunca geçerli.
    // Eşzamanlı CPU'lar `sonraki_ns` üzerinde yarışabilir (kilitsiz): en kötü
    // durumda iki paket aynı slotu alır, hız kısa süreli hafifçe aşılır.
    let karar = unsafe { zamanla(&mut *sinif, bpf_ktime_get_ns(), uzunluk) };
    let sayac = match SAYACLAR.get_ptr_mut(&cgroup_id) {
        Some(p) => Some(p),
        None => {
            let _ = SAYACLAR.insert(&cgroup_id, &Sayac::default(), BPF_NOEXIST.into());
            SAYACLAR.get_ptr_mut(&cgroup_id)
        }
    };
    match karar {
        Karar::Gec { cikis_ns } => {
            // SAFETY: tstamp, CAP_SYS_ADMIN ile yüklenen cgroup_skb egress programında yazılabilir.
            let simdi = unsafe { bpf_ktime_get_ns() };
            let ertelendi = cikis_ns > simdi;
            if ertelendi {
                unsafe { (*skb).tstamp = cikis_ns };
            }
            if let Some(s) = sayac {
                unsafe {
                    (*s).gecen_bayt = (*s).gecen_bayt.wrapping_add(u64::from(uzunluk));
                    (*s).gecen_paket = (*s).gecen_paket.wrapping_add(1);
                    if ertelendi {
                        (*s).ertelenen_paket = (*s).ertelenen_paket.wrapping_add(1);
                    }
                }
            }
            donus::GEC
        }
        Karar::Dusur => {
            if let Some(s) = sayac {
                unsafe { (*s).dusen_paket = (*s).dusen_paket.wrapping_add(1) };
            }
            donus::DUSUR
        }
    }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    // eBPF'de unwinding yok; beklenmedik panik asla geri dönmemeli.
    loop {
        core::hint::spin_loop();
    }
}
