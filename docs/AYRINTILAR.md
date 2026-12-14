# trafik-polisi — ayrıntılı belge

*A per-process **egress** bandwidth limiter for Linux ("NetLimiter for Linux"): cgroup v2 + eBPF EDT pacing + `fq`, with an automatic priority engine ("Discord/game running → throttle Steam, pacman, torrents") and a ratatui monitor where you press `l` to limit the selected process. Everything the daemon changes is rolled back on SIGINT/SIGTERM.*

Linux'ta süreç/uygulama bazında **giden (egress)** trafiği hız sınırlayan bir araç. Discord ya da oyun açıkken Steam/pacman/torrent'in otomatik kısılması, kapanınca limitin kalkması hedeflenir. [trafikci](https://github.com/Shidori5417/trafikci) (eBPF süreç sayaçları + TUI + limit planı iskeleti) ile [Bandwidth-Prioritizer](https://github.com/Shidori5417/Bandwidth-Prioritizer) (öncelik durum makinesi, profiller, sıcak yeniden yüklenen yapılandırma) fikirlerinin Linux'ta gerçekten **paketlere hız uygulayan** birleşimidir.

> **Durum: prototip (ilk dilim).** Mantık katmanı ve netlink/qdisc katmanı test edildi; eBPF yolu WSL2 çekirdeğinde (6.18) root ile veth üzerinde canlı doğrulandı: entegrasyon testinin 21 kontrolünün tamamı geçti. Gerçek bir ağ arayüzünde ve masaüstü dağıtımında henüz denenmedi. Ayrıntı için [Durum ve dürüst notlar](#durum-ve-dürüst-notlar) ve [docs/DURUM.md](DURUM.md).

## Ne yapar?

- `trafik-polisi limit steam 2mbit` → `steam` adlı süreçleri (ve alt süreçlerini) toplamda 2 Mbit/s'e sınırlar.
- `[[oncelik]]` kuralları: öncelikli süreç (`Discord`, `steam_app_*` …) çalışırken `hedef` listesindeki süreçler kısılır; öncelikli süreç kapandıktan birkaç sn sonra limit kalkar (titreşim önleyici gecikme).
- `trafik-polisi izle`: trafikci'den gelen süreç bazlı TCP/UDP monitörü; seçili sürece `l` ile limit konur, `x` ile kaldırılır.
- Daemon kapanırken (SIGINT/SIGTERM, hata, panik) taşıdığı süreçleri özgün cgroup'larına geri koyar, cgroup'ları siler, eBPF programını söker, değiştirdiği qdisc'i geri alır. Çökmeye karşı `trafik-polisi temizle` günlükten (`/run/trafik-polisi/gunluk.json`) her şeyi eski haline döndürür.

## Nasıl çalışır?

```text
 trafik-polisi limit steam 2mbit ─┐          /etc/trafik-polisi/config.toml
 trafik-polisi izle  (l tuşu) ────┼─ Unix soketi (0600, JSON satırı) ─┐
                                  ▼                                   ▼
                       ┌───────────────────── daemon (root) ─────────────────────┐
  /proc yoklaması ───▶ │ Motor (saf mantık): kurallar + öncelik durum makinesi   │
                       │   → Plan { sınıf → hız, pid → sınıf }                   │
                       │ Uygulayıcı: cgroup mkdir · pid taşı · eBPF haritası ·   │
                       │             netlink ile fq kur · günlük (journal)       │
                       └───────┬──────────────────┬──────────────────┬───────────┘
                               ▼                  ▼                  ▼
              /sys/fs/cgroup/trafik-polisi/   BPF_PROG_TYPE_       çıkış arayüzü:
                <sınıf>/ (süreçler burada)    CGROUP_SKB egress    kök qdisc = fq
                                              (EDT: skb->tstamp) ─▶ paketi zamanı gelene
                                                                    kadar bekletir
```

1. **Süreç → cgroup:** hedef PID, daemon'un yönettiği `/sys/fs/cgroup/trafik-polisi/<sınıf>` cgroup'una taşınır (`cgroup.procs`). Bundan sonra fork edilen çocuklar kalıtır; mevcut alt süreçler her yoklamada eşleştirilir.
2. **EDT pacing (eBPF):** kök cgroup'a bağlı tek bir `cgroup_skb/egress` programı, paketin soketinin cgroup kimliğiyle (`bpf_skb_cgroup_id`) sınıfı bulur ve `skb->tstamp`'ı "bu sınıfın hattı boşaldığında" ayarlar. Hız altındaki trafiğe dokunmaz. Gecikme 2 sn'yi aşacaksa paket düşürülür (UDP için doğal davranış). Zamanlama hesabı `tp-ortak` kutusunda **saf Rust** olarak yazılıdır ve her platformda birim testlidir.
3. **fq qdisc:** çıkış arayüzünde kök qdisc `fq` olur (netlink ile, `tc` komutuna bağımlı değil); `fq` paketleri `tstamp` anına kadar bekletir. Etkin limit kalmayınca önceki qdisc geri yüklenir.

### Neden `cgroup_skb` + EDT + `fq`, neden `tc`/HTB değil?

| Seçenek | Artı | Eksi |
| --- | --- | --- |
| **cgroup_skb + EDT + fq** (seçilen) | Tek eBPF programı, sınıf başına HTB ağacı/handle yönetimi yok; hız değişimi tek harita yazımı; TCP ile iyi geçinir (TSQ + pacing); qdisc yalnızca `fq` | `fq` gerekir; paketleri geciktirir (bellek: arayüz başına `fq` sınırları); `skb->tstamp` yazımı `CAP_SYS_ADMIN` ister |
| TC clsact + HTB sınıfları | Klasik, her yerde bilinir | Sınıf/filtre/handle yaşam döngüsü (netlink'te hata ayıklaması zor), cgroup'a göre sınıflama yine eBPF ister, kök qdisc'i HTB yapar (varsayılan `fq_codel`/`mq`'yu bozar) |
| cgroup_skb içinde doğrudan token bucket (policing) | qdisc gerekmez | Fazla paketi **düşürür**; TCP için verimsiz/dalgalı |

Seçim: `fq` kurmak zaten tek bir "kök qdisc değiştir/geri al" işlemi; eBPF tarafı küçük ve saf mantığa yaslıyor; limit değişimi anlık. trafikci'deki token bucket bu yüzden taşınmadı: aynı rolü (`hız → izin`) EDT'nin `zamanla` fonksiyonu üstleniyor.

## Gereksinimler

- Linux ≥ 5.7 (cgroup bpf link), **cgroup v2** (`/sys/fs/cgroup` birleşik hiyerarşi), `CONFIG_BPF_SYSCALL`, `CONFIG_CGROUP_BPF`, `sch_fq` (modül ya da yerleşik). `izle` ayrıca BTF ister (`/sys/kernel/btf/vmlinux`).
- **Root** (ya da `CAP_BPF` + `CAP_NET_ADMIN` + `CAP_SYS_ADMIN` + cgroup yazma yetkisi). `trafik-polisi kontrol` komutu bunları denetler.
- Derleme: Rust ≥ 1.98 (aya 0.16), eBPF için **nightly** + `rust-src` + [`bpf-linker`](https://github.com/aya-rs/bpf-linker).

## Kurulum

```sh
rustup toolchain install nightly --component rust-src
# bpf-linker: cargo install bpf-linker --locked  (ya da GitHub sürümlerinden hazır ikili)
cargo build --release --workspace
sudo install -m 755 -o root -g root target/release/trafik-polisi /usr/local/bin/trafik-polisi
sudo install -d -m 755 /etc/trafik-polisi
sudo install -m 644 docs/config.ornek.toml /etc/trafik-polisi/config.toml
sudo install -m 644 deploy/trafik-polisi.service /etc/systemd/system/trafik-polisi.service
sudo systemctl daemon-reload
sudo systemctl enable --now trafik-polisi
trafik-polisi kontrol
```

Windows/macOS'ta yalnızca saf mantık kutuları ve `izle --demo` anlamlıdır: `cargo test -p tp-ortak -p tp-cekirdek`.

## Kullanım

```sh
sudo trafik-polisi calistir                 # daemon (Ctrl+C / SIGTERM'de her şeyi geri alır)
sudo trafik-polisi limit steam 2mbit        # süreç adıyla (joker: "steam_app_*")
sudo trafik-polisi limit 4242 500KB/s       # PID ile
sudo trafik-polisi durum                    # sınıflar, öncelik kuralları, qdisc, istatistik
sudo trafik-polisi kaldir steam             # manuel limiti kaldır   (--hepsi: hepsini)
sudo trafik-polisi izle                     # TUI: ↑↓ seç · l limit · L yalnız PID · x kaldır · / filtre · ? yardım
trafik-polisi izle --demo                   # root'suz örnek veriyle TUI
sudo trafik-polisi dur                      # daemon'u temiz kapat
sudo trafik-polisi temizle                  # çökmüş daemon'un bıraktıklarını geri al
```

Hız yazımı: `2mbit`, `500kbit`, `1.5mbps` (bit/sn, 10 tabanlı) · `100KB/s`, `2MB/s` (bayt/sn) · `64KiB/s` · birimsiz sayı = bayt/sn. Alt sınır 1 KB/s.

Örnek `durum` çıktısı (**örnek, gerçek ölçüm değildir**):

```text
Sınıflar:
  SINIF                 HIZ  SÜREÇ     GEÇEN ERTELENEN  DÜŞEN  NEDEN
  oncelik-oyun-modu  1.00 Mbit/s   3   12.4 MiB   81020      0  öncelik 'oyun-modu' aktif
```

### Yapılandırma ([örnek](config.ornek.toml))

```toml
[genel]
oncelik_cikis_gecikmesi_sn = 5   # öncelikli süreç kapandıktan sonra limit 5 sn daha sürer
alt_surecler = true              # eşleşen sürecin alt süreçleri de aynı sınıfa alınır

[[limit]]                        # sabit limit
ad = "torrent"
comm = ["qbittorrent", "deluge*"]
hiz = "5mbit"

[[oncelik]]                      # Discord/oyun çalışırken hedefler kısılır
ad = "oyun-modu"
comm = ["Discord", "steam_app_*"]
hedef = ["steam", "pacman", "qbittorrent"]
hiz = "1mbit"
```

Dosya değişince (mtime) ya da `SIGHUP` ile yeniden yüklenir; hatalıysa eski yapılandırma sürer. Süreç adları Linux `comm` alanı (ilk 15 bayt, harf büyüklüğü önemsiz) ile eşleşir. Bir süreç birden çok kurala uyarsa **en düşük hız** kazanır. Öncelikli sürecin kendisi kendi kuralının hedefi olsa bile kısılmaz. Aynı sınıftaki süreçler hızı **paylaşır** (örn. tüm `steam` süreçleri toplam 2 Mbit/s).

## Güvenlik notları

- Daemon **root** ister: eBPF yükler, cgroup oluşturur, kök qdisc'i değiştirir. İkiliyi normal kullanıcıların yazamadığı bir dizine kurun (`/usr/local/bin`), `/etc/trafik-polisi/config.toml` dosyasını da yalnızca root yazabilsin (yapılandırma, hangi süreçlerin taşınacağını belirler).
- IPC soketi `/run/trafik-polisi/` (0700) altında `0600`'dür; yalnızca root konuşabilir. Satır uzunluğu sınırlıdır.
- Korumalar: PID 1, çekirdek iş parçacıkları ve daemon'un kendisi asla taşınmaz; `genel.cgroup_kok` `/sys/fs/cgroup/` altında bir alt dizin olmalıdır (kök cgroup'a asla bağlanılmaz); `comm = ["*"]` reddedilir; öncelik kurallarında boş `hedef` ("diğer her şeyi kıs") bilinçli olarak **desteklenmez** (ssh/DNS gibi sistem süreçlerini kesebilir). Hız alt sınırı 1 KB/s'dir.
- Özel qdisc'e (cake, htb, tbf …) dokunulmaz: yalnızca `noqueue/pfifo_fast/fq_codel/mq/pfifo` kökleri `fq` ile değiştirilir; diğerlerinde o arayüzde limit uygulanmaz ve uyarı verilir.
- Paket içeriği okunmaz/saklanmaz. Program/harita pinlenmez; daemon ölünce çekirdek bağlantıları kendiliğinden kalkar.
- Süreçler sistemd'nin `app-*.scope` cgroup'larından çıkarılıp yönetilen cgroup'a konur (kapanışta geri dönerler). systemd bu süreçleri yeniden yerleştirmez, ancak kaynak muhasebesi (`systemd-cgtop`) o sürede ayrışır.

## Sınırlamalar (bilinen)

- **Yalnızca egress.** Gelen (indirme) trafik sınırlanmaz; TCP indirmesini dolaylı yavaşlatmak ayrı bir iş (ifb/ingress shaping, yol haritasında).
- **Mevcut açık soketler:** Linux, soketin cgroup'unu **soket oluşturulurken** belirler; süreç sonradan taşınsa da açık bağlantıları eski cgroup'ta kalır. Limit, taşımadan sonra açılan **yeni bağlantılara** uygulanır (Steam/pacman/torrent genelde sürekli yeni bağlantı açar). Uzun ömürlü tek bağlantı için sürecin yeniden bağlanması gerekir; eBPF `sk_storage` ile mevcut soketleri işaretlemek yol haritasında.
- Hız, **IP paket uzunluğuyla** ölçülür (başlıklar dahil, Ethernet çerçevesi hariç).
- Kilitsiz pacing durumu: çok çekirdekte iki paket aynı çıkış anını alabilir; hız kısa süreli hafifçe aşılabilir.
- Arayüz başına tek kök qdisc; VPN/tünel arayüzleri `arayuzler` ile açıkça verilmelidir. `otomatik` yalnızca varsayılan rotalı arayüzleri seçer (`lo` ve "unreachable" rotalar hariç).

## Mimari ve kutular

| Kutu | Platform | Görev |
| --- | --- | --- |
| `tp-ortak` | her yerde (`no_std`) | eBPF ↔ kullanıcı alanı veri düzeni, **saf EDT `zamanla()` mantığı** + testleri |
| `tp-cekirdek` | her yerde | hız ayrıştırma, TOML yapılandırma, `comm` eşleme, **politika motoru/öncelik durum makinesi**, IPC protokolü, günlük, netlink mesaj kodlama/çözme, sayaç izleyici (trafikci'den) |
| `tp-ebpf-egress` | eBPF | `cgroup_skb/egress` EDT programı |
| `tp-ebpf-sayac` | eBPF | trafikci'den: TCP/UDP fentry/fexit süreç sayaçları (`izle` için) |
| `trafik-polisi` | Linux (+ `izle --demo`) | CLI (clap), daemon, cgroup/qdisc/eBPF uygulayıcısı, TUI |

Sistem değişikliklerinin tamamı tek yerde (`linux/uygulayici.rs`) yapılır ve tek bir geri alma yolundan (`linux/geri_al.rs`) geri alınır; bu yol normal kapanışta da, `temizle` komutunda da kullanılır.

## Test

```sh
cargo test -p tp-ortak -p tp-cekirdek      # Windows/Linux/macOS: saf mantık (EDT, motor, config, hız, netlink kodlama, IPC, günlük)
cargo test --workspace                     # Linux: + TUI testleri
cargo clippy --workspace --all-targets -- -D warnings
scripts/qdisc-userns-testi.sh              # ROOT GEREKTİRMEZ: gerçek çekirdekte fq kur/geri al + özel qdisc'e dokunmama
scripts/olcum-duzenegi-testi.sh            # ROOT GEREKTİRMEZ: ölçüm düzeneğini tc-tbf ile doğrular
sudo scripts/entegrasyon-testi.sh          # ROOT: netns+veth üzerinde gerçek limit ölçümü (TCP, UDP, öncelik, geri alma)
```

Entegrasyon testi iki network namespace ve bir veth çifti kurar, `tp-sender` adlı süreçle olabildiğince hızlı TCP/UDP basar, alıcıda saniyelik hızı ölçer ve limitin ±%20 içinde uygulandığını, öncelik kuralının devreye girip çıktığını ve SIGTERM/SIGINT sonrası cgroup/qdisc/günlüğün eski haline döndüğünü doğrular. Sonuç sayıları [docs/DURUM.md](DURUM.md)'de.

## Durum ve dürüst notlar

Çalışan ve doğrulananlar:
- Saf mantık: 62 birim testi Windows'ta, tümü Linux'ta geçiyor (EDT zamanlama ve uzun vadeli verim yakınsaması, öncelik durum makinesi, kural eşleme, config doğrulama, hız ayrıştırma, IPC, günlük, netlink kodlama, rota ayrıştırma, TUI).
- **Gerçek çekirdekte (yetkisiz user+net namespace, WSL2 6.18):** netlink ile `noqueue → fq → noqueue` geçişi ve özel `tbf` qdisc'e dokunmama.
- İki eBPF nesnesi nightly + bpf-linker ile derleniyor, `cargo clippy -D warnings` temiz.

**Root ile canlı doğrulama (WSL2 6.18, veth):** `scripts/entegrasyon-testi.sh` 21/21 geçti. 250000 B/s hedefine karşı TCP 244256 B/s, öncelik kuralı 243556 B/s, UDP 245127 B/s ölçüldü; SIGTERM/SIGINT sonrası cgroup, qdisc ve günlük eski haline döndü. Ayrıntılar [DURUM.md](DURUM.md) içinde.

**Doğrulanmayanlar:** gerçek bir fiziksel ağ arayüzü, masaüstü dağıtımı ve uzun süreli çalışma.

## Yol haritası

1. Entegrasyon testini root'lu bir makinede koştur, sonuçları/ayarları (ufuk, hata mesajları) sabitle; CI'a self-hosted/VM tabanlı kök testi ekle.
2. Mevcut soketler: `fentry` + `bpf_sk_storage` ya da `iter/tcp` ile açık bağlantıları da sınıfa al (taşıma sonrası yeniden bağlanma gerekmesin).
3. Ingress sınırı (ifb + eBPF), sınıf içi süreç başına adil paylaşım, systemd `app-*.scope` ile eşleme, profiller (gaming/meeting/download), D-Bus/komut satırından profil geçişi.

## Lisans

[MIT](../LICENSE-MIT) veya [Apache-2.0](../LICENSE-APACHE), tercihinize göre.
