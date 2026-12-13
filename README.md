# Trafik Polisi

**Linux için süreç bazlı bant genişliği sınırlayıcı.** Bir uygulamanın giden trafiğini sınırlar; Discord veya bir oyun açıkken Steam, pacman ya da torrent'i otomatik kısar.

*A per-process egress bandwidth limiter for Linux ("NetLimiter for Linux"): cgroup v2 + eBPF EDT pacing + `fq`, with an automatic priority engine and a terminal monitor.*

![trafik-polisi izle](docs/ekran.png)

## Ne yapar?

- `trafik-polisi limit steam 2mbit`: `steam` adlı süreçleri (alt süreçleriyle birlikte) 2 Mbit/s'e sınırlar.
- **Öncelik kuralları:** öncelikli bir uygulama çalışırken hedef listesindeki uygulamalar kısılır, o uygulama kapanınca limit kalkar.
- **Terminal monitörü:** `trafik-polisi izle` süreç bazında indirme/yükleme hızını gösterir; seçili sürece `l` ile limit konur, `x` ile kaldırılır.
- **Temiz kapanış:** daemon durunca süreçleri eski cgroup'larına taşır, eBPF programını söker ve qdisc'i geri alır. Çökme sonrası için `trafik-polisi temizle` var.

## Gereksinimler

Linux 5.7+, cgroup v2, `sch_fq` ve root yetkisi (ya da `CAP_BPF`, `CAP_NET_ADMIN`, `CAP_SYS_ADMIN`). `trafik-polisi kontrol` bunları denetler.

## Kurulum

[Releases](../../releases) sayfasından `trafik-polisi-*-x86_64-linux.tar.gz` dosyasını indir:

```sh
tar xzf trafik-polisi-*-x86_64-linux.tar.gz
sudo install -m 755 trafik-polisi-*/trafik-polisi /usr/local/bin/
sudo install -D -m 644 trafik-polisi-*/config.ornek.toml /etc/trafik-polisi/config.toml
trafik-polisi kontrol
```

Kaynaktan derlemek için Rust nightly + `rust-src` ve [`bpf-linker`](https://github.com/aya-rs/bpf-linker) gerekir. Adımlar [docs/AYRINTILAR.md](docs/AYRINTILAR.md#kurulum) içinde.

## Kullanım

```sh
sudo trafik-polisi calistir            # daemon
sudo trafik-polisi limit steam 2mbit   # süreç adıyla
sudo trafik-polisi limit 4242 500KB/s  # PID ile
sudo trafik-polisi izle                # terminal monitörü
trafik-polisi izle --demo              # root'suz, örnek veriyle
sudo trafik-polisi kaldir steam
```

## Durum

Prototip (v0.1). Root ile WSL2 çekirdeğinde veth üzerinde canlı test edildi: entegrasyon testinin 21 kontrolünün tamamı geçti, 250 KB/s hedefine karşı yaklaşık 244 KB/s ölçüldü. Gerçek bir ağ kartında ve masaüstü dağıtımında henüz denenmedi. Yalnızca giden trafiği sınırlar.

Nasıl çalıştığı, yapılandırma, güvenlik notları ve testler: [docs/AYRINTILAR.md](docs/AYRINTILAR.md) · [docs/DURUM.md](docs/DURUM.md)

## Lisans

[MIT](LICENSE-MIT) veya [Apache-2.0](LICENSE-APACHE).
