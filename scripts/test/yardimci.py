#!/usr/bin/env python3
"""Entegrasyon testi için TCP/UDP yük üreticisi ve saniyelik ölçüm sunucusu.

Yalnızca test düzeneğidir (üretim koduna girmez). Modlar:
  sunucu   <port> <sure_sn>                  TCP+UDP dinler, her sn alınan baytı yazar: "<epoch_sn> <bayt>"
  gonderici tcp|udp <ip> <port> <sure_sn> <comm> <bekle_sn> <yeniden_sn>
                                              süreç adını <comm> yapar, <bekle_sn> bekler (daemon taşısın diye),
                                              sonra olabildiğince hızlı yollar; <yeniden_sn> > 0 ise TCP bağlantısını
                                              o aralıkla yeniler (cgroup, soketin AÇILDIĞI anda belirlenir)
  bekle    <comm> <sure_sn>                  süreç adını <comm> yapıp uyur (öncelikli süreç taklidi)
"""
import ctypes
import selectors
import socket
import sys
import time

PR_SET_NAME = 15


def ad_ver(ad: str) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    libc.prctl(PR_SET_NAME, ad.encode()[:15], 0, 0, 0)


def sunucu(port: int, sure: float) -> None:
    sel = selectors.DefaultSelector()
    tcp = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    tcp.bind(("0.0.0.0", port))
    tcp.listen(64)
    tcp.setblocking(False)
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    udp.bind(("0.0.0.0", port))
    udp.setblocking(False)
    sel.register(tcp, selectors.EVENT_READ, "kabul")
    sel.register(udp, selectors.EVENT_READ, "udp")
    kovalar: dict[int, int] = {}
    bitis = time.time() + sure
    print("HAZIR", flush=True)
    while time.time() < bitis:
        for anahtar, _ in sel.select(timeout=0.2):
            if anahtar.data == "kabul":
                c, _ = tcp.accept()
                c.setblocking(False)
                sel.register(c, selectors.EVENT_READ, "tcp")
                continue
            try:
                veri = anahtar.fileobj.recv(1 << 18)
            except BlockingIOError:
                continue
            if anahtar.data == "tcp" and not veri:
                sel.unregister(anahtar.fileobj)
                anahtar.fileobj.close()
                continue
            sn = int(time.time())
            kovalar[sn] = kovalar.get(sn, 0) + len(veri)
    for sn in sorted(kovalar):
        print(sn, kovalar[sn])


def gonderici(tur: str, ip: str, port: int, sure: float, comm: str, bekle: float, yeniden: float) -> None:
    ad_ver(comm)
    time.sleep(bekle)
    bitis = time.time() + sure
    parca = b"x" * (65536 if tur == "tcp" else 1400)
    while time.time() < bitis:
        dilim_sonu = min(bitis, time.time() + yeniden) if yeniden > 0 else bitis
        if tur == "tcp":
            s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            try:
                s.connect((ip, port))
                while time.time() < dilim_sonu:
                    s.sendall(parca)
            except OSError:
                time.sleep(0.2)
            finally:
                s.close()
        else:
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            s.connect((ip, port))
            while time.time() < dilim_sonu:
                try:
                    s.send(parca)
                except OSError:
                    time.sleep(0.01)
            s.close()


def main() -> None:
    mod = sys.argv[1]
    if mod == "sunucu":
        sunucu(int(sys.argv[2]), float(sys.argv[3]))
    elif mod == "gonderici":
        a = sys.argv[2:]
        gonderici(a[0], a[1], int(a[2]), float(a[3]), a[4], float(a[5]), float(a[6]))
    elif mod == "bekle":
        ad_ver(sys.argv[2])
        time.sleep(float(sys.argv[3]))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
