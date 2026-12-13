#!/usr/bin/env bash
# trafik-polisi uçtan uca entegrasyon testi — ROOT GEREKTİRİR.
#
#   sudo scripts/entegrasyon-testi.sh [ikili]      (varsayılan: target/release/trafik-polisi,
#                                                    yoksa target/debug/trafik-polisi)
#
# Düzenek: iki network namespace (A = gönderen + daemon, B = alıcı) ve aralarında veth.
# Gönderen süreç (comm "tp-sender") olabildiğince hızlı TCP/UDP basar; alıcı saniyelik
# alınan baytı ölçer. Senaryolar:
#   1) manuel limit  : `limit tp-sender 2mbit` -> ölçülen hız ~250 kB/s olmalı, `kaldir` ile eski hıza dönmeli
#   2) öncelik motoru: "tp-prio" çalışınca limit gelmeli, kapanınca (gecikmeyle) kalkmalı
#   3) UDP           : sınırlı hızda, fazlası düşürülerek
#   4) temizlik      : SIGTERM ve SIGINT sonrası cgroup/qdisc/günlük eski haline dönmeli
# Çıkış kodu 0 = tüm iddialar doğrulandı. Sonuçlar stdout'a yazılır.
set -uo pipefail

[ "$(id -u)" = 0 ] || { echo "root gerekir: sudo $0"; exit 2; }
cd "$(dirname "$0")/.."
IKILI="${1:-}"
if [ -z "$IKILI" ]; then
  for a in target/release/trafik-polisi target/debug/trafik-polisi; do [ -x "$a" ] && IKILI="$a" && break; done
fi
[ -x "$IKILI" ] || { echo "ikili yok: cargo build --release"; exit 2; }
IKILI="$(readlink -f "$IKILI")"
YARD="$(readlink -f scripts/test/yardimci.py)"
command -v nsenter >/dev/null || { echo "nsenter (util-linux) gerekli"; exit 2; }
command -v python3 >/dev/null || { echo "python3 gerekli"; exit 2; }
pgrep -x trafik-polisi >/dev/null && { echo "çalışan bir trafik-polisi var; önce durdurun"; exit 2; }

NSA=tp-test-a; NSB=tp-test-b; IPA=10.99.0.1; IPB=10.99.0.2; PORT=5201
HEDEF_HIZ=250000          # 2 mbit = 250 000 bayt/sn
KOK=/sys/fs/cgroup/trafik-polisi-test
TMP="$(mktemp -d)"
SOKET="$TMP/tp.sock"
HATA=0
DAEMON_PID=""

gecti() { echo "  [GEÇTİ] $*"; }
kaldi() { echo "  [KALDI] $*"; HATA=1; }

temizle() {
  [ -n "$DAEMON_PID" ] && kill -TERM "$DAEMON_PID" 2>/dev/null && wait "$DAEMON_PID" 2>/dev/null
  pkill -f "$YARD" 2>/dev/null
  ip netns del $NSA 2>/dev/null; ip netns del $NSB 2>/dev/null
  rmdir "$KOK" 2>/dev/null
  rm -rf "$TMP"
}
trap temizle EXIT

# --- düzenek
ip netns add $NSA && ip netns add $NSB
ip link add tpa type veth peer name tpb
ip link set tpa netns $NSA; ip link set tpb netns $NSB
ip -n $NSA addr add $IPA/24 dev tpa; ip -n $NSB addr add $IPB/24 dev tpb
ip -n $NSA link set tpa up; ip -n $NSB link set tpb up; ip -n $NSA link set lo up; ip -n $NSB link set lo up
NSA_CMD="nsenter --net=/var/run/netns/$NSA"
NSB_CMD="nsenter --net=/var/run/netns/$NSB"
tp() { "$IKILI" --soket "$SOKET" "$@"; }

kok_qdisc() { $NSA_CMD tc qdisc show dev tpa | awk 'NR==1{print $2}'; }
ORIJINAL_QDISC="$(kok_qdisc)"
echo "başlangıç kök qdisc (tpa): $ORIJINAL_QDISC"

yaz_config() { # $1 = çıkış gecikmesi
cat > "$TMP/config.toml" <<CFG
[genel]
cgroup_kok = "$KOK"
arayuzler = ["tpa"]
yoklama_ms = 500
oncelik_cikis_gecikmesi_sn = ${1:-4}
[[oncelik]]
ad = "test"
comm = ["tp-prio"]
hedef = ["tp-sender"]
hiz = "2mbit"
CFG
}

