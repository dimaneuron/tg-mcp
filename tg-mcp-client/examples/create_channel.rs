//! Example to create a broadcast channel.
//!
//! Usage:
//!
//! ```sh
//! TG_ID=... TG_HASH=... cargo run --example create_channel -- "Title" "About"
//! ```

use std::env;
use std::sync::Arc;

use tg_mcp_client::Client;
use tg_mcp_mtsender::SenderPool;
use tg_mcp_session::storages::SqliteSession;
use tg_mcp_tl_types as tl;
use tokio::runtime;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const SESSION_FILE: &str = "dialogs.session";

async fn async_main() -> Result<()> {
    let api_id: i32 = env::var("TG_ID")?.parse().expect("TG_ID invalid");

    let mut args = env::args().skip(1);
    let title = args.next().expect("usage: create_channel <title> [about]");
    let about = args.next().unwrap_or_default();

    let session = Arc::new(SqliteSession::open(SESSION_FILE).await?);
    let SenderPool { runner, handle, .. } = SenderPool::new(Arc::clone(&session), api_id);
    let client = Client::new(handle);
    let _ = tokio::spawn(runner.run());

    if !client.is_authorized().await? {
        eprintln!("Not authorized. Run the qr_login example first.");
        return Ok(());
    }

    let result = client
        .invoke(&tl::functions::channels::CreateChannel {
            title,
            about,
            broadcast: true,
            megagroup: false,
            for_import: false,
            forum: false,
            geo_point: None,
            address: None,
            ttl_period: None,
        })
        .await?;

    let chats = match result {
        tl::enums::Updates::Updates(u) => u.chats,
        tl::enums::Updates::Combined(u) => u.chats,
        other => {
            println!("Unexpected response: {:?}", other);
            return Ok(());
        }
    };
    for chat in chats {
        if let tl::enums::Chat::Channel(c) = chat {
            println!("Created channel id={} access_hash={}", c.id, c.access_hash.unwrap_or(0));
            println!("Title: {}", c.title);
            if let Some(username) = &c.username {
                println!("Username: @{}", username);
            }
        }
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
