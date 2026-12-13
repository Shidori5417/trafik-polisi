# DURUM (bitiş raporu)

Tarih: 2026-12-13 · Aşama: **prototip, ilk dilim**

## Özet

Trafik Polisi: Linux'ta süreç bazlı **egress** hız sınırlayıcı (cgroup v2 + `cgroup_skb` eBPF EDT + `fq`). Öncelik motoru, CLI, TUI, daemon, IPC ve **tam geri alma** yazıldı ve mantık/netlink katmanları test edildi. **eBPF programının canlı çekirdekte yüklenip hız ölçümü yapılması bu ortamda yapılamadı** (aşağıda neden).

## Ne çalışıyor (ve nasıl doğrulandı)

| Parça | Doğrulama | Komut |
| --- | --- | --- |
| EDT zamanlama (`zamanla`), hız ayrıştırma, config, `comm` eşleme, öncelik durum makinesi, IPC, günlük, netlink kodlama, rota ayrıştırma | 62 birim testi, Windows + Linux | `cargo test -p tp-ortak -p tp-cekirdek` |
| TUI (`l`/`L`/`x`, filtre, geçersiz giriş), CLI, `izle --demo` | 5 test (Linux/WSL) + elle duman testi | `cargo test --workspace` |
| fmt / clippy | temiz (`-D warnings`), eBPF kutuları dahil (`bpfel-unknown-none`) | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` |
| Gerçek çekirdekte qdisc geri alma (WSL2 6.18, yetkisiz user+net ns) | **GEÇTİ**: `noqueue → fq → noqueue`; özel `tbf` kökü bozulmadı | `scripts/qdisc-userns-testi.sh` |
| Ölçüm düzeneği | `lo` üzerinde `tc tbf 2mbit` ile doğrulandı: **232798 B/s** ölçüldü (hedef 250000) | `scripts/olcum-duzenegi-testi.sh` |
| İki eBPF nesnesi derleniyor (`aya_build`, nightly + bpf-linker) | derleme başarılı | `cargo +nightly build --workspace` |

## Doğrulanamayanlar (dürüst not)

WSL'de `sudo -n` parola istiyor ("interactive authentication is required"). ORTAK-BRIEF gereği root almak için başka yol (ör. `wsl -u root`) **kullanılmadı**. Bu yüzden:

- eBPF `cgroup_skb` programı **çekirdek doğrulayıcısından geçirilmedi**; `skb->tstamp` yazımı + `fq` ile gerçek hız ölçümü **yapılmadı**.
- `scripts/entegrasyon-testi.sh` (netns+veth, TCP ±%20, UDP ±%25, öncelik motoru, SIGTERM/SIGINT geri alma) yazıldı, `bash -n` ve `py_compile` geçti ama **koşturulmadı**. Sonuç: **ölçüm yok.**
- CI (GitHub Actions): Linux işi (fmt, clippy, test, eBPF lint, yetkisiz userns qdisc testi) ve Windows işi (saf mantık) **yeşil**; root gerektiren entegrasyon testi CI’da yok.

Root'lu makinede çalıştırmak için:

```sh
cargo build --release --workspace
sudo target/release/trafik-polisi kontrol      # yetki/cgroup v2/BTF/sch_fq denetimi
sudo scripts/entegrasyon-testi.sh              # ölçüm + geri alma testi (iperf3 gerekmez, python3 + nsenter yeter)
```

İlk root denemesinde en olası sorunlar: doğrulayıcı reddi (`dmesg`), `skb->tstamp` yazma izni (CAP_SYS_ADMIN), `sch_fq` yüklü değil.

## Eksikler

- Canlı eBPF doğrulaması ve ölçüm sonucu (yukarıda).
- **Açık soketler** eski cgroup'ta kalır: limit taşımadan sonra açılan yeni bağlantılara uygulanır (cgroup v2 davranışı). Çözüm: `sk_storage`/iter ile mevcut soketleri işaretlemek.
- Ingress (indirme) sınırı yok.
- Windows/macOS'ta yalnızca `izle --demo` (derleme yolu doğrulanmadı; `cfg(not(linux))` dalları denenmedi).
- `limitler.rs` içinde kozmetik `use … as _` bırakıntısı; non-Linux derleme temizliği.

## Sıradaki 3 adım

1. `sudo scripts/entegrasyon-testi.sh` ve `trafik-polisi kontrol` ile eBPF'i canlı doğrula; sonucu bu dosyaya yaz, gerekirse ufuk/hata yollarını düzelt.
2. Mevcut soketleri sınıfa dahil et (sk_storage) ve self-hosted/VM CI'da root testini otomatikleştir.
3. Ingress sınırı (ifb) + profil geçişi (oyun/toplantı/indirme) + systemd `app-*.scope` eşlemesi.
