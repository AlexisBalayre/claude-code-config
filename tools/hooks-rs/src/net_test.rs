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
        "[::1]x",
        "[::1]9",
        ":80",
        "*.",
    ] {
        let said = parse(&format!("ok.example {word}")).expect_err(word);
        assert!(said.contains(word), "{said}");
    }
}

#[test]
fn a_hyphen_and_any_spelling_of_an_address_are_read() {
    let list = "my-host_1.example [0:0:0:0:0:0:0:2]";
    assert!(holds(list, "my-host_1.example", 443));
    assert!(holds(list, "::2", 443));
}

#[test]
fn a_head_that_never_ends_is_given_up() {
    assert!(head(&mut io::empty()).is_none());
    let mut endless = io::repeat(b'a').take(1 << 20);
    assert!(head(&mut endless).is_none());
    assert!(endless.limit() > 0, "it read it all");
}

#[test]
fn each_run_has_its_own_password() {
    assert_ne!(secret().expect("one"), secret().expect("another"));
}

#[test]
fn the_proxy_holds_its_port_on_both_loopbacks() {
    if loopback_closed() {
        return;
    }
    if TcpListener::bind("[::1]:0").is_err() {
        io::stderr()
            .write_all(b"SKIPPED proxy: no IPv6 loopback\n")
            .expect("say the test is skipped");
        return;
    }
    let port = proxy_on_loopback(Vec::new(), "s").expect("start the proxy");
    assert!(TcpStream::connect(("::1", port)).is_ok());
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
        "100.127.255.255",
        "0.0.0.0",
        "224.0.0.1",
        "255.255.255.255",
        "ff02::1",
        "::1",
        "::",
        "fc00::1",
        "fd12::1",
        "fe80::1",
        "::ffff:8.8.8.8",
        "::ffff:127.0.0.1",
        "64:ff9b::7f00:1",
        "64:ff9b:1::1",
        "fec0::1",
        "::7f00:1",
        "2001::1",
        "4000::1",
        "2002:7f00:1::1",
        "198.18.0.1",
        "198.19.255.255",
        "240.0.0.1",
    ] {
        assert!(!public(address.parse().expect("an address")), "{address}");
    }
    for address in [
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "198.17.255.255",
        "198.20.0.1",
        "2001:4860:4860::8888",
        "3fff::1",
        "2606:4700::1111",
    ] {
        assert!(public(address.parse().expect("an address")), "{address}");
    }
}

#[test]
fn base64_pads_a_short_group() {
    for (plain, coded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(plain.as_bytes()), coded);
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
    let echo = TcpListener::bind("127.0.0.1:0").expect("listen");
    let echoed = echo.local_addr().expect("an address");
    std::thread::spawn(move || {
        for mut caller in echo.incoming().flatten() {
            let mut five = [0; 5];
            if caller.read_exact(&mut five).is_ok() {
                let _ = caller.write_all(&five);
            }
        }
    });
    let list = parse(&format!("{at} {echoed}")).expect("a list");
    let port = proxy_on_loopback(list, "s3cret").expect("start the proxy");
    let held = |request: &str, user: &[u8]| {
        let auth = base64(user);
        asked(
            port,
            &format!("{request}\r\nProxy-Authorization: Basic {auth}"),
        )
    };
    let knowing = |request: &str| held(request, b"verify:s3cret");
    let connect = format!("CONNECT {at} HTTP/1.1");

    let auth = base64(b"verify:s3cret");
    let low = format!("{connect}\r\nproxy-authorization: Basic {auth}");
    let low = asked(port, &low);
    assert!(low.starts_with("HTTP/1.1 200 "), "{low}");

    let carried = knowing(&connect);
    assert!(carried.starts_with("HTTP/1.1 200 "), "{carried}");
    assert!(carried.ends_with("\r\n\r\nlisted"), "{carried}");
    let refused = knowing("CONNECT unlisted.invalid:443 HTTP/1.1");
    assert!(refused.starts_with("HTTP/1.1 403 "), "{refused}");
    for stranger in [asked(port, &connect), held(&connect, b"verify:guess")] {
        assert!(stranger.starts_with("HTTP/1.1 407 "), "{stranger}");
        assert!(!stranger.contains("listed"), "{stranger}");
    }
    for plain in [
        format!("GET {at} HTTP/1.1"),
        "CONNECT 127.0.0.1 HTTP/1.1".to_string(),
    ] {
        let said = knowing(&plain);
        assert!(said.starts_with("HTTP/1.1 405 "), "{plain}: {said}");
    }
    // Bytes sent along with the request's head reach the host.
    let auth = base64(b"verify:s3cret");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("reach the proxy");
    let request =
        format!("CONNECT {echoed} HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n\r\nhello");
    stream.write_all(request.as_bytes()).expect("ask");
    let mut said = String::new();
    stream.read_to_string(&mut said).expect("an answer");
    assert!(said.ends_with("\r\n\r\nhello"), "{said}");
    // libcurl, which cargo uses, sends the password of the proxy's address by itself.
    let curl = std::process::Command::new("curl")
        .env_clear()
        .args(["--silent", "--show-error", "--proxytunnel", "--noproxy", ""])
        .args(["--max-time", "20", "--http0.9", "--proxy"])
        .arg(format!("http://verify:s3cret@127.0.0.1:{port}"))
        .arg(format!("http://{at}/"))
        .output()
        .expect("run curl");
    assert_eq!(String::from_utf8_lossy(&curl.stdout), "listed", "{curl:?}");
}

#[test]
fn the_canary_tells_a_reached_host_from_a_refused_one() {
    if loopback_closed() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let at = listener.local_addr().expect("an address").to_string();
    assert_eq!(blocked(&at), Err(format!("it connected to {at}")));
    drop(listener);
    assert_eq!(blocked(&at), Ok(()));
    // Elsewhere than the loopback, a refused connection says the network was reached.
    let elsewhere = at.replace("127.0.0.1", "0.0.0.0");
    let refused = TcpStream::connect(&elsewhere)
        .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused);
    assert!(!refused || blocked(&elsewhere).is_err(), "{elsewhere}");
}
