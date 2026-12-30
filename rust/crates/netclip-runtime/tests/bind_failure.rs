use netclip_core::{config::Config, startup_error::BindFailure};
use netclip_runtime::Runtime;
use std::{io, net::TcpListener};

#[test]
fn occupied_listener_reports_exact_port_and_service() {
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let mut config = Config::default();
    config.security.psk = "isolated-test-key".into();
    config.network.listen_host = "127.0.0.1".into();
    config.network.listen_port = port;
    config.network.clip_port = if port == 49151 { 49152 } else { 49151 };
    config.network.file_port = if port == 49153 { 49154 } else { 49153 };
    let error = match Runtime::start(config) {
        Ok((handle, _)) => { handle.shutdown(); panic!("occupied port unexpectedly bound") }
        Err(error) => error,
    };
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
    let bind = error.get_ref().unwrap().downcast_ref::<BindFailure>().unwrap();
    assert_eq!(bind.port, port);
    assert_eq!(bind.service, "输入");
    assert_eq!(bind.source.kind(), io::ErrorKind::AddrInUse);
}
