//! One-shot connectivity probe with the browser's own HTTP client.
//!
//! A debugging tool: prints whether a raw TCP connect and a HEAD through
//! [`HyperClient`] reach a URL, with timings and the raw error.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use nexus_net::{HttpClient, HttpRequest, HyperClient};
use std::net::TcpStream;
use std::time::Instant;

fn main() {
    let raw = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://192.168.18.100:18082/blob.bin".to_owned());
    let url: url::Url = raw.parse().expect("url");
    let host = url.host_str().expect("host").to_owned();
    let port = url.port_or_known_default().unwrap_or(80);
    match TcpStream::connect((host.as_str(), port)) {
        Ok(_) => println!("tcp connect {host}:{port} ok"),
        Err(err) => println!("tcp connect {host}:{port} failed: {err:?}"),
    }
    let client = HyperClient::new().expect("client");
    let mut request = HttpRequest::get(url.clone());
    request.method = "HEAD".to_owned();
    let started = Instant::now();
    match pollster::block_on(client.send(request)) {
        Ok(response) => println!("HEAD {} in {:?}", response.status, started.elapsed()),
        Err(err) => println!("HEAD failed in {:?}: {err:?}", started.elapsed()),
    }
}
