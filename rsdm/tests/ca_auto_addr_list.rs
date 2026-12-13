//! `CaPlugin::with_addresses` searches only the given addresses: the auto
//! address list is off. A decoy server sits where the auto list would search
//! (`EPICS_CA_SERVER_PORT`); the variable is process-wide, which is why this
//! is the only test in its binary.

#![cfg(feature = "ca")]

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use epics_ca_rs::EpicsValue;
use epics_ca_rs::server::{CaServer, CaServerBuilder};
use rsdm::{CaPlugin, Engine};

fn wait_for(mut cond: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    cond()
}

fn free_udp_port() -> u16 {
    let port = UdpSocket::bind("0.0.0.0:0")
        .expect("probe a free UDP port")
        .local_addr()
        .expect("probed port")
        .port();
    assert_ne!(port, 5064, "the decoy must not take the shared CA port");
    port
}

/// Start `builder`'s server on `rt` and return its UDP search port.
fn serve(rt: &tokio::runtime::Runtime, builder: CaServerBuilder) -> u16 {
    let server = rt
        .block_on(builder.build())
        .expect("build in-process CA server");
    let port = server.udp_port();
    rt.spawn(async move {
        let _ = server.run().await;
    });
    port
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

#[test]
fn with_addresses_turns_the_auto_address_list_off() {
    let decoy_port = {
        let port = free_udp_port();
        // SAFETY: the only test in this binary, and no thread or runtime of
        // its own exists yet.
        unsafe { std::env::set_var("EPICS_CA_SERVER_PORT", port.to_string()) };
        port
    };

    let server_rt = tokio::runtime::Runtime::new().expect("server runtime");
    serve(
        &server_rt,
        CaServer::builder()
            .port(decoy_port)
            .tcp_port(0)
            .pv("rsdm:aal:decoy", EpicsValue::Double(2.0)),
    );
    let real_port = serve(
        &server_rt,
        CaServer::builder()
            .port(0)
            .pv("rsdm:aal:real", EpicsValue::Double(1.0)),
    );
    std::thread::sleep(Duration::from_millis(300));

    // The decoy answers when searched directly, so its silence below is the
    // client's doing.
    let direct = Engine::new();
    direct.register_plugin(Arc::new(CaPlugin::with_addresses(vec![loopback(
        decoy_port,
    )])));
    let decoy_direct = direct.connect("ca://rsdm:aal:decoy").expect("connect");
    assert!(
        wait_for(|| decoy_direct.is_connected(), Duration::from_secs(5)),
        "the decoy never answered a direct search"
    );

    let engine = Engine::new();
    engine.register_plugin(Arc::new(CaPlugin::with_addresses(vec![loopback(
        real_port,
    )])));
    let real = engine.connect("ca://rsdm:aal:real").expect("connect");
    let decoy = engine.connect("ca://rsdm:aal:decoy").expect("connect");
    assert!(
        wait_for(|| real.is_connected(), Duration::from_secs(5)),
        "the given address never answered"
    );
    assert!(
        !wait_for(|| decoy.is_connected(), Duration::from_secs(2)),
        "the decoy, reachable only through the auto address list, answered"
    );
}
