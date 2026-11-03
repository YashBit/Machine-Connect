//! The production transport and wait (BUILD_README §3.1): `reqwest` behind
//! [`Transport`], a jittered `tokio` sleep behind [`Sleeper`].
//!
//! Ported from wallet-backend's `CantonLedgerApiBaseClient.create` (an HTTP client with
//! a base URL and a 20 s timeout) and the submission timeouts in `ledger_api/client.py`
//! (5 s to connect; a submission may wait up to 120 s, set per call with
//! [`Request::with_timeout`]). `httpx`'s separate write and pool timeouts have no
//! `reqwest` equivalent; the total timeout covers both.
//!
//! Plain HTTP only for now, since LocalNet runs on localhost. TLS arrives with DevNet
//! (milestone 10), together with the licences its libraries need in `deny.toml`.
//!
//! This module only moves bytes. What an answer means is decided in `crate::error`, and
//! whether to try again in `crate::client` with `lg-rail`'s policy.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::Duration;

use crate::client::{Body, Method, Request, Response, Sleeper, Transport, TransportError};
use crate::error::TransportFailure;

/// Timeouts for every call, unless a [`Request`] sets its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Connecting to the server.
    pub connect: Duration,
    /// The whole call, from sending the request to the last byte of the answer.
    pub total: Duration,
}

impl Timeouts {
    /// wallet-backend's defaults: 5 s to connect, 20 s for the whole call.
    pub const DEFAULT: Timeouts = Timeouts {
        connect: Duration::from_secs(5),
        total: Duration::from_secs(20),
    };
}

/// Sends requests to one server, the participant or the identity provider, over HTTP.
#[derive(Debug, Clone)]
pub struct HttpTransport {
    http: reqwest::Client,
    base_url: String,
}

impl HttpTransport {
    /// A transport for the server at `base_url`, such as `http://localhost:3975`. Fails
    /// only when the HTTP library can't start, which is a setup error.
    pub fn new(base_url: impl Into<String>, timeouts: Timeouts) -> Result<Self, TransportError> {
        let http = reqwest::Client::builder()
            .connect_timeout(timeouts.connect)
            .timeout(timeouts.total)
            .build()
            .map_err(transport_error)?;
        let base_url = base_url.into().trim_end_matches('/').to_owned();
        Ok(HttpTransport { http, base_url })
    }
}

impl Transport for HttpTransport {
    async fn send(
        &self,
        request: &Request,
        headers: &[(String, String)],
    ) -> Result<Response, TransportError> {
        let url = format!("{}{}", self.base_url, request.path);
        let mut builder = self
            .http
            .request(reqwest_method(request.method), url)
            .query(&request.query);
        for (name, value) in headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        builder = match &request.body {
            Some(Body::Json(json)) => builder
                .header("Content-Type", "application/json")
                .body(json.to_string()),
            Some(Body::Form(fields)) => builder.form(fields),
            None => builder,
        };
        if let Some(timeout) = request.timeout {
            builder = builder.timeout(timeout);
        }
        let response = builder.send().await.map_err(transport_error)?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(transport_error)?.to_vec();
        Ok(Response { status, body })
    }
}

fn reqwest_method(method: Method) -> reqwest::Method {
    match method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
        Method::Put => reqwest::Method::PUT,
        Method::Patch => reqwest::Method::PATCH,
        Method::Delete => reqwest::Method::DELETE,
    }
}

/// Sorts `reqwest`'s failures: a request that couldn't be built never left; a timeout
/// is a timeout; anything else may have reached the server.
fn transport_error(error: reqwest::Error) -> TransportError {
    let failure = if error.is_builder() {
        TransportFailure::NotSent
    } else if error.is_timeout() {
        TransportFailure::Timeout
    } else {
        TransportFailure::ConnectionLost
    };
    TransportError {
        failure,
        detail: error.to_string(),
    }
}

/// Waits a random time between zero and the ceiling ("full jitter", as wallet-backend's
/// `loop_backoff`), so callers that failed together don't all retry together.
#[derive(Debug, Clone, Copy, Default)]
pub struct JitterSleeper;

impl Sleeper for JitterSleeper {
    async fn sleep(&self, ceiling: Duration) {
        tokio::time::sleep(ceiling.mul_f64(random_fraction())).await;
    }
}

/// A random number in [0, 1), good enough to spread retries and never used for secrets.
/// It comes from the standard library's randomly keyed hasher, so it needs no extra
/// dependency.
fn random_fraction() -> f64 {
    let bits = RandomState::new().hash_one(0u8) >> 11;
    bits as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_08_the_wait_is_random_and_below_the_ceiling() {
        let draws: Vec<f64> = (0..100).map(|_| random_fraction()).collect();
        assert!(draws.iter().all(|f| (0.0..1.0).contains(f)));
        let first = draws[0];
        assert!(
            draws.iter().any(|f| (f - first).abs() > f64::EPSILON),
            "the draws vary"
        );
        let ceiling = Duration::from_secs(10);
        assert!(ceiling.mul_f64(random_fraction()) < ceiling);
    }
}
