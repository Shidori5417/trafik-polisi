//! rtnetlink qdisc mesajlarının **saf** kodlama/çözme katmanı (soket I/O'su
//! `trafik-polisi` ikilisindeki Linux modülündedir). Böylece `tc` komutuna ve
//! harici bir netlink kütüphanesine bağımlı olmadan kök qdisc'i okuyup
//! değiştirebiliriz; bayt düzeni Windows'ta da birim testlenir.

use anyhow::{Result, bail, ensure};

pub const RTM_NEWQDISC: u16 = 36;
pub const RTM_DELQDISC: u16 = 37;
pub const RTM_GETQDISC: u16 = 38;
pub const NLMSG_ERROR: u16 = 2;
pub const NLMSG_DONE: u16 = 3;

pub const NLM_F_REQUEST: u16 = 0x1;
pub const NLM_F_ACK: u16 = 0x4;
pub const NLM_F_ROOT: u16 = 0x100;
pub const NLM_F_MATCH: u16 = 0x200;
pub const NLM_F_DUMP: u16 = NLM_F_ROOT | NLM_F_MATCH;
pub const NLM_F_REPLACE: u16 = 0x100;
pub const NLM_F_CREATE: u16 = 0x400;

pub const TC_H_ROOT: u32 = 0xFFFF_FFFF;
const TCA_KIND: u16 = 1;

const NLMSG_HDR: usize = 16;
const TCMSG: usize = 20;

const fn hizala(n: usize) -> usize {
    (n + 3) & !3
}

