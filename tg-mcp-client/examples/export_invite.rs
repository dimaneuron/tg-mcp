//! Export an invite link for a channel found by title.
//! Usage: TG_ID=... TG_HASH=... cargo run --example export_invite -- "Channel title"

use std::env;
use std::sync::Arc;

use tg_mcp_client::Client;
use tg_mcp_mtsender::SenderPool;
use tg_mcp_session::storages::SqliteSession;
use tg_mcp_tl_types::{enums, functions, types};
use tokio::runtime;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

async fn async_main() -> Result<()> {
    let api_id: i32 = env::var("TG_ID")?.parse().expect("TG_ID invalid");
    let title = env::args().nth(1).expect("usage: export_invite <title>");

    let session = Arc::new(SqliteSession::open("dialogs.session").await?);
    let SenderPool { runner, handle, .. } = SenderPool::new(Arc::clone(&session), api_id);
    let client = Client::new(handle);
    let _ = tokio::spawn(runner.run());

    let mut dialogs = client.iter_dialogs();
    let mut found: Option<tg_mcp_session::types::PeerRef> = None;
    while let Some(dialog) = dialogs.next().await? {
        if dialog.peer().name() == Some(title.as_str()) {
            found = Some(dialog.peer_ref());
            break;
        }
    }
    let peer_ref = found.expect("channel not found in dialogs");

    let request = functions::messages::ExportChatInvite {
        legacy_revoke_permanent: false,
        request_needed: false,
        peer: peer_ref.into(),
        expire_date: None,
        usage_limit: None,
        title: None,
        subscription_pricing: None,
    };
    let result = client.invoke(&request).await?;
    if let enums::ExportedChatInvite::ChatInviteExported(invite) = result {
        println!("{}", invite.link);
    } else {
        println!("unexpected: {:?}", result);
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
