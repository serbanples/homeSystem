use std::os::unix::net::UnixDatagram;

use hs_core::systemd::notify;

#[test]
fn sends_state_to_a_socket_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify.sock");
    let listener = UnixDatagram::bind(&path).unwrap();

    notify(path.to_str().unwrap(), "READY=1").unwrap();

    let mut buf = [0u8; 64];
    let n = listener.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"READY=1");
}

#[test]
fn fails_when_nobody_listens() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.sock");
    assert!(notify(missing.to_str().unwrap(), "READY=1").is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn sends_state_to_an_abstract_socket() {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};

    let name = format!("hs-core-notify-test-{}", std::process::id());
    let addr = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let listener = UnixDatagram::bind_addr(&addr).unwrap();

    notify(&format!("@{name}"), "READY=1\nSTATUS=up").unwrap();

    let mut buf = [0u8; 64];
    let n = listener.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"READY=1\nSTATUS=up");
}
