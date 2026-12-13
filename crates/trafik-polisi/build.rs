//! Linux hedefinde iki eBPF nesnesini (egress EDT ve sayaç) derleyip OUT_DIR'e koyar.
//! Windows/macOS'ta eBPF derlenmez; Linux'a özgü kod zaten cfg ile dışarıda kalır.
//! `TP_EBPF_ATLA=1` ortam değişkeni, eBPF derlemesini atlayıp boş yer tutucu yazar
//! (yalnızca hızlı `cargo check`/lint içindir; çalışan ikili üretmez).

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=../tp-ortak");
    println!("cargo::rerun-if-changed=../tp-ebpf-egress");
    println!("cargo::rerun-if-changed=../tp-ebpf-sayac");
    println!("cargo::rerun-if-env-changed=TP_EBPF_ATLA");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    if env::var_os("TP_EBPF_ATLA").is_some() {
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        for ad in ["tp-ebpf-egress", "tp-ebpf-sayac"] {
            fs::write(out.join(ad), b"").unwrap();
        }
        return;
    }
    let paketler = ["tp-ebpf-egress", "tp-ebpf-sayac"].map(|name| aya_build::Package {
        name,
        root_dir: Box::leak(format!("../{name}").into_boxed_str()),
        ..Default::default()
    });
    aya_build::build_ebpf(paketler, aya_build::Toolchain::default()).unwrap();
}
