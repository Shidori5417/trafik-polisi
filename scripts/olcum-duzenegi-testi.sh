#!/usr/bin/env bash
# Root GEREKTİRMEZ. Entegrasyon testinin ÖLÇÜM düzeneğini (alıcı, gönderici, saniyelik ölçüm)
# yetkisiz bir user+net namespace içinde, limitleyici olarak çekirdeğin kendi `tc tbf`'si ile doğrular.
# trafik-polisi'nin kendisini sınamaz; yalnızca ölçüm betiklerinin güvenilir olduğunu gösterir.
set -euo pipefail
cd "$(dirname "$0")/.."
YARD="$(readlink -f scripts/test/yardimci.py)"
exec unshare --user --map-root-user --net bash -euc '
  YARD="$0"
  ip link set lo up; ip link set lo mtu 1400   # tbf burst değerinden büyük paketleri atar
  # Tek ad alanında: lo üzerinde tbf ile 2 mbit sınırı koy, TCP gönder, alıcıda ölç.
  tc qdisc add dev lo root tbf rate 2mbit burst 32kbit latency 400ms
  python3 "$YARD" sunucu 5201 12 > /tmp/olcum-duzenek.txt &
  sleep 1
  T0=$(date +%s)
  python3 "$YARD" gonderici tcp 127.0.0.1 5201 9 tp-sender 0 1
  wait
  awk -v t0="$T0" "\$1>=t0+3 && \$1<t0+9 {s+=\$2;n++} END{printf \"tbf 2mbit (250000 B/s) altında ölçülen: %d B/s\\n\", s/6}" /tmp/olcum-duzenek.txt
' "$YARD"
