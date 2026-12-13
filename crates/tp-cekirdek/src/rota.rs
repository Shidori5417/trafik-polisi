//! `/proc/net/route` ve `/proc/net/ipv6_route` içeriğinden varsayılan rotası olan
//! arayüzleri bulur (saf ayrıştırma; dosyayı okumak çağıranın işidir).

use std::collections::BTreeSet;

const RTF_UP: u32 = 0x1;
const RTF_REJECT: u32 = 0x200;

fn bayrak(s: &str) -> u32 {
    u32::from_str_radix(s, 16).unwrap_or(0)
}

/// IPv4: `Iface Destination Gateway Flags ... Mask ...`; varsayılan rota = hedef ve maske 0.
#[must_use]
pub fn ipv4_varsayilan(metin: &str) -> BTreeSet<String> {
    metin
        .lines()
        .skip(1)
        .filter_map(|l| {
            let a: Vec<&str> = l.split_whitespace().collect();
            let uygun = a.len() >= 8
                && a[1] == "00000000"
                && a[7] == "00000000"
                && bayrak(a[3]) & RTF_UP != 0
                && bayrak(a[3]) & RTF_REJECT == 0
                && a[0] != "lo";
            uygun.then(|| a[0].to_string())
        })
        .collect()
}

/// IPv6: `dest(32hex) plen(2hex) src slen nexthop metric refcnt use flags iface`.
/// "unreachable" (RTF_REJECT) varsayılan rotaları ve `lo` yok sayılır.
#[must_use]
pub fn ipv6_varsayilan(metin: &str) -> BTreeSet<String> {
    metin
        .lines()
        .filter_map(|l| {
            let a: Vec<&str> = l.split_whitespace().collect();
            let uygun = a.len() >= 10
                && a[0] == "00000000000000000000000000000000"
                && a[1] == "00"
                && bayrak(a[8]) & RTF_UP != 0
                && bayrak(a[8]) & RTF_REJECT == 0
                && a[9] != "lo";
            uygun.then(|| a[9].to_string())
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
    fn reddedilen_ve_loopback_rotalari_yok_sayilir() {
        let v6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200 lo\n";
        assert!(ipv6_varsayilan(v6).is_empty());
        let v4 = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
                  eth0\t00000000\t0100A8C0\t0000\t0\t0\t100\t00000000\n\
                  lo\t00000000\t00000000\t0001\t0\t0\t0\t00000000\n";
        assert!(
            ipv4_varsayilan(v4).is_empty(),
            "UP bayrağı olmayan ve lo yok sayılır"
        );
    }

    #[test]
    fn ad_gecerliligi() {
        assert!(arayuz_adi_gecerli("eth0"));
        assert!(!arayuz_adi_gecerli(""));
        assert!(!arayuz_adi_gecerli("a/b"));
        assert!(!arayuz_adi_gecerli("0123456789abcdef"));
    }
}
