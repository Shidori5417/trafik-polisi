//! Sayaç kaynağı: canlı eBPF (Linux, root) ya da demo.

use std::time::Duration;

use anyhow::Result;
use tp_cekirdek::model::Counters;
use tp_ortak::sayac::{ProcessKey, Traffic};

pub enum Source {
    #[cfg(target_os = "linux")]
    Kernel(Box<crate::linux::sayac_kaynak::Kernel>),
    Demo,
}

impl Source {
    pub fn open(demo: bool) -> Result<Self> {
        if demo {
            return Ok(Self::Demo);
        }
        #[cfg(target_os = "linux")]
        {
            Ok(Self::Kernel(Box::new(
                crate::linux::sayac_kaynak::Kernel::open()?,
            )))
        }
        #[cfg(not(target_os = "linux"))]
        {
            anyhow::bail!("canlı izleme yalnızca Linux'ta çalışır; --demo kullanın")
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Kernel(_) => "ebpf",
            Self::Demo => "demo",
        }
    }

    pub fn counters(&mut self, elapsed: Duration) -> Result<Counters> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Kernel(kernel) => kernel.counters(),
            Self::Demo => Ok(demo(elapsed)),
        }
    }

    pub fn can_forget(&self, key: &ProcessKey) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Kernel(kernel) => kernel.can_forget(key),
            Self::Demo => {
                let _ = key;
                false
            }
        }
    }
}

fn demo(elapsed: Duration) -> Counters {
    const ROWS: [(u32, u64, &[u8], u64, u64); 4] = [
        (4120, 51, b"Firefox", 382_000, 36_000),
        (5811, 52, b"Discord", 12_000, 20_000),
        (7223, 53, b"steam", 121_000, 1_500),
        (9001, 54, b"qbittorrent", 20_000, 900_000),
    ];
    let ms = elapsed.as_millis().min(u128::from(u64::MAX)) as u64;
    let seconds = ms / 1000;
    let cycle = seconds / 10;
    let step = seconds % 10;
    // Hızlar beş sn artar, beş sn azalır; birikimli sayaç hiç geri gitmez.
    let factor = (0..step).map(demo_weight).sum::<u64>();
    let weighted_ms = cycle
        .saturating_mul(35_000)
        .saturating_add(factor * 1000 + demo_weight(step) * (ms % 1000));
    ROWS.into_iter()
        .map(|(pid, cgroup_id, name, rx, tx)| {
            let mut comm = [0; 16];
            comm[..name.len()].copy_from_slice(name);
            (
                ProcessKey {
                    pid,
                    cgroup_id,
                    start_boottime_ns: 1,
                    reserved: 0,
                },
                Traffic {
                    comm,
                    rx_bytes: weighted_ms.saturating_mul(rx) / 3000,
                    tx_bytes: weighted_ms.saturating_mul(tx) / 3000,
                    last_seen_ns: ms.saturating_mul(1_000_000),
                },
            )
        })
        .collect()
}

fn demo_weight(step: u64) -> u64 {
    1 + step.min(10 - step)
}
