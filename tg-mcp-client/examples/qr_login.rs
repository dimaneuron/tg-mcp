//! Example to log in by scanning a QR code with an already authorized Telegram app.
//!
//! The `TG_ID` and `TG_HASH` environment variables must be set to Telegram's
//! API ID and API hash respectively. Then, run it as:
//!
//! ```sh
//! cargo run --example qr_login
//! ```
//!
//! Scan the printed QR code from Telegram: Settings -> Devices -> Link Desktop Device.

use std::env;
use std::sync::Arc;

use tg_mcp_client::Client;
use tg_mcp_mtsender::SenderPool;
use tg_mcp_session::storages::SqliteSession;
use tg_mcp_tl_types as tl;
use tokio::runtime;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const SESSION_FILE: &str = "dialogs.session";

fn token_to_url(token: &[u8]) -> String {
    // Telegram expects base64url-encoded token in `tg://login?token=...`
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(token))
}

async fn async_main() -> Result<()> {
    let api_id: i32 = env::var("TG_ID")?.parse().expect("TG_ID invalid");
    let api_hash = env::var("TG_HASH")?;

    let session = Arc::new(SqliteSession::open(SESSION_FILE).await?);
    let SenderPool { runner, handle, .. } = SenderPool::new(Arc::clone(&session), api_id);
    let client = Client::new(handle);
    let _ = tokio::spawn(runner.run());

    if client.is_authorized().await? {
        println!("Already authorized!");
        return Ok(());
    }

    let mut shown = String::new();
    let authorized = loop {
        let result = client
            .invoke(&tl::functions::auth::ExportLoginToken {
                api_id,
                api_hash: api_hash.clone(),
                except_ids: vec![],
            })
            .await?;

        use tl::enums::auth::LoginToken as Token;
        match result {
            Token::Token(t) => {
                let url = token_to_url(&t.token);
                if url != shown {
                    shown = url;
                    println!("New QR code written to qr.png ({})", shown);
                    let img = qrcode::QrCode::new(shown.as_bytes())?
                        .render::<image::Luma<u8>>()
                        .quiet_zone(true)
                        .module_size(12)
                        .build();
                    img.save("qr.png")?;
                }
            }
            Token::MigrateTo(t) => {
                println!("Token migrated to DC {}; re-requesting...", t.dc_id);
            }
            Token::Success(_) => break true,
        }

        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    };

    if authorized {
        let me = client.get_me().await?;
        println!("Signed in as {} (@{})!", me.full_name(), me.username().unwrap_or_default());
    }
    Ok(())
}

fn main() -> Result<()> {
    runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async_main())
}
