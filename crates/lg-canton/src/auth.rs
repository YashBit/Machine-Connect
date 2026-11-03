//! Access tokens for the participant (BUILD_README §3.1): a cache in front of the
//! identity provider, behind [`TokenSource`].
//!
//! Ported from wallet-backend's `common/services/idp/auth_headers_manager.py`
//! (`AuthHeadersManager`): a token is reused until 30 s before it expires; when it must
//! be refreshed, one caller fetches it while the others wait for that one;
//! [`TokenSource::invalidate`] forgets it (the client calls it after a 401).
//!
//! The three concerns stay apart: [`TokenCache`] decides *when* to fetch,
//! a [`TokenFetcher`] decides *how* ([`ClientCredentials`]: the OAuth2
//! client-credentials grant our backend uses with Keycloak), and the HTTP call goes
//! through the same [`Transport`] as every Ledger API call.
//! [`StaticToken`] serves a fixed token, for a ledger without an identity provider.
//!
//! Failing to get a token sent nothing to the ledger, so it is always a *definite
//! rejection*: [`RejectionKind::Busy`] when the identity provider can't be reached or is
//! failing (worth retrying later), [`RejectionKind::Unauthorized`] when it refuses us.
//! Tokens and client secrets never appear in `Debug` output or error details.

use std::fmt;
use std::future::Future;
use std::time::{Duration, Instant};

use lg_rail::{LedgerError, RejectionKind};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::client::{Request, TokenSource, Transport};

/// How long before its expiry a token counts as expired (wallet-backend's
/// `skew_leeway`).
pub const EXPIRY_MARGIN: Duration = Duration::from_secs(30);

/// A token as the identity provider issued it.
#[derive(Clone, PartialEq, Eq)]
pub struct FreshToken {
    /// The bearer token.
    pub access_token: String,
    /// How long it is valid, counted from when it arrived.
    pub expires_in: Duration,
}

impl fmt::Debug for FreshToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FreshToken")
            .field("access_token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// Gets a new token from the identity provider.
pub trait TokenFetcher: Send + Sync {
    /// A new token. Failures must be definite rejections: nothing reached the ledger.
    fn fetch(&self) -> impl Future<Output = Result<FreshToken, LedgerError>> + Send;
}

/// Caches the current token in front of a [`TokenFetcher`]. See the module docs.
pub struct TokenCache<F> {
    fetcher: F,
    current: Mutex<Option<Cached>>,
}

struct Cached {
    token: String,
    refresh_at: Instant,
}

impl<F: TokenFetcher> TokenCache<F> {
    /// An empty cache: the first call fetches a token.
    pub fn new(fetcher: F) -> Self {
        TokenCache {
            fetcher,
            current: Mutex::new(None),
        }
    }
}

impl<F> fmt::Debug for TokenCache<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenCache(<redacted>)")
    }
}

impl<F: TokenFetcher> TokenSource for TokenCache<F> {
    async fn token(&self) -> Result<String, LedgerError> {
        // The lock is held while fetching, so only one caller refreshes; the others
        // wait for it and then find the fresh token.
        let mut current = self.current.lock().await;
        if let Some(cached) = current.as_ref()
            && Instant::now() < cached.refresh_at
        {
            return Ok(cached.token.clone());
        }
        let fresh = self.fetcher.fetch().await?;
        let refresh_at = Instant::now() + fresh.expires_in.saturating_sub(EXPIRY_MARGIN);
        let token = fresh.access_token.clone();
        *current = Some(Cached {
            token: fresh.access_token,
            refresh_at,
        });
        Ok(token)
    }

    async fn invalidate(&self) {
        *self.current.lock().await = None;
    }
}

/// Gets tokens with the OAuth2 client-credentials grant (RFC 6749 §4.4): a form POST
/// of `grant_type`, `client_id` and `client_secret` to the token endpoint.
pub struct ClientCredentials<T> {
    transport: T,
    token_path: String,
    client_id: String,
    client_secret: String,
    extra: Vec<(String, String)>,
}

impl<T: Transport> ClientCredentials<T> {
    /// A fetcher posting to `token_path` on `transport`'s server, such as
    /// `/realms/<realm>/protocol/openid-connect/token` on Keycloak.
    pub fn new(
        transport: T,
        token_path: impl Into<String>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
    ) -> Self {
        ClientCredentials {
            transport,
            token_path: token_path.into(),
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            extra: Vec::new(),
        }
    }

    /// Adds a form field the identity provider expects, such as `audience` or `scope`
    /// (which one C8's Keycloak wants is still open: BUILD_README §8).
    pub fn with_field(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra.push((name.into(), value.into()));
        self
    }
}