/// `RTM_*QDISC` isteği kodlar. `tur`: yeni/sil/al, `bayrak`: NLM_F_*.
#[must_use]
pub fn qdisc_istegi(
    tur: u16,
    bayrak: u16,
    seq: u32,
    ifindex: i32,
    ust: u32,
    handle: u32,
    kind: Option<&str>,
) -> Vec<u8> {
    let mut b = Vec::with_capacity(64);
    b.extend_from_slice(&0u32.to_ne_bytes()); // uzunluk sonradan
    b.extend_from_slice(&tur.to_ne_bytes());
    b.extend_from_slice(&(NLM_F_REQUEST | bayrak).to_ne_bytes());
    b.extend_from_slice(&seq.to_ne_bytes());
    b.extend_from_slice(&0u32.to_ne_bytes()); // port id: çekirdek atar
    // tcmsg
    b.extend_from_slice(&[0u8; 4]); // family + pad
    b.extend_from_slice(&ifindex.to_ne_bytes());
    b.extend_from_slice(&handle.to_ne_bytes());
    b.extend_from_slice(&ust.to_ne_bytes());
    b.extend_from_slice(&0u32.to_ne_bytes()); // info
    if let Some(kind) = kind {
        let yuk = kind.len() + 1; // NUL dahil
        b.extend_from_slice(&((4 + yuk) as u16).to_ne_bytes());
        b.extend_from_slice(&TCA_KIND.to_ne_bytes());
        b.extend_from_slice(kind.as_bytes());
        b.push(0);
        while b.len() % 4 != 0 {
            b.push(0);
        }
    }
    let uzunluk = b.len() as u32;
    b[0..4].copy_from_slice(&uzunluk.to_ne_bytes());
    b
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QdiscBilgi {
    pub ifindex: i32,
    pub handle: u32,
    pub parent: u32,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Yanit {
    Qdisc(QdiscBilgi),
    /// `0` = onay (ACK); aksi halde pozitif errno.
    Hata(i32),
    Bitti,
}

fn u16_oku(b: &[u8], o: usize) -> u16 {
    u16::from_ne_bytes([b[o], b[o + 1]])
}
fn u32_oku(b: &[u8], o: usize) -> u32 {
    u32::from_ne_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Bir `recv` tamponundaki tüm netlink mesajlarını çözer. Tanımadığı türleri atlar.
pub fn yanitlari_coz(tampon: &[u8]) -> Result<Vec<Yanit>> {
    let mut cikti = Vec::new();
    let mut konum = 0;
    while konum + NLMSG_HDR <= tampon.len() {
        let uzunluk = u32_oku(tampon, konum) as usize;
        let tur = u16_oku(tampon, konum + 4);
        ensure!(
            uzunluk >= NLMSG_HDR && konum + uzunluk <= tampon.len(),
            "bozuk netlink mesaj uzunluğu ({uzunluk})"
        );
        let govde = &tampon[konum + NLMSG_HDR..konum + uzunluk];
        match tur {
            NLMSG_DONE => cikti.push(Yanit::Bitti),
            NLMSG_ERROR => {
                ensure!(govde.len() >= 4, "kısa NLMSG_ERROR");
                let hata = i32::from_ne_bytes(govde[0..4].try_into().unwrap());
                cikti.push(Yanit::Hata(-hata));
            }
            RTM_NEWQDISC => cikti.push(Yanit::Qdisc(qdisc_coz(govde)?)),
            _ => {}
        }
        konum += hizala(uzunluk);
    }
    Ok(cikti)
}

fn qdisc_coz(govde: &[u8]) -> Result<QdiscBilgi> {
    ensure!(govde.len() >= TCMSG, "kısa tcmsg");
    let ifindex = i32::from_ne_bytes(govde[4..8].try_into().unwrap());
    let handle = u32_oku(govde, 8);
    let parent = u32_oku(govde, 12);
    let mut kind = None;
    let mut o = TCMSG;
    while o + 4 <= govde.len() {
        let alen = u16_oku(govde, o) as usize;
        let atur = u16_oku(govde, o + 2) & 0x3FFF; // NLA_F_NESTED vb. bayrakları at
        if alen < 4 || o + alen > govde.len() {
            bail!("bozuk özellik uzunluğu");
        }
        if atur == TCA_KIND {
            let ham = &govde[o + 4..o + alen];
            let son = ham.iter().position(|&c| c == 0).unwrap_or(ham.len());
            kind = Some(String::from_utf8_lossy(&ham[..son]).into_owned());
        }
        o += hizala(alen);
    }
    Ok(QdiscBilgi {
        ifindex,
        handle,
        parent,
        kind: kind.unwrap_or_default(),
    })
}

/// Dökümden belirli arayüzün **kök** qdisc'ini bulur.
#[must_use]
pub fn kok_qdisc(yanitlar: &[Yanit], ifindex: i32) -> Option<&QdiscBilgi> {
    yanitlar.iter().find_map(|y| match y {
        Yanit::Qdisc(q) if q.ifindex == ifindex && q.parent == TC_H_ROOT => Some(q),
        _ => None,
    })
}

#[cfg(test)]
mod testler {
    use super::*;

    fn sahte_qdisc_yaniti(ifindex: i32, handle: u32, parent: u32, kind: &str) -> Vec<u8> {
        let mut b = qdisc_istegi(RTM_NEWQDISC, 0, 1, ifindex, parent, handle, Some(kind));
        // istek bayrağını çıkar (yanıtlarda REQUEST yok) — çözücü bayrağa bakmaz.
        b[4..6].copy_from_slice(&RTM_NEWQDISC.to_ne_bytes());
        b
    }

    #[test]
    fn istek_bayt_duzeni() {
        let b = qdisc_istegi(
            RTM_NEWQDISC,
            NLM_F_CREATE | NLM_F_REPLACE | NLM_F_ACK,
            7,
            3,
            TC_H_ROOT,
            0,
            Some("fq"),
        );
        // 16 başlık + 20 tcmsg + (4 + "fq\0" = 7 -> 8)
        assert_eq!(b.len(), 16 + 20 + 8);
        assert_eq!(u32_oku(&b, 0) as usize, b.len());
        assert_eq!(u16_oku(&b, 4), RTM_NEWQDISC);
        assert_eq!(
            u16_oku(&b, 6),
            NLM_F_REQUEST | NLM_F_CREATE | NLM_F_REPLACE | NLM_F_ACK
        );
        assert_eq!(u32_oku(&b, 8), 7);
        assert_eq!(i32::from_ne_bytes(b[20..24].try_into().unwrap()), 3);
        assert_eq!(u32_oku(&b, 28), TC_H_ROOT);
        assert_eq!(u16_oku(&b, 36), 7); // özellik uzunluğu
        assert_eq!(u16_oku(&b, 38), TCA_KIND);
        assert_eq!(&b[40..43], b"fq\0");
        assert_eq!(b[43], 0);
    }

    #[test]
    fn kind_olmayan_istek_hizali() {
        let b = qdisc_istegi(RTM_DELQDISC, 0, 1, 2, TC_H_ROOT, 0, None);
        assert_eq!(b.len(), 16 + 20);
        let b = qdisc_istegi(RTM_GETQDISC, NLM_F_DUMP, 1, 0, 0, 0, None);
        assert_eq!(u16_oku(&b, 6), NLM_F_REQUEST | NLM_F_DUMP);
    }

    #[test]
    fn qdisc_yaniti_cozulur() {
        let mut tampon = sahte_qdisc_yaniti(2, 0x8001_0000, TC_H_ROOT, "fq_codel");
        tampon.extend(sahte_qdisc_yaniti(2, 0, 0xFFFF_FFF1, "pfifo_fast"));
        tampon.extend(sahte_qdisc_yaniti(5, 0, TC_H_ROOT, "noqueue"));
        let mut bitti = vec![0u8; 16];
        bitti[0..4].copy_from_slice(&16u32.to_ne_bytes());
        bitti[4..6].copy_from_slice(&NLMSG_DONE.to_ne_bytes());
        tampon.extend(bitti);
        let y = yanitlari_coz(&tampon).unwrap();
        assert_eq!(y.len(), 4);
        assert_eq!(kok_qdisc(&y, 2).unwrap().kind, "fq_codel");
        assert_eq!(kok_qdisc(&y, 5).unwrap().kind, "noqueue");
        assert!(kok_qdisc(&y, 9).is_none());
        assert_eq!(y[3], Yanit::Bitti);
    }

    #[test]
    fn hata_ve_ack() {
        let mut b = vec![0u8; 16 + 4 + 16];
        let n = b.len() as u32;
        b[0..4].copy_from_slice(&n.to_ne_bytes());
        b[4..6].copy_from_slice(&NLMSG_ERROR.to_ne_bytes());
        b[16..20].copy_from_slice(&(-1i32).to_ne_bytes()); // -EPERM
        assert_eq!(yanitlari_coz(&b).unwrap(), [Yanit::Hata(1)]);
        b[16..20].copy_from_slice(&0i32.to_ne_bytes());
        assert_eq!(yanitlari_coz(&b).unwrap(), [Yanit::Hata(0)]);
    }

    #[test]
    fn bozuk_tampon_reddedilir() {
        let mut b = vec![0u8; 16];
        b[0..4].copy_from_slice(&200u32.to_ne_bytes());
        assert!(yanitlari_coz(&b).is_err());
        assert!(yanitlari_coz(&[1, 2, 3]).unwrap().is_empty());
    }
}