daemon_baslat() {
  $NSA_CMD "$IKILI" --soket "$SOKET" calistir --config "$TMP/config.toml" >"$TMP/daemon.log" 2>&1 &
  DAEMON_PID=$!
  for _ in $(seq 1 50); do [ -S "$SOKET" ] && tp durum >/dev/null 2>&1 && return 0; sleep 0.2; done
  echo "daemon açılmadı:"; cat "$TMP/daemon.log"; exit 1
}

daemon_durdur() { # $1 = sinyal
  kill "-${1:-TERM}" "$DAEMON_PID"; wait "$DAEMON_PID" 2>/dev/null; DAEMON_PID=""
}

ortalama() { # $1=dosya $2=başlangıç_epoch $3,$4 = pencere (sn, göreli) -> bayt/sn
  awk -v t0="$2" -v a="$3" -v b="$4" '$1>=t0+a && $1<t0+b {s+=$2;n++} END{ if(n>0) printf "%d", s/(b-a); else print 0}' "$1"
}

yakinda() { # $1=ölçülen $2=hedef $3=tolerans(%)
  awk -v m="$1" -v h="$2" -v t="$3" 'BEGIN{d=(m-h)/h*100; if(d<0)d=-d; exit !(d<=t)}'
}

alici_baslat() { # $1=süre -> $TMP/olcum.txt, çıktıda T0 (epoch)
  $NSB_CMD python3 "$YARD" sunucu $PORT "$1" >"$TMP/olcum.txt" 2>/dev/null &
  ALICI_PID=$!
  for _ in $(seq 1 50); do grep -q HAZIR "$TMP/olcum.txt" 2>/dev/null && break; sleep 0.1; done
  T0=$(date +%s)
}

echo; echo "== Senaryo 1: manuel limit (TCP) =="
yaz_config 4; daemon_baslat
alici_baslat 30
$NSA_CMD python3 "$YARD" gonderici tcp $IPB $PORT 26 tp-sender 0 1 &
SEND=$!
sleep 4
echo "  limit komutu: $(tp limit tp-sender 2mbit)"
sleep 14
tp durum | sed 's/^/  | /'
echo "  kaldir komutu: $(tp kaldir tp-sender)"
wait $SEND; wait $ALICI_PID
HIZLI1=$(ortalama "$TMP/olcum.txt" "$T0" 1 4)
LIMITLI=$(ortalama "$TMP/olcum.txt" "$T0" 8 17)
HIZLI2=$(ortalama "$TMP/olcum.txt" "$T0" 22 26)
echo "  limitsiz: $HIZLI1 B/s | limitli (hedef $HEDEF_HIZ): $LIMITLI B/s | kaldırıldıktan sonra: $HIZLI2 B/s"
yakinda "$LIMITLI" $HEDEF_HIZ 20 && gecti "limitli hız hedefin ±%20'si içinde" || kaldi "limitli hız hedefin dışında"
[ "$HIZLI1" -gt $((HEDEF_HIZ * 20)) ] && gecti "limit öncesi hız >> limit" || kaldi "limit öncesi hız beklenenden düşük"
[ "$HIZLI2" -gt $((HEDEF_HIZ * 20)) ] && gecti "kaldır sonrası hız eski haline döndü" || kaldi "kaldır sonrası hız dönmedi"
tp durum | grep -q "AKTİF" && kaldi "öncelik kuralı yanlışlıkla aktif" || gecti "öncelik kuralı beklemede"
daemon_durdur TERM