impl<T> fmt::Debug for ClientCredentials<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientCredentials")
            .field("token_path", &self.token_path)
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl<T: Transport> TokenFetcher for ClientCredentials<T> {
    async fn fetch(&self) -> Result<FreshToken, LedgerError> {
        let mut fields = vec![
            ("grant_type".to_owned(), "client_credentials".to_owned()),
            ("client_id".to_owned(), self.client_id.clone()),
            ("client_secret".to_owned(), self.client_secret.clone()),
        ];
        fields.extend(self.extra.iter().cloned());
        let request = Request::post_form(self.token_path.clone(), fields);
        let response = self.transport.send(&request, &[]).await.map_err(|e| {
            LedgerError::rejected(
                RejectionKind::Busy,
                format!("identity provider unreachable: {}", e.detail),
            )
        })?;
        if !response.is_success() {
            let kind = if response.status >= 500 || response.status == 429 {
                RejectionKind::Busy
            } else {
                RejectionKind::Unauthorized
            };
            return Err(LedgerError::rejected(
                kind,
                format!(
                    "identity provider refused (HTTP {}): {}",
                    response.status,
                    response.text().trim()
                ),
            ));
        }
        read_token(&response.body)
    }
}

/// Reads `access_token` and `expires_in` from a token answer. The body itself is never
/// copied into an error, since it holds the token.
fn read_token(body: &[u8]) -> Result<FreshToken, LedgerError> {
    let unreadable = || {
        LedgerError::rejected(
            RejectionKind::Other,
            "identity provider: unreadable token answer",
        )
    };
    let value: Value = serde_json::from_slice(body).map_err(|_| unreadable())?;
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(unreadable)?;
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_u64)
        .ok_or_else(unreadable)?;
    Ok(FreshToken {
        access_token: access_token.to_owned(),
        expires_in: Duration::from_secs(expires_in),
    })
}

/// A fixed token, for a ledger without an identity provider (a LocalNet set up without
/// OAuth2, or a token made by hand). Never prints the token.
#[derive(Clone)]
pub struct StaticToken(String);

impl StaticToken {
    /// Serves `token` on every call.
    pub fn new(token: impl Into<String>) -> Self {
        StaticToken(token.into())
    }
}

impl fmt::Debug for StaticToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StaticToken(<redacted>)")
    }
}

impl TokenSource for StaticToken {
    async fn token(&self) -> Result<String, LedgerError> {
        Ok(self.0.clone())
    }

    async fn invalidate(&self) {}
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::client::Body;
    use crate::error::TransportFailure;
    use crate::test_support::{Answer, Scripted, lost, status};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Issues `tok-1`, `tok-2`, … each living `lifetime`, and counts its fetches.
    #[derive(Clone)]
    struct Counting {
        fetches: Arc<AtomicU32>,
        lifetime: Duration,
    }

    impl Counting {
        fn living(lifetime: Duration) -> Self {
            Counting {
                fetches: Arc::new(AtomicU32::new(0)),
                lifetime,
            }
        }

        fn fetches(&self) -> u32 {
            self.fetches.load(Ordering::SeqCst)
        }
    }

    impl TokenFetcher for Counting {
        async fn fetch(&self) -> Result<FreshToken, LedgerError> {
            // Let the other callers run, as a real network call would.
            tokio::task::yield_now().await;
            let n = self.fetches.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(FreshToken {
                access_token: format!("tok-{n}"),
                expires_in: self.lifetime,
            })
        }
    }

    fn token_answer(token: &str, expires_in: u64) -> String {
        json!({"access_token": token, "expires_in": expires_in, "token_type": "Bearer"}).to_string()
    }

    fn keycloak(answer: Answer) -> (ClientCredentials<Scripted>, Scripted) {
        keycloak_answering(vec![answer])
    }

    fn keycloak_answering(answers: Vec<Answer>) -> (ClientCredentials<Scripted>, Scripted) {
        let server = Scripted::answering(answers);
        let fetcher = ClientCredentials::new(
            server.clone(),
            "/realms/lg/protocol/openid-connect/token",
            "liquid-gate",
            "s3cret-value",
        );
        (fetcher, server)
    }

    #[tokio::test]
    async fn tok_01_a_token_is_reused_until_30_s_before_it_expires() {
        let long = Counting::living(Duration::from_secs(3600));
        let cache = TokenCache::new(long.clone());
        assert_eq!(cache.token().await.unwrap(), "tok-1");
        assert_eq!(cache.token().await.unwrap(), "tok-1");
        assert_eq!(long.fetches(), 1);

        // A token living no longer than the margin is already due: fetched every time.
        let short = Counting::living(EXPIRY_MARGIN);
        let cache = TokenCache::new(short.clone());
        assert_eq!(cache.token().await.unwrap(), "tok-1");
        assert_eq!(cache.token().await.unwrap(), "tok-2");
        assert_eq!(short.fetches(), 2);
    }

