//! `/proc/net/route` ve `/proc/net/ipv6_route` içeriğinden varsayılan rotası olan
//! arayüzleri bulur (saf ayrıştırma; dosyayı okumak çağıranın işidir).

use std::collections::BTreeSet;

/// IPv4: `Iface Destination Gateway Flags ... Mask ...`; varsayılan rota = hedef ve maske 0.
#[must_use]
pub fn ipv4_varsayilan(metin: &str) -> BTreeSet<String> {
    metin
        .lines()
        .skip(1)
        .filter_map(|l| {
            let a: Vec<&str> = l.split_whitespace().collect();
            (a.len() >= 8 && a[1] == "00000000" && a[7] == "00000000").then(|| a[0].to_string())
        })
        .collect()
}

/// IPv6: `dest(32hex) plen(2hex) src slen nexthop metric refcnt use flags iface`.
#[must_use]
pub fn ipv6_varsayilan(metin: &str) -> BTreeSet<String> {
    metin
        .lines()
        .filter_map(|l| {
            let a: Vec<&str> = l.split_whitespace().collect();
            (a.len() >= 10 && a[0] == "00000000000000000000000000000000" && a[1] == "00")
                .then(|| a[9].to_string())
        })
        .collect()
}

/// Arayüz adı kabul edilebilir mi? (IFNAMSIZ 16, `/` ve boşluk yok)
#[must_use]
pub fn arayuz_adi_gecerli(ad: &str) -> bool {
    !ad.is_empty() && ad.len() < 16 && !ad.contains(['/', ' ', '\0'])
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn ipv4() {
        let m = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                 eth0\t00000000\t0100A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
                 eth0\t0000A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n\
                 wlan0\t00000000\t0100A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        assert_eq!(
            ipv4_varsayilan(m).into_iter().collect::<Vec<_>>(),
            ["eth0", "wlan0"]
        );
        assert!(ipv4_varsayilan("").is_empty());
    }

    #[test]
    fn ipv6() {
        let m = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe80000000000000aaaaaaaaaaaaaaaa 00000400 00000001 00000000 00000003 eth1\n\
                 fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 eth1\n";
        assert_eq!(ipv6_varsayilan(m).into_iter().collect::<Vec<_>>(), ["eth1"]);
    }

    #[test]
    fn ad_gecerliligi() {
        assert!(arayuz_adi_gecerli("eth0"));
        assert!(!arayuz_adi_gecerli(""));
        assert!(!arayuz_adi_gecerli("a/b"));
        assert!(!arayuz_adi_gecerli("0123456789abcdef"));
    }
}
