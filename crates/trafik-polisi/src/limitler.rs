//! TUI'nin limit koyma/kaldırma arka ucu: canlı daemon ya da demo (bellekte).

use std::{collections::HashMap, path::PathBuf};

use anyhow::{Result, bail};
use tp_cekirdek::{
    eslesme::Desen,
    hiz,
    ipc::{Istek, Yanit},
    motor::Hedef,
};

pub enum Arkauc {
    Demo(Vec<(Hedef, u64)>),
    #[cfg(target_os = "linux")]
    Daemon(PathBuf),
}

impl Arkauc {
    pub fn yeni(demo: bool, soket: PathBuf) -> Self {
        if demo {
            let _ = soket;
            return Self::Demo(Vec::new());
        }
        #[cfg(target_os = "linux")]
        {
            Self::Daemon(soket)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = soket;
            Self::Demo(Vec::new())
        }
    }

    pub fn limit_koy(&mut self, hedef: Hedef, hiz_bayt_sn: u64) -> Result<String> {
        match self {
            Self::Demo(liste) => {
                liste.retain(|(h, _)| *h != hedef);
                liste.push((hedef.clone(), hiz_bayt_sn));
                Ok(format!("{hedef}: {} (demo)", hiz::bicimle(hiz_bayt_sn)))
            }
            #[cfg(target_os = "linux")]
            Self::Daemon(soket) => yanit(crate::linux::istemci::gonder(
                soket,
                &Istek::Limit { hedef, hiz_bayt_sn },
            )?),
        }
    }

    pub fn limit_kaldir(&mut self, hedef: Hedef) -> Result<String> {
        match self {
            Self::Demo(liste) => {
                let once = liste.len();
                liste.retain(|(h, _)| *h != hedef);
                if once == liste.len() {
                    bail!("{hedef} için manuel limit yok");
                }
                Ok(format!("{hedef}: limit kaldırıldı (demo)"))
            }
            #[cfg(target_os = "linux")]
            Self::Daemon(soket) => yanit(crate::linux::istemci::gonder(
                soket,
                &Istek::Kaldir { hedef: Some(hedef) },
            )?),
        }
    }

    /// Şu an limitli PID'ler ve hızları (bayt/sn). `adlar`: pid -> comm (demo eşlemesi için).
    pub fn limitli_pidler(&mut self, adlar: &HashMap<u32, String>) -> HashMap<u32, u64> {
        match self {
            Self::Demo(liste) => adlar
                .iter()
                .filter_map(|(pid, comm)| {
                    liste
                        .iter()
                        .filter(|(h, _)| match h {
                            Hedef::Pid(p) => p == pid,
                            Hedef::Comm(c) => Desen::yeni(c).eslesir(comm),
                        })
                        .map(|(_, hz)| *hz)
                        .min()
                        .map(|hz| (*pid, hz))
                })
                .collect(),
            #[cfg(target_os = "linux")]
            Self::Daemon(soket) => match crate::linux::istemci::gonder(soket, &Istek::Durum) {
                Ok(Yanit::Durum(d)) => d
                    .siniflar
                    .iter()
                    .flat_map(|s| s.pidler.iter().map(|p| (*p, s.hiz_bayt_sn)))
                    .collect(),
                _ => HashMap::new(),
            },
        }
    }
}

#[cfg(target_os = "linux")]
fn yanit(y: Yanit) -> Result<String> {
    match y {
        Yanit::Tamam { mesaj } => Ok(mesaj),
        Yanit::Hata { mesaj } => bail!(mesaj),
        Yanit::Durum(_) => bail!("beklenmeyen yanıt"),
    }
}

#[allow(unused_imports)]
use Istek as _;
#[allow(unused_imports)]
use Yanit as _;
