//! Daemon'a bağlanan IPC istemcisi.

use std::{io::BufReader, os::unix::net::UnixStream, path::Path, time::Duration};

use anyhow::{Context, Result};
use tp_cekirdek::ipc::{self, Istek, Yanit};

pub fn gonder(soket: &Path, istek: &Istek) -> Result<Yanit> {
    let mut akim = UnixStream::connect(soket).with_context(|| {
        format!(
            "daemon'a bağlanılamadı ({}). Çalışıyor mu? `sudo trafik-polisi calistir`",
            soket.display()
        )
    })?;
    akim.set_read_timeout(Some(Duration::from_secs(10)))?;
    akim.set_write_timeout(Some(Duration::from_secs(5)))?;
    ipc::yaz(&mut akim, istek)?;
    ipc::oku(&mut BufReader::new(akim)).context("daemon yanıtı okunamadı")
}
