use super::platform::Process;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Command, Stdio};

#[test]
#[ignore = "subprocess fixture for the established socket ownership test"]
fn child_accepts_fixture_connection() {
    if std::env::var_os("KW_TEST_PEER_CHILD").is_none() {
        return;
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    println!("KW_LOOPBACK_PORT={}", listener.local_addr().unwrap().port());
    std::io::stdout().flush().unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    println!("KW_ACCEPTED");
    std::io::stdout().flush().unwrap();
    let mut data = Vec::new();
    socket.read_to_end(&mut data).unwrap();
    assert!(data.is_empty());
}

#[test]
fn only_the_living_child_with_the_exact_established_server_socket_matches() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "child_accepts_fixture_connection",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("KW_TEST_PEER_CHILD", "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(Result::unwrap);
    let port = output
        .find_map(|line| line.split("KW_LOOPBACK_PORT=").nth(1)?.parse::<u16>().ok())
        .unwrap();
    let identity = Process::capture(child.id()).unwrap();
    let client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let ephemeral = client.local_addr().unwrap().port();
    assert!(output.any(|line| line.contains("KW_ACCEPTED")));
    assert!(identity.owns_connection(port, ephemeral).unwrap());
    assert!(!identity.owns_connection(port, 0).unwrap());
    assert!(!Process::capture(std::process::id())
        .unwrap()
        .owns_connection(port, ephemeral)
        .unwrap());
    drop(client);
    assert!(child.wait().unwrap().success());
    assert!(!identity.owns_connection(port, ephemeral).unwrap_or(false));
}