echo; echo "== Senaryo 2: öncelik motoru (tp-prio çalışırken tp-sender kısılır) =="
yaz_config 4; daemon_baslat
alici_baslat 34
$NSA_CMD python3 "$YARD" gonderici tcp $IPB $PORT 30 tp-sender 0 1 &
SEND=$!
sleep 5
$NSA_CMD python3 "$YARD" bekle tp-prio 9 &
PRIO=$!
sleep 4; tp durum | grep -q "AKTİF" && gecti "öncelik kuralı AKTİF oldu" || kaldi "öncelik kuralı aktifleşmedi"
wait $PRIO
wait $SEND; wait $ALICI_PID
HIZLI1=$(ortalama "$TMP/olcum.txt" "$T0" 1 5)
LIMITLI=$(ortalama "$TMP/olcum.txt" "$T0" 9 14)
HIZLI2=$(ortalama "$TMP/olcum.txt" "$T0" 22 30)
echo "  öncesi: $HIZLI1 B/s | prio varken (hedef $HEDEF_HIZ): $LIMITLI B/s | kapandıktan sonra: $HIZLI2 B/s"
yakinda "$LIMITLI" $HEDEF_HIZ 20 && gecti "öncelik aktifken hız hedefin ±%20'si içinde" || kaldi "öncelik aktifken hız hedefte değil"
[ "$HIZLI1" -gt $((HEDEF_HIZ * 20)) ] && gecti "öncelik öncesi hız yüksek" || kaldi "öncelik öncesi hız düşük"
[ "$HIZLI2" -gt $((HEDEF_HIZ * 20)) ] && gecti "öncelikli süreç kapanınca limit kalktı" || kaldi "limit kalkmadı"
daemon_durdur INT

echo; echo "== Senaryo 3: UDP =="
yaz_config 4; daemon_baslat
echo "  limit komutu: $(tp limit tp-sender 2mbit)"
alici_baslat 22
$NSA_CMD python3 "$YARD" gonderici udp $IPB $PORT 16 tp-sender 3 0 &
SEND=$!
wait $SEND; wait $ALICI_PID
UDPHIZ=$(ortalama "$TMP/olcum.txt" "$T0" 6 17)
echo "  UDP ölçülen (hedef $HEDEF_HIZ): $UDPHIZ B/s"
yakinda "$UDPHIZ" $HEDEF_HIZ 25 && gecti "UDP hızı hedefin ±%25'i içinde (fazlası düşürüldü)" || kaldi "UDP hızı hedefte değil"
tp durum --json | grep -o '"dusen_paket": *[0-9]*' | sed 's/^/  | /'

echo; echo "== Senaryo 4: kapanışta geri alma =="
# Senaryo 3'ün manuel limiti hâlâ geçerli: kaldırılmazsa daemon yeni tp-sender sürecini
# "önce" anlık görüntüsü alınmadan yönetilen cgroup'a taşır ve karşılaştırma yanlış olur.
tp kaldir tp-sender >/dev/null
$NSA_CMD python3 "$YARD" bekle tp-sender 60 &
BEKLE=$!
sleep 1.5
BEKLE_ONCE=$(grep '^0::' /proc/$BEKLE/cgroup)
tp limit tp-sender 2mbit >/dev/null; sleep 1.5
[ -d "$KOK" ] && gecti "cgroup kökü oluşturuldu" || kaldi "cgroup kökü yok"
grep -q "$(basename "$KOK")" /proc/$BEKLE/cgroup && gecti "süreç yönetilen cgroup'a taşındı" || kaldi "süreç taşınmadı"
[ "$(kok_qdisc)" = fq ] && gecti "kök qdisc fq oldu" || kaldi "kök qdisc fq değil: $(kok_qdisc)"
daemon_durdur TERM
[ ! -e "$KOK" ] && gecti "SIGTERM sonrası cgroup kökü silindi" || kaldi "cgroup kökü kaldı"
[ "$(kok_qdisc)" = "$ORIJINAL_QDISC" ] && gecti "kök qdisc geri alındı ($ORIJINAL_QDISC)" || kaldi "qdisc geri alınmadı: $(kok_qdisc)"
[ "$(grep '^0::' /proc/$BEKLE/cgroup)" = "$BEKLE_ONCE" ] && gecti "süreç özgün cgroup'una döndü" || kaldi "süreç özgün cgroup'una dönmedi"
[ ! -e /run/trafik-polisi/gunluk.json ] && gecti "günlük silindi" || kaldi "günlük kaldı"
[ ! -e "$SOKET" ] && gecti "IPC soketi silindi" || kaldi "IPC soketi kaldı"
kill $BEKLE 2>/dev/null

echo
if [ $HATA = 0 ]; then echo "SONUÇ: TÜM KONTROLLER GEÇTİ"; else echo "SONUÇ: BAŞARISIZ KONTROLLER VAR"; echo "daemon günlüğü:"; tail -n 30 "$TMP/daemon.log"; fi
exit $HATA
