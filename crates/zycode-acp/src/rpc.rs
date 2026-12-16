//! JSON-RPC 2.0 over stdio, one message per line (the ACP stdio transport).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// The error of a request: the session service's error, which is a JSON-RPC error.
pub use zycode_session::ServiceError as RpcError;

pub type RpcResult = Result<Value, RpcError>;

/// The agent's side of the connection: what it sends, and the answers it waits for.
pub struct Connection {
    out: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<i64, oneshot::Sender<RpcResult>>>,
    next_id: AtomicI64,
}

impl Connection {
    pub fn new(out: mpsc::UnboundedSender<String>) -> Self {
        Self {
            out,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(0),
        }
    }

    fn send(&self, message: Value) {
        // A closed writer means the client is gone; there is nobody to tell.
        let _ = self.out.send(message.to_string());
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn respond(&self, id: Value, result: RpcResult) {
        match result {
            Ok(value) => self.send(json!({"jsonrpc": "2.0", "id": id, "result": value})),
            Err(error) => self.send(json!({"jsonrpc": "2.0", "id": id, "error": error.to_json()})),
        }
    }

    /// Send a request to the client and wait for its answer. `None`: the connection ended.
    pub async fn request(&self, method: &str, params: Value) -> Option<RpcResult> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        rx.await.ok()
    }

    /// An answer of the client to one of our requests.
    pub fn take_response(&self, message: &Value) {
        let Some(id) = message.get("id").and_then(Value::as_i64) else {
            return;
        };
        let Some(tx) = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
        else {
            return;
        };
        let result = match message.get("error") {
            Some(error) => Err(RpcError {
                code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                data: error.get("data").cloned(),
            }),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = tx.send(result);
    }

    /// Fail every request that still waits (the client went away).
    pub fn drop_pending(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}
