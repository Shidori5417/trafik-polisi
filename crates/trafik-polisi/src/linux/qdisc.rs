//! Çıkış arayüzlerinde `fq` qdisc'i kurar/geri alır. `fq`, `skb->tstamp`'ı
//! (EDT) onurlandıran ve paketi o ana kadar bekleten qdisc'tir.
//!
//! Güvenlik: yalnızca bilinen "varsayılan" kök qdisc'lerin (noqueue, pfifo_fast,
//! fq_codel, mq, ...) üzerine yazarız; kullanıcının özel ayarlı qdisc'ine (cake, htb,
//! tbf ...) dokunmayız ve o arayüzde limit etkisiz kalır (uyarı verilir).

use anyhow::{Context, Result};
use tp_cekirdek::journal::QdiscKaydi;

use super::netlink_soket::{Soket, ifindex};

/// Üzerine `fq` kurulabilecek kök qdisc türleri.
pub const DEGISTIRILEBILIR: &[&str] = &["noqueue", "noop", "pfifo_fast", "pfifo", "fq_codel", "mq"];
/// Geri alırken açıkça yeniden kurabileceğimiz türler (seçenek gerektirmeyenler).
const YENIDEN_KURULABILIR: &[&str] = &["pfifo_fast", "pfifo", "fq_codel", "mq"];

#[derive(Debug, PartialEq, Eq)]
pub enum Sonuc {
    Kuruldu(QdiscKaydi),
    ZatenFq,
    /// Kullanıcının özel qdisc'i: dokunulmadı.
    Atlandi(String),
}

/// `ad` arayüzünün kök qdisc'ini `fq` yapar.
pub fn fq_kur(soket: &mut Soket, ad: &str) -> Result<Sonuc> {
    let idx = ifindex(ad)?;
    let onceki = soket
        .kok(idx)?
        .map_or_else(|| "noqueue".to_string(), |q| q.kind);
    if onceki == "fq" {
        return Ok(Sonuc::ZatenFq);
    }
    if !DEGISTIRILEBILIR.contains(&onceki.as_str()) {
        return Ok(Sonuc::Atlandi(onceki));
    }
    soket.kok_degistir(idx, "fq").with_context(|| {
        format!("{ad}: fq kurulamadı (sch_fq çekirdek modülü yüklü mü? CAP_NET_ADMIN var mı?)")
    })?;
    Ok(Sonuc::Kuruldu(QdiscKaydi {
        arayuz: ad.to_string(),
        ifindex: idx,
        onceki,
    }))
}

/// Kaydı tutulan bir değişikliği geri alır. Arayüz kaybolduysa sessizce geçer.
pub fn geri_al(soket: &mut Soket, kayit: &QdiscKaydi) -> Result<()> {
    // Arayüz yeniden oluşturulduysa ifindex değişmiştir: ada göre çöz.
    let Ok(idx) = ifindex(&kayit.arayuz) else {
        return Ok(()); // arayüz yok olmuş; geri alınacak bir şey kalmadı
    };
    let Some(simdi) = soket.kok(idx)? else {
        return Ok(());
    };
    if simdi.kind != "fq" {
        // Bizden sonra biri değiştirmiş; ona dokunma.
        return Ok(());
    }
    soket.kok_sil(idx)?;
    // Çekirdek varsayılan qdisc'i kurar; özgününden farklıysa yeniden kurmayı dene.
    let yeni = soket.kok(idx)?.map(|q| q.kind);
    if yeni.as_deref() != Some(kayit.onceki.as_str())
        && YENIDEN_KURULABILIR.contains(&kayit.onceki.as_str())
    {
        soket.kok_degistir(idx, &kayit.onceki)?;
    }
    Ok(())
}
