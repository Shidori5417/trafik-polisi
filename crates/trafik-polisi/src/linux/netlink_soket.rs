//! Ham `NETLINK_ROUTE` soketi (libc). Mesaj kodlama/çözme `tp_cekirdek::netlink`'tedir.

use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

use anyhow::{Context, Result, bail};
use tp_cekirdek::netlink::{
    NLM_F_ACK, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE, QdiscBilgi, RTM_DELQDISC, RTM_GETQDISC,
    RTM_NEWQDISC, TC_H_ROOT, Yanit, kok_qdisc, qdisc_istegi, yanitlari_coz,
};

pub struct Soket {
    fd: OwnedFd,
    seq: u32,
}

impl Soket {
    pub fn ac() -> Result<Self> {
        // SAFETY: yalnızca tamsayı argümanlı sistem çağrısı; dönüş değeri aşağıda denetlenir.
        let ham = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_ROUTE,
            )
        };
        if ham < 0 {
            return Err(io::Error::last_os_error()).context("netlink soketi açılamadı");
        }
        // SAFETY: ham geçerli ve bize ait yeni bir dosya tanıtıcısı.
        let fd = unsafe { OwnedFd::from_raw_fd(ham) };
        // SAFETY: sockaddr_nl sıfırlanmış bir C yapısıdır; bind işaretçiyi çağrı süresince okur.
        let sonuc = unsafe {
            let mut adres: libc::sockaddr_nl = std::mem::zeroed();
            adres.nl_family = libc::AF_NETLINK as u16;
            libc::bind(
                fd.as_raw_fd(),
                (&raw const adres).cast(),
                size_of::<libc::sockaddr_nl>() as u32,
            )
        };
        if sonuc < 0 {
            return Err(io::Error::last_os_error()).context("netlink bind başarısız");
        }
        let zaman = libc::timeval {
            tv_sec: 5,
            tv_usec: 0,
        };
        // SAFETY: zaman geçerli bir timeval; boyut doğru verilir.
        unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&raw const zaman).cast(),
                size_of::<libc::timeval>() as u32,
            );
        }
        Ok(Self { fd, seq: 1 })
    }

    fn gonder(&self, mesaj: &[u8]) -> Result<()> {
        // SAFETY: mesaj geçerli bir bayt dilimi; çağrı boyunca ödünç alınır.
        let n = unsafe { libc::send(self.fd.as_raw_fd(), mesaj.as_ptr().cast(), mesaj.len(), 0) };
        if n < 0 {
            return Err(io::Error::last_os_error()).context("netlink gönderimi başarısız");
        }
        Ok(())
    }

    fn al(&self) -> Result<Vec<u8>> {
        let mut tampon = vec![0u8; 64 * 1024];
        // SAFETY: tampon yazılabilir ve uzunluğu doğru bildirilir.
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                tampon.as_mut_ptr().cast(),
                tampon.len(),
                0,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error()).context("netlink yanıtı alınamadı");
        }
        tampon.truncate(n as usize);
        Ok(tampon)
    }

    fn sonraki_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    /// Tüm qdisc'lerin dökümü.
    pub fn dokum(&mut self) -> Result<Vec<Yanit>> {
        let seq = self.sonraki_seq();
        self.gonder(&qdisc_istegi(RTM_GETQDISC, NLM_F_DUMP, seq, 0, 0, 0, None))?;
        let mut hepsi = Vec::new();
        loop {
            let yanitlar = yanitlari_coz(&self.al()?)?;
            let bitti = yanitlar
                .iter()
                .any(|y| matches!(y, Yanit::Bitti | Yanit::Hata(_)));
            for y in yanitlar {
                match y {
                    Yanit::Hata(0) | Yanit::Bitti => {}
                    Yanit::Hata(e) => {
                        return Err(io::Error::from_raw_os_error(e))
                            .context("qdisc dökümü reddedildi");
                    }
                    q => hepsi.push(q),
                }
            }
            if bitti {
                return Ok(hepsi);
            }
        }
    }

    pub fn kok(&mut self, ifindex: i32) -> Result<Option<QdiscBilgi>> {
        Ok(kok_qdisc(&self.dokum()?, ifindex).cloned())
    }

    fn onayli(&mut self, tur: u16, bayrak: u16, ifindex: i32, kind: Option<&str>) -> Result<()> {
        let seq = self.sonraki_seq();
        self.gonder(&qdisc_istegi(
            tur,
            NLM_F_ACK | bayrak,
            seq,
            ifindex,
            TC_H_ROOT,
            0,
            kind,
        ))?;
        loop {
            for y in yanitlari_coz(&self.al()?)? {
                match y {
                    Yanit::Hata(0) => return Ok(()),
                    Yanit::Hata(e) => return Err(io::Error::from_raw_os_error(e).into()),
                    _ => {}
                }
            }
        }
    }

    /// `tc qdisc replace dev X root <kind>` eşdeğeri.
    pub fn kok_degistir(&mut self, ifindex: i32, kind: &str) -> Result<()> {
        self.onayli(
            RTM_NEWQDISC,
            NLM_F_CREATE | NLM_F_REPLACE,
            ifindex,
            Some(kind),
        )
        .with_context(|| format!("kök qdisc '{kind}' olarak ayarlanamadı"))
    }

    /// `tc qdisc del dev X root` eşdeğeri (çekirdek varsayılan qdisc'i geri yükler).
    pub fn kok_sil(&mut self, ifindex: i32) -> Result<()> {
        self.onayli(RTM_DELQDISC, 0, ifindex, None)
            .context("kök qdisc silinemedi")
    }
}

pub fn ifindex(ad: &str) -> Result<i32> {
    let c = std::ffi::CString::new(ad).context("arayüz adı geçersiz")?;
    // SAFETY: c geçerli, NUL sonlu bir C dizgesi.
    let n = unsafe { libc::if_nametoindex(c.as_ptr()) };
    if n == 0 {
        bail!("'{ad}' adlı arayüz yok");
    }
    Ok(n as i32)
}
