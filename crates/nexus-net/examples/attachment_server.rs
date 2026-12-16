//! Test origin: serves a 1 MiB attachment with byte ranges.
//!
//! Used to verify the download manager end to end from the shell. One thread per
//! connection, which is what `python -m http.server` does not give us when the
//! browser holds a keep-alive connection open.
//!
//! A test tool, not a product: it panics on a bad bind instead of reporting.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};

fn body() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(1024 * 1024);
    for index in 0..1024 * 1024_u32 {
        bytes.push((index % 251) as u8);
    }
    bytes
}

fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(18082);
    // Loopback by default; `ATT_BIND=0.0.0.0` exposes it for cross-machine tests.
    let host: std::net::IpAddr = std::env::var("ATT_BIND")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
    let listener = TcpListener::bind((host, port)).expect("bind");
    let log_path = std::env::var("ATT_LOG").ok();
    let body = std::sync::Arc::new(body());
    println!("serving on http://127.0.0.1:{port}");
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let body = std::sync::Arc::clone(&body);
        let log_path = log_path.clone();
        std::thread::spawn(move || {
            if let Some(path) = &log_path {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis())
                    .unwrap_or_default();
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .and_then(|mut file| {
                        use std::io::Write as _;
                        writeln!(file, "{now}")
                    });
            }
            let _ = serve(stream, &body);
        });
    }
}

fn serve(mut stream: TcpStream, body: &[u8]) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line == "\r\n" {
            break;
        }
        headers.push(line);
    }
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    if path == "/" {
        let page =
            b"<!doctype html><title>Files</title><h1>Files</h1><a href='/blob.bin'>download</a>";
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n",
            page.len()
        );
        stream.write_all(head.as_bytes())?;
        stream.write_all(page)?;
        return Ok(());
    }

    let range = headers.iter().find_map(|line| {
        let lower = line.trim_end().to_ascii_lowercase();
        lower
            .strip_prefix("range: bytes=")
            .map(|value| value.trim().to_owned())
    });
    if method == "HEAD" {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes())?;
        return Ok(());
    }
    match range.and_then(|value| {
        let (start, end) = value.split_once('-')?;
        Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?))
    }) {
        Some((start, end)) => {
            let end = end.min(body.len().saturating_sub(1));
            let slice = &body[start..=end];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\n\r\n",
                slice.len(),
                body.len()
            );
            stream.write_all(head.as_bytes())?;
            stream.write_all(slice)?;
        }
        None => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=blob.bin\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes())?;
            stream.write_all(body)?;
        }
    }
    Ok(())
}
