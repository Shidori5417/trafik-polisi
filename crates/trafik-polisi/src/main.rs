//! trafik-polisi: Linux için süreç bazlı egress bant genişliği sınırlayıcı.

mod kaynak;
mod limitler;
#[cfg(target_os = "linux")]
mod linux;
mod tui;

use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde::Serialize;
use tp_cekirdek::{
    config::VARSAYILAN_SOKET,
    hiz,
    model::{Process, Tracker},
    motor::Hedef,
};

use crate::{kaynak::Source, limitler::Arkauc};

#[derive(Debug, Parser)]
#[command(
    name = "trafik-polisi",
    version,
    about = "Linux için süreç bazlı egress bant genişliği sınırlayıcı (cgroup v2 + eBPF EDT + fq)",
    long_about = None
)]
struct Cli {
    /// Daemon IPC soketi.
    #[arg(long, global = true, env = "TRAFIK_POLISI_SOKET", default_value = VARSAYILAN_SOKET)]
    soket: PathBuf,

    #[command(subcommand)]
    komut: Komut,
}

#[derive(Debug, Subcommand)]
enum Komut {
    /// Daemon'u çalıştır (root). SIGINT/SIGTERM'de tüm değişiklikleri geri alır.
    Calistir {
        /// Yapılandırma dosyası (varsayılan: /etc/trafik-polisi/config.toml).
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Bir PID'e ya da süreç adına egress limiti koy: `limit steam 2mbit`, `limit 1234 500KB/s`.
    Limit {
        /// PID (yalnızca rakam) ya da süreç adı (`comm`, joker `*` desteklenir).
        hedef: String,
        /// Hız: 2mbit, 500kbit, 1.5mbps, 100KB/s, 64KiB/s (birimsiz = bayt/sn).
        hiz: String,
    },
    /// Manuel limiti kaldır (yapılandırma kuralları dosyadan silinir).
    Kaldir {
        /// PID ya da süreç adı.
        hedef: Option<String>,
        /// Tüm manuel limitleri kaldır.
        #[arg(long, conflicts_with = "hedef")]
        hepsi: bool,
    },
    /// Daemon durumunu göster: sınıflar, öncelik kuralları, qdisc, istatistik.
    Durum {
        #[arg(long)]
        json: bool,
    },
    /// Süreç bazlı trafik izleyici (TUI); seçili sürece `l` ile limit koyar.
    Izle {
        /// Çekirdek yerine örnek sayaçları kullan (root gerekmez; limitler yalnızca ekranda).
        #[arg(long)]
        demo: bool,
        /// Her örneği ayrı bir JSON satırı olarak yaz (NDJSON).
        #[arg(long)]
        json: bool,
        /// Tek JSON örneği yaz ve çık.
        #[arg(long, requires = "json", conflicts_with = "samples")]
        once: bool,
        /// Yazılacak JSON örnek sayısı.
        #[arg(long, requires = "json", value_parser = clap::value_parser!(u64).range(1..))]
        samples: Option<u64>,
        /// Örnekleme aralığı (ms).
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u64).range(100..=60_000))]
        interval_ms: u64,
    },
    /// Çalışan daemon'u temiz kapat.
    Dur,
    /// Çökmüş bir daemon'dan kalan cgroup/qdisc değişikliklerini günlükten geri al.
    Temizle,
    /// Sistem gereksinimlerini denetle (root, cgroup v2, BTF, fq).
    Kontrol,
    /// (Geliştirici) Bir arayüzde fq kurup geri alır; netlink katmanını sınar.
    #[command(hide = true)]
    QdiscDene { arayuz: String },
}

#[derive(Serialize)]
pub struct Snapshot {
    pub source: &'static str,
    pub elapsed_ms: u128,
    pub interval_ms: u128,
    pub processes: Vec<Process>,
}

pub struct Monitor {
    pub source: Source,
    pub tracker: Tracker,
    pub arkauc: Arkauc,
    start: Instant,
    previous: Duration,
}

impl Monitor {
    pub fn new(mut source: Source, arkauc: Arkauc) -> Result<Self> {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let baseline = source.counters(Duration::ZERO)?;
        tracker.update(Duration::ZERO, baseline);
        Ok(Self {
            source,
            tracker,
            arkauc,
            start,
            previous: Duration::ZERO,
        })
    }

    pub fn sample(&mut self) -> Result<Snapshot> {
        let elapsed = self.start.elapsed();
        let counters = self.source.counters(elapsed)?;
        let interval = elapsed.saturating_sub(self.previous);
        self.previous = elapsed;
        let mut processes = self.tracker.update(elapsed, counters);
        self.tracker
            .prune_expired(|key| self.source.can_forget(key));
        if !processes.is_empty() {
            let limitli = self.arkauc.limitli_pidler(&tui::adlar(&processes));
            for p in &mut processes {
                p.limit_bayt_sn = limitli.get(&p.key.pid).copied();
            }
        }
        Ok(Snapshot {
            source: self.source.name(),
            elapsed_ms: elapsed.as_millis(),
            interval_ms: interval.as_millis(),
            processes,
        })
    }
}

