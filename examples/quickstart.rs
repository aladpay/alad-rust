//! Minimal end-to-end example for the Alad Rust SDK.
//!
//! ```bash
//! ALAD_API_KEY=lk_live_... cargo run --example quickstart
//! ```

use alad::{CheckoutParams, Client, VerifyParams};

fn main() -> Result<(), alad::Error> {
    let client =
        Client::new(std::env::var("ALAD_API_KEY").unwrap_or_else(|_| "lk_live_...".into()));

    // 1. Create a hosted checkout and send the payer to pay_url.
    let checkout = client.create_checkout(CheckoutParams {
        amount: Some(250.0), // ETB
        success_url: Some("https://shop.example/success".into()),
        callback_url: Some("https://shop.example/webhooks/alad".into()),
        name: Some("Abebe".into()),
        phone: Some("0911000000".into()),
        ..Default::default()
    })?;
    println!("Pay URL: {}", checkout.pay_url.as_deref().unwrap_or("-"));
    println!("Order: {} status: {}", checkout.order_id, checkout.status);

    // 2. Later, confirm status (poll or from your webhook).
    let latest = client.get_checkout(&checkout.token)?;
    println!(
        "Latest status: {} paid: {}",
        latest.status,
        latest.is_paid()
    );

    // 3. Verify a bank reference directly.
    let result = client.verify(VerifyParams {
        bank: Some("cbe".into()),
        reference: Some("FT25ABC123".into()),
        ..Default::default()
    })?;
    println!("Verify: {} valid: {}", result.status, result.valid);
    Ok(())
}
