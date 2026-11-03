//! Test fixtures shared by this crate's unit tests (P3: one home for each fixture).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::client::{Request, Response, Transport, TransportError};
use crate::error::TransportFailure;

/// What a scripted server does with one request.
pub(crate) type Answer = Result<Response, TransportError>;

/// One request as the server received it: the request and its final headers.
pub(crate) type Sent = (Request, Vec<(String, String)>);

/// A Canton error body, as wallet-backend's tests build one (`canton_err`).
pub(crate) fn canton_body(code: &str, cause: &str) -> String {
    json!({"code": code, "cause": cause, "context": {}, "errorCategory": 0}).to_string()
}

/// A 200 answer with a JSON body.
pub(crate) fn ok_json(body: Value) -> Response {
    Response {
        status: 200,
        body: body.to_string().into_bytes(),
    }
}

/// An answer with this status and body.
pub(crate) fn status(code: u16, body: &str) -> Answer {
    Ok(Response {
        status: code,
        body: body.as_bytes().to_vec(),
    })
}

/// No answer at all.
pub(crate) fn lost(failure: TransportFailure) -> Answer {
    Err(TransportError {
        failure,
        detail: "no answer".to_owned(),
    })
}

/// A scripted server: gives its answers in order, then 200 `{"ok": true}`, and records
/// every request it receives.
#[derive(Clone, Default)]
pub(crate) struct Scripted(Arc<Mutex<(VecDeque<Answer>, Vec<Sent>)>>);

impl Scripted {
    /// A server that will give these answers first.
    pub(crate) fn answering(answers: Vec<Answer>) -> Self {
        let server = Scripted::default();
        server.0.lock().unwrap().0.extend(answers);
        server
    }

    /// Every request received so far.
    pub(crate) fn sent(&self) -> Vec<Sent> {
        self.0.lock().unwrap().1.clone()
    }

    /// How many requests it received.
    pub(crate) fn calls(&self) -> usize {
        self.0.lock().unwrap().1.len()
    }
}

impl Transport for Scripted {
    async fn send(&self, request: &Request, headers: &[(String, String)]) -> Answer {
        let mut state = self.0.lock().unwrap();
        state.1.push((request.clone(), headers.to_vec()));
        state
            .0
            .pop_front()
            .unwrap_or_else(|| Ok(ok_json(json!({"ok": true}))))
    }
}
