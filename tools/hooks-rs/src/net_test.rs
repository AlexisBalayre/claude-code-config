use super::*;

fn holds(list: &str, host: &str, port: u16) -> bool {
    listed(&parse(list).expect("a list"), host, port)
}

#[test]
fn an_entry_names_one_host_on_one_port() {
    let list = "Registry.example. cdn.example:8443 *.files.example 10.0.0.1:80 [::1]:9";
    assert!(holds(list, "registry.example", 443));
    assert!(holds(list, "cdn.example", 8443));
    assert!(holds(list, "a.b.files.example", 443));
    assert!(holds(list, "10.0.0.1", 80));
    assert!(holds(list, "::1", 9));
    for (host, port) in [
        ("registry.example", 80),
        ("cdn.example", 443),
        ("files.example", 443),
        ("evilfiles.example", 443),
        ("registry.example.evil", 443),
    ] {
        assert!(!holds(list, host, port), "{host}:{port}");
    }
    // A wildcard is over names: an address that ends like one is not below it.
    assert!(!holds("*.0.1", "127.0.0.1", 443));
}

#[test]
fn a_word_that_names_no_host_is_an_error() {
    for word in [
        "*",
        "a.*.example",
        "https://a.example",
        "a.example/path",
        "a.example:0",
        "a.example:x",
        "::1",
        "[a.example]",
    ] {
        let said = parse(&format!("ok.example {word}")).expect_err(word);
        assert!(said.contains(word), "{said}");
    }
}

#[test]
fn a_name_leads_only_to_a_public_address() {
    for address in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "224.0.0.1",
        "::1",
        "::",
        "fc00::1",
        "fd12::1",
        "fe80::1",
        "::ffff:8.8.8.8",
        "::ffff:127.0.0.1",
    ] {
        assert!(!public(address.parse().expect("an address")), "{address}");
    }
    for address in ["8.8.8.8", "100.128.0.1", "2606:4700::1111"] {
        assert!(public(address.parse().expect("an address")), "{address}");
    }
}

/// Whether `verify`'s seatbelt holds this run with a host list, which closes this machine's own
/// loopback. It says so on the real stderr, where `verify` counts it.
fn loopback_closed() -> bool {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let at = listener.local_addr().expect("an address");
    let closed = std::env::var_os("VERIFY_SANDBOXED").is_some()
        && TcpStream::connect(at)
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied);
    if closed {
        io::stderr()
            .write_all(b"SKIPPED proxy: verify's sandbox closes the loopback\n")
            .expect("say the test is skipped");
    }
    closed
}

#[test]
fn a_listed_name_of_this_machine_is_refused_and_its_listed_address_is_not() {
    if loopback_closed() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("an address").port();
    let list = parse(&format!("localhost:{port} 127.0.0.1:{port}")).expect("a list");

    assert!(dial(&list, "127.0.0.1", port).is_ok());
    assert_eq!(
        dial(&list, "localhost", port).map(drop),
        Err("resolves to a private or local address")
    );
}

/// What the proxy at `port` says to `request`, to the end of the connection.
fn asked(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("reach the proxy");
    write!(stream, "{request}\r\n\r\n").expect("ask");
    let mut said = String::new();
    stream.read_to_string(&mut said).expect("an answer");
    said
}

#[test]
fn the_proxy_carries_a_listed_host_and_refuses_the_rest() {
    if loopback_closed() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let at = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        for mut caller in listener.incoming().flatten() {
            let _ = caller.write_all(b"listed");
        }
    });
    let list = parse(&at.to_string()).expect("a list");
    let port = proxy_on_loopback(list).expect("start the proxy");

    let carried = asked(port, &format!("CONNECT {at} HTTP/1.1"));
    assert!(carried.starts_with("HTTP/1.1 200 "), "{carried}");
    assert!(carried.ends_with("\r\n\r\nlisted"), "{carried}");
    let refused = asked(port, "CONNECT unlisted.invalid:443 HTTP/1.1");
    assert!(refused.starts_with("HTTP/1.1 403 "), "{refused}");
    let plain = asked(port, &format!("GET http://{at}/ HTTP/1.1"));
    assert!(plain.starts_with("HTTP/1.1 405 "), "{plain}");
}
