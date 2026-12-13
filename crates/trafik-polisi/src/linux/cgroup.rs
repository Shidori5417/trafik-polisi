//! cgroup v2 dosya sistemi işlemleri.

use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

pub const CGROUP_MONTAJ: &str = "/sys/fs/cgroup";

/// `/sys/fs/cgroup` birleşik (v2) hiyerarşi mi?
pub fn v2_mi() -> bool {
    Path::new(CGROUP_MONTAJ).join("cgroup.controllers").exists()
}

/// cgroup kimliği = cgroupfs dizininin inode numarası (64 bit çekirdeklerde).
pub fn id_oku(dizin: &Path) -> Result<u64> {
    Ok(fs::metadata(dizin)
        .with_context(|| format!("{} okunamadı", dizin.display()))?
        .ino())
}

pub fn dizin_olustur(dizin: &Path) -> Result<()> {
    match fs::create_dir(dizin) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e).with_context(|| {
            format!(
                "{} oluşturulamadı (root ve cgroup v2 gerekir)",
                dizin.display()
            )
        }),
    }
}

/// PID'i (tüm iş parçacıklarıyla) dizinin `cgroup.procs` dosyasına yazarak taşır.
/// `ESRCH` (süreç ölmüş) `Ok(false)` döner.
pub fn tasi(dizin: &Path, pid: u32) -> io::Result<bool> {
    match fs::write(dizin.join("cgroup.procs"), pid.to_string()) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn pidler(dizin: &Path) -> Vec<u32> {
    fs::read_to_string(dizin.join("cgroup.procs"))
        .unwrap_or_default()
        .lines()
        .filter_map(|s| s.trim().parse().ok())
        .collect()
}

/// Özgün cgroup yoluna (`/user.slice/...`) geri taşır. Dizin yoksa ya da taşıma
/// reddedilirse (örn. içinde süreç tutamayan "domain" cgroup) üst dizinlere, en
/// sonda kök cgroup'a düşer.
pub fn geri_tasi(pid: u32, ozgun_yol: &str) -> io::Result<bool> {
    let mut aday: PathBuf = Path::new(CGROUP_MONTAJ).join(ozgun_yol.trim_start_matches('/'));
    loop {
        match tasi(&aday, pid) {
            Ok(r) => return Ok(r),
            Err(e) if aday == Path::new(CGROUP_MONTAJ) => return Err(e),
            Err(_) => {
                aday = aday
                    .parent()
                    .filter(|p| p.starts_with(CGROUP_MONTAJ))
                    .unwrap_or(Path::new(CGROUP_MONTAJ))
                    .to_path_buf();
            }
        }
    }
}

/// cgroup dizinini siler; süreçler çıkana kadar kısa süre yeniden dener.
pub fn sil(dizin: &Path) -> io::Result<()> {
    let mut son = None;
    for _ in 0..20 {
        match fs::remove_dir(dizin) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                son = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
    Err(son.expect("en az bir deneme yapıldı"))
}
