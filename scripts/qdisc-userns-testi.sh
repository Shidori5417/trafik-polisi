#!/usr/bin/env bash
# Root GEREKTİRMEZ: yetkisiz user+net namespace içinde netlink/qdisc katmanını gerçek
# çekirdeğe karşı sınar (veth üzerinde fq kur -> doğrula -> geri al).
# Kullanım: scripts/qdisc-userns-testi.sh [trafik-polisi ikilisi]
set -euo pipefail
IKILI="${1:-target/debug/trafik-polisi}"
[ -x "$IKILI" ] || { echo "ikili bulunamadı: $IKILI (önce cargo build)"; exit 2; }
IKILI="$(readlink -f "$IKILI")"
exec unshare --user --map-root-user --net bash -euc '
  ip link add tpv0 type veth peer name tpv1
  ip link set tpv0 up; ip link set tpv1 up
  echo "--- başlangıç"; tc qdisc show dev tpv0
  "$0" qdisc-dene tpv0
  echo "--- bitiş"; tc qdisc show dev tpv0
  # Kullanıcıya ait özel qdisc dokunulmamalı:
  tc qdisc replace dev tpv1 root tbf rate 1mbit burst 32kbit latency 400ms
  "$0" qdisc-dene tpv1
  tc qdisc show dev tpv1 | grep -q tbf && echo "tbf korundu: OK"
' "$IKILI"
