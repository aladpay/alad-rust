# alad

Official Rust client for the [Alad](https://alad.et) payments API — hosted
checkout and payment verification for Ethiopian banks and wallets.

```toml
[dependencies]
alad = "0.1"
```

## Usage

```rust
use alad::{Client, CheckoutParams};

fn main() -> Result<(), alad::Error> {
    let client = Client::new("lk_live_..."); // your API key

    let checkout = client.create_checkout(CheckoutParams {
        amount: Some(250.0), // ETB
        success_url: Some("https://shop.example/success".into()),
        callback_url: Some("https://shop.example/webhooks/alad".into()),
        ..Default::default()
    })?;

    println!("Send the payer to: {:?}", checkout.pay_url);
    Ok(())
}
```

Point at a sandbox with
`Client::with_options(key, "https://sandbox.api.alad.et", Box::new(alad::UreqTransport::default()))`.

## API

| Method | Description |
|---|---|
| `create_checkout(params)` | Create a hosted checkout; redirect to `checkout.pay_url`. |
| `get_checkout(token)` | Fetch a session by token or order id. |
| `cancel_checkout(token)` | Cancel an open session. |
| `confirm_checkout(token, params)` | Submit a payment reference. |
| `verify(params)` | Verify a payment at the source. |
| `list_institutions()` / `list_plans()` / `get_status()` | Reference data. |

Non-2xx responses return `Error::Api { status, message, body }`.

## Webhooks

```rust
let event = alad::parse_webhook(body)?;
if alad::webhook_is_paid(&event) {
    // fulfil order event["order_id"]
}
```

Webhooks are not yet signed — confirm with `get_checkout` before fulfilling.

## Examples

- [`examples/quickstart.rs`](examples/quickstart.rs) — create, fetch and verify.
- [`examples/shop.rs`](examples/shop.rs) — a small web shop (dependency-free `std::net` server) with a
  pay button, success page, webhook handler and a `/verify` endpoint.

```bash
ALAD_API_KEY=lk_test_... PUBLIC_URL=https://your-tunnel.example cargo run --example shop
```

## License

MIT
