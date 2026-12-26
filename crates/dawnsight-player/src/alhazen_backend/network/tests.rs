use super::*;

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn page_scope_and_expiry_are_rechecked_for_every_path() {
    let page = url("https://media.example/view?id=private");
    let target = url("https://cdn.media.example/v/stream");
    let jar = concat!(
        "# Netscape HTTP Cookie File\n",
        ".media.example\tTRUE\t/\tTRUE\t0\tsession\tone\n",
        "#HttpOnly_cdn.media.example\tFALSE\t/v\tTRUE\t500\tticket\ttwo\n",
        "media.example\tFALSE\t/\tFALSE\t0\thostonly\tdrop\n",
        ".media.example\tTRUE\t/\tTRUE\t10\texpired\tdrop\n",
        ".notmedia.example\tTRUE\t/\tTRUE\t0\tmismatch\tdrop\n",
        "cdn.media.example\tFALSE\t/\tTRUE\t0\tbad\tdrop; extra=1\n",
        "unrelated.example\tFALSE\t/\tTRUE\t0\tunrelated\tdrop\n"
    );
    let policy = Policy::new(&target, Some(&page), None, None, jar);
    assert_eq!(policy.referrer.as_deref(), Some("https://media.example/"));
    assert_eq!(
        policy.cookie_header(&target, 100).as_deref(),
        Some("ticket=two; session=one")
    );
    assert_eq!(
        policy.cookie_header(&target, 500).as_deref(),
        Some("session=one")
    );
    assert_eq!(
        policy
            .cookie_header(&url("https://cdn.media.example/video"), 100)
            .as_deref(),
        Some("session=one")
    );
    for outside in [
        "https://unrelated.example/",
        "https://cdn.media.example:8080/",
        "http://cdn.media.example/",
    ] {
        let outside = url(outside);
        assert!(policy.cookie_header(&outside, 100).is_none());
    }
    for outside in ["https://unrelated.example/", "http://cdn.media.example/"] {
        let outside = url(outside);
        assert!(Policy::new(&outside, Some(&page), None, None, jar)
            .cookies
            .is_empty());
    }
}

#[test]
fn untrusted_headers_and_downgrades_do_not_expose_the_page() {
    let page = url("https://site.example/watch?secret=1#fragment");
    let policy = Policy::new(
        &page,
        Some(&page),
        Some("https://u:p@other.invalid/"),
        Some("UA\r\nCookie: secret"),
        "",
    );
    assert!(policy.user_agent.is_none());
    assert_eq!(
        policy.referrer.as_deref(),
        Some("https://site.example/watch")
    );
    assert!(referrer(page.as_str(), &url("http://site.example/")).is_none());
    assert!(referrer("file:///private", &page).is_none());
    assert!(!matches_path("/media-other", "/media"));
    assert!(!in_domain("evilexample", "example"));
    assert!(parse_cookie("example\tFALSE\t/\tTRUE\t0\tname\tsecure", "example", false).is_none());
}

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn request(listener: &TcpListener) -> (TcpStream, String) {
    let deadline = Instant::now() + Duration::from_secs(5);
    listener.set_nonblocking(true).unwrap();
    let socket = loop {
        if let Ok((socket, _)) = listener.accept() {
            break socket;
        }
        assert!(Instant::now() < deadline, "missing media request");
        std::thread::sleep(Duration::from_millis(5));
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut headers).unwrap() > 0);
    }
    (socket, headers.to_ascii_lowercase())
}

fn test_policy(target: &Url) -> Arc<Policy> {
    let jar = "127.0.0.1\tFALSE\t/private\tFALSE\t0\tkey\tlocal\n";
    Arc::new(Policy::new(
        target,
        Some(target),
        None,
        Some("test-agent"),
        jar,
    ))
}

#[test]
fn redirects_recompute_path_and_do_not_forward_the_session_to_another_origin() {
    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = url(&format!(
        "http://{}/private?sig=signed",
        first.local_addr().unwrap()
    ));
    let worker = std::thread::spawn(move || {
        let (mut socket, first_headers) = request(&first);
        assert!(first_headers.contains("\r\ncookie: key=local\r\n"));
        assert!(first_headers.contains("\r\nuser-agent: test-agent\r\n"));
        assert!(first_headers.contains("\r\nreferer: http://127.0.0.1:"));
        write!(socket, "HTTP/1.1 302 Found\r\nLocation: /public\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let (mut socket, same_site) = request(&first);
        assert!(!same_site.contains("\r\ncookie:"));
        assert!(same_site.contains("\r\nuser-agent: test-agent\r\n"));
        write!(socket, "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{}/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", other.local_addr().unwrap()).unwrap();
        let (mut socket, cross_site) = request(&other);
        for secret in ["cookie:", "referer:", "test-agent", "signed"] {
            assert!(!cross_site.contains(secret));
        }
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
        )
        .unwrap();
    });
    let mut source = stream::Stream::open(target.clone(), test_policy(&target)).unwrap();
    let mut data = Vec::new();
    source.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"ok");
    worker.join().unwrap();
}

#[test]
fn range_reopen_and_truncated_response_keep_auth_and_reject_wrong_offsets() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = url(&format!(
        "http://{}/private?sig=signed",
        listener.local_addr().unwrap()
    ));
    let worker = std::thread::spawn(move || {
        for (expected, actual, body) in [
            (0, 0, "a"),
            (1, 1, "b"),
            (300000, 300000, "c"),
            (0, 0, "a"),
            (400000, 0, "x"),
        ] {
            let (mut socket, headers) = request(&listener);
            assert!(headers.contains(&format!("\r\nrange: bytes={expected}-\r\n")));
            assert!(headers.contains("\r\ncookie: key=local\r\n"));
            assert!(headers.contains("\r\nuser-agent: test-agent\r\n"));
            write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {actual}-499999/500000\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", 500000 - actual).unwrap();
        }
    });
    let mut source = stream::Stream::open(target.clone(), test_policy(&target)).unwrap();
    let mut buf = [0; 2];
    source.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"ab");
    source.seek(SeekFrom::Start(300000)).unwrap();
    source.read_exact(&mut buf[..1]).unwrap();
    assert_eq!(buf[0], b'c');
    let mut second = source.reopen().unwrap();
    second.read_exact(&mut buf[..1]).unwrap();
    assert_eq!(buf[0], b'a');
    second.seek(SeekFrom::End(-100000)).unwrap();
    let err = second.read(&mut buf).unwrap_err();
    assert!(!format!("{err:?}").contains("signed"));
    worker.join().unwrap();
}

#[test]
fn chunked_ranges_cannot_inject_bytes_beyond_the_declared_end() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = url(&format!("http://{}/media", listener.local_addr().unwrap()));
    let worker = std::thread::spawn(move || {
        for (from, payload) in [(0, "abXX"), (2, "cdXX")] {
            let (mut socket, headers) = request(&listener);
            assert!(headers.contains(&format!("\r\nrange: bytes={from}-\r\n")));
            write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/4\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\n{payload}\r\n0\r\n\r\n", from + 1).unwrap();
        }
    });
    let mut source = stream::Stream::open(target.clone(), test_policy(&target)).unwrap();
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abcd");
    worker.join().unwrap();
}
