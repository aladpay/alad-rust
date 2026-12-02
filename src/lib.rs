//! Official Rust client for the [Alad](https://alad.et) payments API — hosted
//! checkout and payment verification for Ethiopian banks and wallets.
//!
//! ```no_run
//! use alad::{Client, CheckoutParams};
//!
//! let client = Client::new("lk_live_...");
//! let checkout = client.create_checkout(CheckoutParams {
//!     amount: Some(250.0),
//!     success_url: Some("https://shop.example/success".into()),
//!     callback_url: Some("https://shop.example/webhooks/alad".into()),
//!     ..Default::default()
//! })?;
//! println!("Send the payer to: {:?}", checkout.pay_url);
//! # Ok::<(), alad::Error>(())
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const DEFAULT_BASE_URL: &str = "https://api.alad.et";
pub const VERSION: &str = "0.1.0";

/// Errors returned by the client.
#[derive(Debug)]
pub enum Error {
    /// A non-2xx API response.
    Api {
        status: u16,
        message: String,
        body: Value,
    },
    /// Transport/network failure.
    Transport(String),
    /// Response body could not be decoded.
    Decode(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Api {
                status, message, ..
            } => write!(f, "alad api error {status}: {message}"),
            Error::Transport(e) => write!(f, "alad transport error: {e}"),
            Error::Decode(e) => write!(f, "alad decode error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// HTTP transport abstraction, so the client can be tested without real I/O.
pub trait Transport: Send + Sync {
    /// Returns `(status_code, body)` for any response, including non-2xx.
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<(u16, String), Error>;
}

/// Default transport backed by `ureq`.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .build(),
        }
    }
}

impl Transport for UreqTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<(u16, String), Error> {
        let mut req = self.agent.request(method, url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let resp = match body {
            Some(b) => req.send_string(b),
            None => req.call(),
        };
        match resp {
            Ok(r) => {
                let status = r.status();
                let text = r
                    .into_string()
                    .map_err(|e| Error::Transport(e.to_string()))?;
                Ok((status, text))
            }
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                Ok((code, text))
            }
            Err(e) => Err(Error::Transport(e.to_string())),
        }
    }
}

/// Alad API client.
pub struct Client {
    api_key: String,
    base_url: String,
    transport: Box<dyn Transport>,
}

