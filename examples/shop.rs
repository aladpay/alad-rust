//! Example shop: a tiny web app that takes payments through Alad.
//!
//! It uses a minimal HTTP/1.1 server on `std::net` so the example has no
//! extra dependencies; in a real app use axum, actix-web or similar.
//!
//! - `GET  /`               product page with a "Pay" button
//! - `POST /checkout`       creates a hosted checkout and redirects to Alad
//! - `GET  /success`        where Alad sends the payer back
//! - `POST /webhooks/alad`  Alad's callback; re-checks the session before fulfilling
//! - `GET  /verify?bank=cbe&reference=FT...`  verify a transfer reference
//!
//! ```bash
//! ALAD_API_KEY=lk_test_... PUBLIC_URL=https://your-tunnel.example cargo run --example shop
//! ```

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use alad::{parse_webhook, CheckoutParams, Client, UreqTransport, VerifyParams};
use serde_json::json;

const PRODUCT_NAME: &str = "Habesha coffee, 500g";
const PRODUCT_PRICE: f64 = 250.0;

struct Shop {
    alad: Client,
    public_url: String,
    paid: Mutex<HashSet<String>>, // use your database in a real app
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    body: String,
}

struct Response {
    status: u16,
    content_type: &'static str,
    location: Option<String>,
    body: String,
}

impl Response {
    fn html(status: u16, body: String) -> Self {
        Self {
            status,
            content_type: "text/html",
            location: None,
            body,
        }
    }
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            location: None,
            body: body.to_string(),
        }
    }
    fn redirect(to: String) -> Self {
        Self {
            status: 303,
            content_type: "text/plain",
            location: Some(to),
            body: String::new(),
        }
    }
}

fn env(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn main() -> std::io::Result<()> {
    let port = env("PORT", "8000");
    let shop = Arc::new(Shop {
        alad: Client::with_options(
            env("ALAD_API_KEY", "lk_test_replace_me"),
            env("ALAD_BASE_URL", alad::DEFAULT_BASE_URL),
            Box::new(UreqTransport::default()),
        ),
        public_url: env("PUBLIC_URL", &format!("http://localhost:{port}"))
            .trim_end_matches('/')
            .to_string(),
        paid: Mutex::new(HashSet::new()),
    });

    let listener = TcpListener::bind(format!("0.0.0.0:{port}"))?;
    println!("Example shop on http://localhost:{port}");
    for stream in listener.incoming().flatten() {
        let shop = Arc::clone(&shop);
        std::thread::spawn(move || {
            if let Err(e) = serve(&shop, stream) {
                eprintln!("connection error: {e}");
            }
        });
    }
    Ok(())
}

fn route(shop: &Shop, req: Request) -> Response {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => Response::html(
            200,
            format!(
                "<!doctype html><meta charset=\"utf-8\"><title>Alad example shop</title>\
                 <body style=\"font-family:system-ui;max-width:32rem;margin:4rem auto\">\
                 <h1>{PRODUCT_NAME}</h1><p>{PRODUCT_PRICE:.2} ETB</p>\
                 <form method=\"post\" action=\"/checkout\"><button>Pay with Alad</button></form></body>"
            ),
        ),

        ("POST", "/checkout") => {
            let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let params = CheckoutParams {
                amount: Some(PRODUCT_PRICE),
                success_url: Some(format!("{}/success", shop.public_url)),
                cancel_url: Some(format!("{}/", shop.public_url)),
                callback_url: Some(format!("{}/webhooks/alad", shop.public_url)),
                nonce: Some(format!("shop-{nonce}")), // idempotency key
                metadata: Some(json!({ "product": PRODUCT_NAME })),
                ..Default::default()
            };
            match shop.alad.create_checkout(params) {
                Ok(co) => Response::redirect(co.pay_url.unwrap_or_else(|| "/".into())),
                Err(e) => Response::html(502, format!("Could not start checkout: {e}")),
            }
        }

        ("GET", "/success") => {
            let order: String = req
                .query
                .get("order_id")
                .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect())
                .unwrap_or_default();
            Response::html(200, format!("<p>Thanks! Order {order} is being confirmed.</p>"))
        }

        ("POST", "/webhooks/alad") => {
            let event = match parse_webhook(&req.body) {
                Ok(v) => v,
                Err(e) => return Response::json(400, json!({ "error": e.to_string() })),
            };
            let reference = event["order_id"].as_str().or(event["sessionId"].as_str()).unwrap_or_default();
            // Webhooks are unsigned: always re-check with the API before fulfilling.
            match shop.alad.get_checkout(reference) {
                Ok(co) => {
                    if co.is_paid() && shop.paid.lock().unwrap().insert(co.order_id.clone()) {
                        println!("fulfil order {}: {:.2} {}", co.order_id, co.amount, co.currency);
                    }
                    Response::json(200, json!({ "received": true }))
                }
                Err(e) => Response::json(502, json!({ "error": e.to_string() })),
            }
        }

        ("GET", "/verify") => {
            let params = VerifyParams {
                url: req.query.get("url").cloned(),
                bank: req.query.get("bank").cloned(),
                reference: req.query.get("reference").cloned(),
                ..Default::default()
            };
            match shop.alad.verify(params) {
                Ok(r) => Response::json(
                    200,
                    json!({ "valid": r.valid, "status": r.status, "bank": r.bank, "data": r.data }),
                ),
                Err(alad::Error::Api { status, message, .. }) => Response::json(status, json!({ "error": message })),
                Err(e) => Response::json(502, json!({ "error": e.to_string() })),
            }
        }

        _ => Response::html(404, "not found".into()),
    }
}

fn serve(shop: &Shop, stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0).min(1 << 20);
            }
        }
    }
    let mut body = vec![0; content_length];
    reader.read_exact(&mut body)?;

    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let req = Request {
        method,
        path: path.to_string(),
        query: parse_query(query),
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    let res = route(shop, req);

    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 {} {}\r\nContent-Type: {}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n",
        res.status,
        if res.status < 400 { "OK" } else { "Error" },
        res.content_type,
        res.body.len()
    )?;
    if let Some(location) = res.location {
        write!(out, "Location: {location}\r\n")?;
    }
    write!(out, "\r\n{}", res.body)?;
    out.flush()
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

/// Percent-decoding for query strings (with `+` as space).
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
