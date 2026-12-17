//! Example to send a message to a channel by title (searches dialogs).
//!
//! Usage:
//!
//! ```sh
//! TG_ID=... cargo run --example send_to_channel -- "Channel title" "message text"
//! ```

use std::env;
use std::sync::Arc;

use tg_mcp_client::Client;
use tg_mcp_mtsender::SenderPool;
use tg_mcp_session::storages::SqliteSession;
use tokio::runtime;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const SESSION_FILE: &str = "dialogs.session";

async fn async_main() -> Result<()> {
    let api_id: i32 = env::var("TG_ID")?.parse().expect("TG_ID invalid");

    let mut args = env::args().skip(1);
    let title = args.next().expect("usage: send_to_channel <title> <text>");
    let text = args.next().expect("usage: send_to_channel <title> <text>");

    let session = Arc::new(SqliteSession::open(SESSION_FILE).await?);
    let SenderPool { runner, handle, .. } = SenderPool::new(Arc::clone(&session), api_id);
    let client = Client::new(handle);
    let _ = tokio::spawn(runner.run());

    if !client.is_authorized().await? {
        eprintln!("Not authorized. Run the qr_login example first.");
        return Ok(());
    }

    let mut dialogs = client.iter_dialogs();
    let mut target = None;
    while let Some(dialog) = dialogs.next().await? {
        if dialog.peer().name() == Some(title.as_str()) {
            target = Some(dialog.peer_ref());
            break;
        }
    }

    let peer_ref = target.expect("channel not found in dialogs");
    let msg = client.send_message(peer_ref, text).await?;
    println!("Sent: {:?}", msg.id());
    Ok(())
}

fn main() -> Result<()> {
    runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async_main())
}
