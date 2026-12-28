//! A tiny HTTP server for tests.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// Answer every request with the same status line and body after `delay`.
/// Returns the server's address.
pub fn serve(status: &'static str, body: impl Into<String>, delay: Duration) -> String {
    serve_in_turn(status, vec![body.into()], delay)
}

/// The same with a body for each request. The last one stays.
pub fn serve_in_turn(status: &'static str, bodies: Vec<String>, delay: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut turn = 0;
        while let Ok((mut stream, _)) = listener.accept() {
            read_request(&mut stream);
            std::thread::sleep(delay);
            let body = &bodies[turn.min(bodies.len() - 1)];
            turn += 1;
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}")
}

/// Read the whole request. Closing a socket with unread data resets it, and
/// the client would lose the answer.
fn read_request(stream: &mut TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut request = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let text = String::from_utf8_lossy(&request).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let expected = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if body.len() >= expected {
                return;
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(count) => request.extend_from_slice(&buffer[..count]),
        }
    }
}