    #[tokio::test]
    async fn tok_02_one_caller_refreshes_while_the_others_wait() {
        let fetcher = Counting::living(Duration::from_secs(3600));
        let cache = TokenCache::new(fetcher.clone());
        let (a, b, c, d) = tokio::join!(cache.token(), cache.token(), cache.token(), cache.token());
        for token in [a, b, c, d] {
            assert_eq!(token.unwrap(), "tok-1");
        }
        assert_eq!(fetcher.fetches(), 1);
    }

    #[tokio::test]
    async fn tok_03_invalidating_forces_a_fresh_token() {
        let fetcher = Counting::living(Duration::from_secs(3600));
        let cache = TokenCache::new(fetcher.clone());
        assert_eq!(cache.token().await.unwrap(), "tok-1");
        cache.invalidate().await;
        assert_eq!(cache.token().await.unwrap(), "tok-2");
        assert_eq!(fetcher.fetches(), 2);
    }

    #[tokio::test]
    async fn tok_04_failing_to_get_a_token_is_a_definite_rejection() {
        let cases = [
            (lost(TransportFailure::Timeout), RejectionKind::Busy),
            (status(503, "down"), RejectionKind::Busy),
            (status(429, "slow down"), RejectionKind::Busy),
            (
                status(401, r#"{"error":"invalid_client"}"#),
                RejectionKind::Unauthorized,
            ),
            (status(400, "bad request"), RejectionKind::Unauthorized),
            (status(200, "not json"), RejectionKind::Other),
            (status(200, r#"{"access_token": ""}"#), RejectionKind::Other),
        ];
        for (answer, kind) in cases {
            let (fetcher, _) = keycloak(answer);
            let error = fetcher.fetch().await.unwrap_err();
            assert!(error.nothing_happened(), "{error}");
            assert_eq!(error.rejection_kind(), Some(kind), "{error}");
        }
        // Through the cache, the failure passes unchanged and nothing is cached.
        let (fetcher, server) = keycloak_answering(vec![
            status(503, "down"),
            status(200, &token_answer("tok-ok", 300)),
        ]);
        let cache = TokenCache::new(fetcher);
        assert!(cache.token().await.is_err());
        assert_eq!(
            cache.token().await.unwrap(),
            "tok-ok",
            "the next call fetches again"
        );
        assert_eq!(server.calls(), 2);
    }

    #[tokio::test]
    async fn tok_05_the_client_credentials_grant_posts_its_form_and_reads_the_token() {
        let (fetcher, server) = keycloak(status(200, &token_answer("kc-1", 300)));
        let fetcher = fetcher.with_field("audience", "participant");
        let token = fetcher.fetch().await.unwrap();
        assert_eq!(token.access_token, "kc-1");
        assert_eq!(token.expires_in, Duration::from_secs(300));

        let sent = server.sent();
        let (request, headers) = &sent[0];
        assert_eq!(request.path, "/realms/lg/protocol/openid-connect/token");
        assert!(
            headers.is_empty(),
            "no Authorization header on the token call"
        );
        let form = |name: &str| match &request.body {
            Some(Body::Form(fields)) => fields
                .iter()
                .find(|(field, _)| field == name)
                .map(|(_, value)| value.clone()),
            _ => None,
        };
        assert_eq!(form("grant_type").as_deref(), Some("client_credentials"));
        assert_eq!(form("client_id").as_deref(), Some("liquid-gate"));
        assert_eq!(form("client_secret").as_deref(), Some("s3cret-value"));
        assert_eq!(form("audience").as_deref(), Some("participant"));
    }

    #[tokio::test]
    async fn tok_06_tokens_and_secrets_never_print() {
        // Two answers: one for the direct fetch, one for the cache's own fetch.
        let answer = || status(200, &token_answer("kc-secret-token", 300));
        let (fetcher, _) = keycloak_answering(vec![answer(), answer()]);
        assert!(!format!("{fetcher:?}").contains("s3cret-value"));
        let token = fetcher.fetch().await.unwrap();
        assert!(!format!("{token:?}").contains("kc-secret-token"));
        let cache = TokenCache::new(fetcher);
        cache.token().await.unwrap();
        assert!(!format!("{cache:?}").contains("kc-secret-token"));
        let fixed = StaticToken::new("fixed-secret-token");
        assert!(!format!("{fixed:?}").contains("fixed-secret-token"));
        assert_eq!(fixed.token().await.unwrap(), "fixed-secret-token");
        // A refusal's detail holds the provider's words, never our secret.
        let (fetcher, _) = keycloak(status(401, r#"{"error":"invalid_client"}"#));
        let error = fetcher.fetch().await.unwrap_err();
        assert!(!error.detail().contains("s3cret-value"));
    }
}
