#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Network stack boundary: requests, filtering, proxying, rate limiting and
//! downloads.
//!
//! Phase 0 defines the contracts and the pure policies that can be tested
//! without a socket. Phase 2 implements them over `hyper`/`rustls` and
//! `adblock-rust`.

pub mod download;
pub mod error;
pub mod filter;
pub mod http;
pub mod https;
pub mod lite;
pub mod proxy;
pub mod rate;
pub mod request;

pub use download::{DownloadManager, DownloadProgress, DownloadSpec, DownloadState};
pub use error::NetError;
pub use filter::{FilterEngine, FilterStats, FilterVerdict};
pub use http::{HttpClient, HttpRequest, HttpResponse, NetFuture};
pub use https::{HttpsDecision, HttpsOnly};
pub use lite::{LiteModePolicy, LiteVerdict};
pub use proxy::{ProxyRouter, ProxyScope};
pub use rate::{BandwidthLimit, RateLimiter, TokenBucket};
pub use request::{RequestMeta, Verdict};
