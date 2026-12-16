#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Network stack boundary: requests, filtering, proxying, rate limiting and
//! downloads.
//!
//! Phase 0 defined the contracts and the pure policies that can be tested
//! without a socket. Phase 2 implements them: `adblock-rust` behind
//! [`FilterEngine`], the transport and the filtering proxy.

pub mod adblock;
pub mod download;
pub mod download_manager;
pub mod error;
pub mod filter;
pub mod http;
pub mod https;
pub mod hyper_client;
pub mod lists;
pub mod lite;
pub mod proxy;
pub mod proxy_server;
pub mod rate;
pub mod request;

pub use adblock::AdblockFilter;
pub use download::{DownloadManager, DownloadProgress, DownloadSpec, DownloadState};
pub use download_manager::HttpDownloads;
pub use error::NetError;
pub use filter::{FilterEngine, FilterStats, FilterVerdict};
pub use http::{HttpClient, HttpRequest, HttpResponse, NetFuture};
pub use https::is_local_host;
pub use https::{HttpsDecision, HttpsOnly};
pub use hyper_client::HyperClient;
pub use lists::{STARTER_LIST, STARTER_LIST_NAME, load_dir, load_starter};
pub use lite::{LiteModePolicy, LiteVerdict};
pub use proxy::{ProxyRouter, ProxyRouterTable, ProxyScope};
pub use proxy_server::{FilteringProxy, ProxyOptions};
pub use rate::{BandwidthLimit, RateLimiter, TokenBucket};
pub use request::{RequestMeta, Verdict};