impl Client {
    /// Create a client with the production base URL and the default transport.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_options(
            api_key,
            DEFAULT_BASE_URL,
            Box::new(UreqTransport::default()),
        )
    }

    /// Create a client with a custom base URL and/or transport.
    pub fn with_options(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        transport: Box<dyn Transport>,
    ) -> Self {
        let mut base = base_url.into();
        while base.ends_with('/') {
            base.pop();
        }
        Self {
            api_key: api_key.into(),
            base_url: base,
            transport,
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        query: &BTreeMap<String, String>,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        let mut url = format!("{}{}", self.base_url, path);
        if !query.is_empty() {
            let qs: Vec<String> = query
                .iter()
                .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
                .collect();
            url.push('?');
            url.push_str(&qs.join("&"));
        }

        let mut headers = vec![
            (
                "Authorization".to_string(),
                format!("Bearer {}", self.api_key),
            ),
            ("Accept".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), format!("alad-rust/{VERSION}")),
        ];
        let body_str = match body {
            Some(v) => {
                headers.push(("Content-Type".to_string(), "application/json".to_string()));
                Some(serde_json::to_string(v).map_err(|e| Error::Decode(e.to_string()))?)
            }
            None => None,
        };

        let (status, raw) = self
            .transport
            .request(method, &url, &headers, body_str.as_deref())?;
        let decoded: Value = if raw.is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_str(&raw).unwrap_or(Value::Object(Map::new()))
        };

        if !(200..300).contains(&status) {
            let message = ["msg", "error", "message"]
                .iter()
                .find_map(|k| decoded.get(*k).and_then(Value::as_str))
                .unwrap_or("request failed")
                .to_string();
            return Err(Error::Api {
                status,
                message,
                body: decoded,
            });
        }
        Ok(decoded)
    }

    /// Create a hosted checkout session.
    pub fn create_checkout(&self, params: CheckoutParams) -> Result<Checkout, Error> {
        let body = serde_json::to_value(&params).map_err(|e| Error::Decode(e.to_string()))?;
        let env = self.call(
            "POST",
            "/api/v1/checkout/session",
            &BTreeMap::new(),
            Some(&body),
        )?;
        let mut data = env
            .get("data")
            .cloned()
            .unwrap_or(Value::Object(Map::new()));
        if let Value::Object(m) = &mut data {
            for k in ["order_id", "pay_url"] {
                if !m.contains_key(k) {
                    if let Some(v) = env.get(k) {
                        m.insert(k.to_string(), v.clone());
                    }
                }
            }
        }
        Ok(Checkout::from_value(&data))
    }

    /// Retrieve a checkout session by its public token or order id.
    pub fn get_checkout(&self, token: &str) -> Result<Checkout, Error> {
        let env = self.call(
            "GET",
            &format!("/api/v1/checkouts/{}", urlencode(token)),
            &BTreeMap::new(),
            None,
        )?;
        Ok(Checkout::from_value(&pick(&env, &["checkout", "data"])))
    }

    /// Cancel an open checkout session.
    pub fn cancel_checkout(&self, token: &str) -> Result<Checkout, Error> {
        let env = self.call(
            "POST",
            &format!("/api/v1/checkouts/{}/cancel", urlencode(token)),
            &BTreeMap::new(),
            None,
        )?;
        Ok(Checkout::from_value(&pick(&env, &["checkout", "data"])))
    }

    /// Submit a payment reference against a session.
    pub fn confirm_checkout(&self, token: &str, params: ConfirmParams) -> Result<Checkout, Error> {
        let body = serde_json::to_value(&params).map_err(|e| Error::Decode(e.to_string()))?;
        let env = self.call(
            "POST",
            &format!("/api/v1/checkouts/{}/confirm", urlencode(token)),
            &BTreeMap::new(),
            Some(&body),
        )?;
        Ok(Checkout::from_value(&pick(&env, &["checkout", "data"])))
    }

    /// Verify a payment at the source.
    pub fn verify(&self, params: VerifyParams) -> Result<VerifyResult, Error> {
        let mut q = BTreeMap::new();
        let mut set = |k: &str, v: Option<String>| {
            if let Some(v) = v {
                if !v.is_empty() {
                    q.insert(k.to_string(), v);
                }
            }
        };
        set("url", params.url);
        set("bank", params.bank);
        set("reference", params.reference);
        set("phone", params.phone);
        set("account_number", params.account_number);
        set("settlement_account", params.settlement_account);
        if let Some(a) = params.expected_amount {
            q.insert("expected_amount".into(), a.to_string());
        }
        let v = self.call("GET", "/api/v2/verify", &q, None)?;
        Ok(VerifyResult::from_value(&v))
    }

    /// List supported banks and wallets.
    pub fn list_institutions(&self) -> Result<Vec<Value>, Error> {
        let env = self.call("GET", "/api/v1/institutions", &BTreeMap::new(), None)?;
        Ok(array_field(&env, "data"))
    }

    /// List public pricing plans.
    pub fn list_plans(&self) -> Result<Vec<Value>, Error> {
        let env = self.call("GET", "/api/v1/plans", &BTreeMap::new(), None)?;
        Ok(array_field(&env, "data"))
    }

    /// Current platform status.
    pub fn get_status(&self) -> Result<Value, Error> {
        self.call("GET", "/api/v1/status", &BTreeMap::new(), None)
    }
}

/// Inputs to [`Client::create_checkout`].
#[derive(Debug, Default, Serialize)]
pub struct CheckoutParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Inputs to [`Client::confirm_checkout`].
#[derive(Debug, Default, Serialize)]
pub struct ConfirmParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment_reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_number: Option<String>,
}

/// Inputs to [`Client::verify`].
#[derive(Debug, Default)]
pub struct VerifyParams {
    pub url: Option<String>,
    pub bank: Option<String>,
    pub reference: Option<String>,
    pub phone: Option<String>,
    pub account_number: Option<String>,
    pub settlement_account: Option<String>,
    pub expected_amount: Option<f64>,
}

/// A hosted checkout session.
#[derive(Debug, Clone, Deserialize)]
pub struct Checkout {
    pub order_id: String,
    pub token: String,
    pub status: String,
    pub amount: f64,
    pub currency: String,
    pub payment_method: Option<String>,
    pub payment_reference: Option<String>,
    pub pay_url: Option<String>,
    pub expires_at: Option<String>,
    #[serde(skip)]
    pub raw: Value,
}

impl Checkout {
    fn from_value(v: &Value) -> Self {
        Checkout {
            order_id: str_field(v, &["order_id", "sessionId", "session_id"]).unwrap_or_default(),
            token: str_field(v, &["token"]).unwrap_or_default(),
            status: str_field(v, &["status"]).unwrap_or_default(),
            amount: num_field(v, &["amount", "totalAmount", "total_amount"]),
            currency: str_field(v, &["currency"]).unwrap_or_default(),
            payment_method: str_field(v, &["payment_method"]),
            payment_reference: str_field(v, &["payment_reference"]),
            pay_url: str_field(v, &["pay_url", "paymentUrl", "payment_url"]),
            expires_at: str_field(v, &["expires_at"]),
            raw: v.clone(),
        }
    }

