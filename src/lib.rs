#![cfg_attr(all(feature = "http", feature = "browser"), doc = include_str!("../README.md"))]
#![cfg_attr(
    all(feature = "http", not(feature = "browser")),
    doc = "Async HTTP with independent cookie stores and a pooled transport.

Create a [`Client`], call [`Client::session`] for each identity and build a [`Request`].
Use [`Response::chunk`] for bounded streaming. Enable `browser` as well to use hybrid sessions."
)]
#![cfg_attr(
    all(feature = "browser", not(feature = "http")),
    doc = "Async browser automation over a local DevTools connection.

Start with [`Browser::builder`], require the needed [`Capability`] values and connect once.
Use a fresh [`Context`] for each identity. Enable `http` as well to use hybrid sessions."
)]
#![cfg_attr(
    not(any(feature = "http", feature = "browser")),
    doc = "Common Umbrarum error and protocol types.

Enable `http`, `browser` or both to use the corresponding transports."
)]

pub use bytes::Bytes;
pub use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Version};
pub use tokio_util::sync::CancellationToken;
pub use url::Url;

mod error;
pub use error::{Error, Failure, Result};

#[cfg(any(feature = "http", feature = "browser"))]
mod diagnostics;

#[cfg(any(feature = "http", feature = "browser"))]
mod deadline;

#[cfg(feature = "http")]
mod cookies;
#[cfg(feature = "http")]
pub use cookies::{CookieIssue, SiteContext};

#[cfg(feature = "http")]
mod client;
#[cfg(feature = "http")]
pub use client::{Client, ClientBuilder, HttpSession, Redirect, Request, Response};

#[cfg(feature = "browser")]
mod browser;
#[cfg(feature = "browser")]
pub use browser::filter::{FilterReport, Resource, ResourceFilter};
#[cfg(feature = "browser")]
pub use browser::network::{
    Capture, CaptureReport, CaptureStats, Captured, Exchange, Missing, NetworkRequest,
    NetworkResponse, Subscription, Terminal,
};
#[cfg(feature = "browser")]
pub use browser::network::{EventStream, NetworkEvent, PausedRequest};
#[cfg(feature = "browser")]
pub use browser::{
    Browser, BrowserBuilder, Capability, Context, Engine, Locator, Navigation, Page, Selection,
    WindowSize,
};

#[cfg(all(feature = "http", feature = "browser"))]
mod hybrid;
#[cfg(all(feature = "http", feature = "browser"))]
pub use hybrid::{Direction, HybridSession, TransferReport};
