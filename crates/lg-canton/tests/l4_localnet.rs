//! LocalNet smoke test (level L4): the participant answers us, with our token, and runs
//! the Canton version whose spec we pin (`third_party/canton/VERSION`).
//!
//! Ignored by default. With LocalNet up, run it with a Keycloak client:
//!
//! ```text
//! LG_LEDGER_URL=http://localhost:<json-api-port> \
//! LG_TOKEN_URL=http://localhost:<keycloak-port> \
//! LG_TOKEN_PATH=/realms/<realm>/protocol/openid-connect/token \
//! LG_CLIENT_ID=<client> LG_CLIENT_SECRET=<secret> \
//! cargo test -p lg-canton --test l4_localnet -- --ignored --nocapture
//! ```
//!
//! or with a fixed token instead of the last four settings: `LG_LEDGER_TOKEN=<token>`.

#![allow(clippy::expect_used, missing_docs)]

use lg_canton::{
    Client, ClientCredentials, HttpTransport, JitterSleeper, Request, StaticToken, Timeouts,
    TokenCache,
};
use lg_rail::{Call, RetryPolicy};

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}: see this file's docs"))
}

#[tokio::test]
#[ignore = "needs LocalNet: see this file's docs"]
async fn lnt_01_the_participant_answers_with_our_token() {
    let ledger = HttpTransport::new(setting("LG_LEDGER_URL"), Timeouts::DEFAULT)
        .expect("HTTP client starts");
    let request = Request::get("/v2/version");
    let answer = match std::env::var("LG_LEDGER_TOKEN") {
        Ok(token) => {
            Client::new(ledger, StaticToken::new(token), JitterSleeper)
                .json(&request, Call::read(), &RetryPolicy::DEFAULT)
                .await
        }
        Err(_) => {
            let idp = HttpTransport::new(setting("LG_TOKEN_URL"), Timeouts::DEFAULT)
                .expect("HTTP client starts");
            let fetcher = ClientCredentials::new(
                idp,
                setting("LG_TOKEN_PATH"),
                setting("LG_CLIENT_ID"),
                setting("LG_CLIENT_SECRET"),
            );
            Client::new(ledger, TokenCache::new(fetcher), JitterSleeper)
                .json(&request, Call::read(), &RetryPolicy::DEFAULT)
                .await
        }
    }
    .expect("the participant answers with our token");
    let version = answer["version"].as_str().unwrap_or_default();
    println!("participant JSON Ledger API version: {version}");
    assert!(
        version.starts_with("3.4"),
        "LocalNet should run Canton 3.4.x to match the spec we pin; it runs {version:?}"
    );
}