    pub fn is_paid(&self) -> bool {
        self.status == "paid" || self.status == "completed"
    }
}

/// The outcome of a payment verification.
#[derive(Debug, Clone)]
pub struct VerifyResult {
    pub valid: bool,
    pub status: String,
    pub bank: Option<String>,
    pub cached: bool,
    pub data: Option<Value>,
    pub error: Option<String>,
    pub raw: Value,
}

impl VerifyResult {
    fn from_value(v: &Value) -> Self {
        VerifyResult {
            valid: v.get("valid").and_then(Value::as_bool).unwrap_or(false),
            status: str_field(v, &["status"]).unwrap_or_default(),
            bank: str_field(v, &["bank"]),
            cached: v.get("cached").and_then(Value::as_bool).unwrap_or(false),
            data: v.get("data").cloned(),
            error: str_field(v, &["error"]),
            raw: v.clone(),
        }
    }
}

/// Parse a webhook request body into a JSON value.
///
/// Alad does not yet sign webhooks. Treat the payload as a notification and
/// confirm the authoritative status with [`Client::get_checkout`] before
/// fulfilling.
pub fn parse_webhook(body: &str) -> Result<Value, Error> {
    serde_json::from_str(body).map_err(|e| Error::Decode(e.to_string()))
}

/// Whether a parsed webhook event represents a completed payment.
pub fn webhook_is_paid(event: &Value) -> bool {
    matches!(
        event.get("status").and_then(Value::as_str),
        Some("paid") | Some("completed")
    )
}

// --- helpers ---

fn pick(v: &Value, keys: &[&str]) -> Value {
    for k in keys {
        if let Some(obj) = v.get(*k) {
            if obj.is_object() {
                return obj.clone();
            }
        }
    }
    Value::Object(Map::new())
}

fn str_field(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn num_field(v: &Value, keys: &[&str]) -> f64 {
    for k in keys {
        if let Some(n) = v.get(*k).and_then(Value::as_f64) {
            return n;
        }
    }
    0.0
}

fn array_field(v: &Value, key: &str) -> Vec<Value> {
    v.get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeTransport {
        status: u16,
        body: String,
        last: Mutex<Option<(String, String, Option<String>)>>,
    }

    impl Transport for FakeTransport {
        fn request(
            &self,
            method: &str,
            url: &str,
            _headers: &[(String, String)],
            body: Option<&str>,
        ) -> Result<(u16, String), Error> {
            *self.last.lock().unwrap() = Some((
                method.to_string(),
                url.to_string(),
                body.map(str::to_string),
            ));
            Ok((self.status, self.body.clone()))
        }
    }

    fn client(status: u16, body: &str) -> Client {
        Client::with_options(
            "lk_test",
            "https://api.alad.et",
            Box::new(FakeTransport {
                status,
                body: body.to_string(),
                last: Mutex::new(None),
            }),
        )
    }

    #[test]
    fn create_checkout_maps_fields() {
        let c = client(
            201,
            r#"{"success":true,"order_id":"LK123","pay_url":"https://pay.alad.et/LK123",
                "data":{"sessionId":"LK123","token":"tok_1","paymentUrl":"https://pay.alad.et/LK123","totalAmount":250,"currency":"ETB"}}"#,
        );
        let co = c
            .create_checkout(CheckoutParams {
                amount: Some(250.0),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(co.order_id, "LK123");
        assert_eq!(co.token, "tok_1");
        assert_eq!(co.pay_url.as_deref(), Some("https://pay.alad.et/LK123"));
        assert_eq!(co.amount, 250.0);
        assert_eq!(co.currency, "ETB");
    }

    #[test]
    fn verify_maps_result() {
        let c = client(
            200,
            r#"{"valid":true,"status":"valid","bank":"cbe","data":{"amount":100}}"#,
        );
        let r = c
            .verify(VerifyParams {
                bank: Some("cbe".into()),
                reference: Some("FT123".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(r.valid);
        assert_eq!(r.status, "valid");
        assert_eq!(r.bank.as_deref(), Some("cbe"));
    }

    #[test]
    fn api_error() {
        let c = client(401, r#"{"error":true,"msg":"invalid or missing API key"}"#);
        match c.list_institutions() {
            Err(Error::Api {
                status, message, ..
            }) => {
                assert_eq!(status, 401);
                assert_eq!(message, "invalid or missing API key");
            }
            other => panic!("expected api error, got {other:?}"),
        }
    }

    #[test]
    fn webhook_helpers() {
        let e = parse_webhook(r#"{"order_id":"LK1","status":"paid","amount":250}"#).unwrap();
        assert_eq!(e.get("order_id").and_then(Value::as_str), Some("LK1"));
        assert!(webhook_is_paid(&e));
    }
}