pub fn schedule_next(previous: Instant, interval: Duration) -> Instant {
    let now = Instant::now();
    let next = previous + interval;
    if next <= now { now + interval } else { next }
}

fn write_json(out: &mut impl Write, mut snapshot: Snapshot) -> Result<()> {
    snapshot.processes.sort_unstable_by_key(|row| row.key);
    let mut body = serde_json::to_vec(&snapshot)?;
    body.push(b'\n');
    out.write_all(&body)?;
    out.flush()?;
    Ok(())
}

fn json_loop(
    monitor: &mut Monitor,
    interval: Duration,
    limit: Option<u64>,
    stopped: &AtomicBool,
) -> Result<()> {
    let mut out = io::stdout().lock();
    let mut count = 0;
    let mut next = Instant::now() + interval;
    while !stopped.load(Ordering::Relaxed) {
        let delay = next.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            thread::sleep(delay.min(Duration::from_millis(100)));
            continue;
        }
        let snapshot = monitor.sample()?;
        if let Err(error) = write_json(&mut out, snapshot) {
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::BrokenPipe)
            {
                break;
            }
            return Err(error);
        }
        count += 1;
        if limit == Some(count) {
            break;
        }
        next = schedule_next(next, interval);
    }
    Ok(())
}

fn izle(
    soket: PathBuf,
    demo: bool,
    json: bool,
    once: bool,
    samples: Option<u64>,
    interval_ms: u64,
) -> Result<()> {
    if !json {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "TUI için terminal gerekir. Satır çıktısı için --json kullanın"
        );
    }
    let stopped = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        use signal_hook::{
            consts::{SIGINT, SIGTERM},
            flag,
        };
        flag::register(SIGINT, Arc::clone(&stopped))?;
        flag::register(SIGTERM, Arc::clone(&stopped))?;
    }
    let interval = Duration::from_millis(interval_ms);
    let source = Source::open(demo)?;
    let mut monitor = Monitor::new(source, Arkauc::yeni(demo, soket))?;
    if json {
        json_loop(
            &mut monitor,
            interval,
            if once { Some(1) } else { samples },
            &stopped,
        )
    } else {
        tui::run(&mut monitor, interval, &stopped)
    }
}

#[cfg(target_os = "linux")]
fn linux_komutu(cli: Cli) -> Result<()> {
    use tp_cekirdek::ipc::{Istek, Yanit};

    use crate::linux::{daemon, istemci};

    let yanit_yaz = |y: Yanit| -> Result<()> {
        match y {
            Yanit::Tamam { mesaj } => {
                println!("{mesaj}");
                Ok(())
            }
            Yanit::Hata { mesaj } => bail!(mesaj),
            Yanit::Durum(_) => bail!("beklenmeyen yanıt"),
        }
    };
    match cli.komut {
        Komut::Calistir { config } => {
            env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
                .init();
            daemon::calistir(config.as_deref(), Some(&cli.soket))
        }
        Komut::Limit { hedef, hiz } => {
            let hiz_bayt_sn = hiz::ayristir(&hiz).map_err(anyhow::Error::from)?;
            let hedef = Hedef::ayristir(&hedef);
            yanit_yaz(istemci::gonder(
                &cli.soket,
                &Istek::Limit { hedef, hiz_bayt_sn },
            )?)
        }
        Komut::Kaldir { hedef, hepsi } => {
            let hedef = match (hedef, hepsi) {
                (Some(h), false) => Some(Hedef::ayristir(&h)),
                (None, true) => None,
                _ => bail!("bir hedef verin ya da --hepsi kullanın"),
            };
            yanit_yaz(istemci::gonder(&cli.soket, &Istek::Kaldir { hedef })?)
        }
        Komut::Dur => yanit_yaz(istemci::gonder(&cli.soket, &Istek::Dur)?),
        Komut::Durum { json } => match istemci::gonder(&cli.soket, &Istek::Durum)? {
            Yanit::Durum(d) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&d)?);
                } else {
                    durum_yaz(&d);
                }
                Ok(())
            }
            Yanit::Hata { mesaj } => bail!(mesaj),
            Yanit::Tamam { mesaj } => {
                println!("{mesaj}");
                Ok(())
            }
        },
        Komut::Temizle => {
            env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
                .init();
            ensure!(
                // SAFETY: argümansız sistem çağrısı.
                unsafe { libc::geteuid() } == 0,
                "root gerekir: `sudo trafik-polisi temizle`"
            );
            let (config, _) = daemon::config_yukle(None)?;
            let yapildi = daemon::artik_temizle(std::path::Path::new(&config.genel.cgroup_kok))?;
            println!(
                "{}",
                if yapildi {
                    "kalıntılar geri alındı"
                } else {
                    "temizlenecek bir şey yok"
                }
            );
            Ok(())
        }
        Komut::Kontrol => {
            let maddeler = linux::kontrol::calistir();
            let mut hepsi = true;
            for m in &maddeler {
                println!(
                    "[{}] {} — {}",
                    if m.tamam { "ok" } else { "!!" },
                    m.ad,
                    m.ayrinti
                );
                hepsi &= m.tamam;
            }
            ensure!(hepsi, "bazı gereksinimler karşılanmıyor");
            Ok(())
        }
        Komut::QdiscDene { arayuz } => qdisc_dene(&arayuz),
        Komut::Izle {
            demo,
            json,
            once,
            samples,
            interval_ms,
        } => {
            if json {
                env_logger::init();
            }
            izle(cli.soket, demo, json, once, samples, interval_ms)
        }
    }
}

