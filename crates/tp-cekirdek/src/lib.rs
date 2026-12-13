//! trafik-polisi: Linux için süreç bazlı egress bant genişliği sınırlayıcı.
//!
//! Saf mantık modülleri (hız, config, eşleme, motor, ipc, model) her platformda
//! derlenir ve test edilir; çekirdeğe dokunan her şey `linux` modülündedir.

pub mod config;
pub mod eslesme;
pub mod hiz;
pub mod ipc;
pub mod journal;
pub mod model;
pub mod motor;
pub mod netlink;
pub mod rota;
pub mod surec;