#[cfg(target_os = "linux")]
fn qdisc_dene(arayuz: &str) -> Result<()> {
    use crate::linux::{
        netlink_soket::{Soket, ifindex},
        qdisc,
    };
    let mut s = Soket::ac()?;
    let idx = ifindex(arayuz)?;
    let tur =
        |s: &mut Soket| -> Result<String> { Ok(s.kok(idx)?.map_or("(yok)".into(), |q| q.kind)) };
    let once = tur(&mut s)?;
    println!("önce:  {arayuz} kök qdisc = {once}");
    let sonuc = qdisc::fq_kur(&mut s, arayuz)?;
    println!("kur:   {sonuc:?}");
    let aradaki = tur(&mut s)?;
    println!("sonra: {arayuz} kök qdisc = {aradaki}");
    ensure!(
        aradaki == "fq" || matches!(sonuc, qdisc::Sonuc::Atlandi(_)),
        "fq kurulamadı"
    );
    if let qdisc::Sonuc::Kuruldu(k) = &sonuc {
        qdisc::geri_al(&mut s, k)?;
        let geri = tur(&mut s)?;
        println!("geri:  {arayuz} kök qdisc = {geri}");
        ensure!(geri != "fq", "geri alma başarısız: hâlâ fq");
    }
    println!("TAMAM");
    Ok(())
}

#[cfg(target_os = "linux")]
fn durum_yaz(d: &tp_cekirdek::ipc::DurumRaporu) {
    println!("trafik-polisi {} — daemon çalışıyor", d.surum);
    println!("\nArayüzler (egress):");
    if d.arayuzler.is_empty() {
        println!("  (yok)");
    }
    for a in &d.arayuzler {
        let not = a
            .onceki_qdisc
            .as_deref()
            .map_or(String::new(), |o| format!(" (önceki/not: {o})"));
        println!(
            "  {:<12} fq {}{not}",
            a.ad,
            if a.fq_kurulu {
                "kurulu"
            } else {
                "kurulu değil"
            }
        );
    }
    println!("\nÖncelik kuralları:");
    if d.oncelik.is_empty() {
        println!("  (yok)");
    }
    for o in &d.oncelik {
        println!(
            "  {:<20} {}",
            o.ad,
            if o.aktif {
                "AKTİF (hedefler kısılıyor)"
            } else {
                "beklemede"
            }
        );
    }
    println!("\nManuel limitler:");
    if d.manuel.is_empty() {
        println!("  (yok)");
    }
    for m in &d.manuel {
        println!(
            "  {:<20} {}",
            m.hedef.to_string(),
            hiz::bicimle(m.hiz_bayt_sn)
        );
    }
    println!("\nSınıflar:");
    if d.siniflar.is_empty() {
        println!("  (aktif limit yok)");
    } else {
        println!(
            "  {:<26} {:>12} {:>6} {:>10} {:>9} {:>7}  NEDEN",
            "SINIF", "HIZ", "SÜREÇ", "GEÇEN", "ERTELENEN", "DÜŞEN"
        );
    }
    for s in &d.siniflar {
        println!(
            "  {:<26} {:>12} {:>6} {:>10} {:>9} {:>7}  {}",
            s.ad,
            hiz::bicimle(s.hiz_bayt_sn),
            s.pidler.len(),
            tui::format_bytes(u128::from(s.gecen_bayt)),
            s.ertelenen_paket,
            s.dusen_paket,
            s.neden
        );
    }
}

#[cfg(not(target_os = "linux"))]
fn linux_komutu(cli: Cli) -> Result<()> {
    match cli.komut {
        Komut::Izle {
            demo: true,
            json,
            once,
            samples,
            interval_ms,
        } => izle(cli.soket, true, json, once, samples, interval_ms),
        _ => bail!("bu komut yalnızca Linux'ta çalışır (Windows'ta yalnızca `izle --demo`)"),
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    linux_komutu(cli).context("komut başarısız")
}
