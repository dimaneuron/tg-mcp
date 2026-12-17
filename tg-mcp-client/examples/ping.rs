//! This example sends a ping to Telegram through raw API, and that's it.
//!
//! ```sh
//! cargo run --example ping
//! ```

use std::sync::Arc;

use tg_mcp_client::Client;
use tg_mcp_mtsender::SenderPool;
use tg_mcp_session::storages::SqliteSession;
use tg_mcp_tl_types as tl;
use tokio::runtime;

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

async fn async_main() -> Result {
    let session = Arc::new(SqliteSession::open("ping.session").await?);
    let SenderPool { runner, handle, .. } = SenderPool::new(Arc::clone(&session), 1);
    let client = Client::new(handle);
    let pool_task = tokio::spawn(runner.run());

    println!("Sending ping...");
    dbg!(client.invoke(&tl::functions::Ping { ping_id: 0 }).await?);
    println!("Ping sent successfully!");

    // Pool's `run()` won't finish until all handles are dropped or quit is called.
    //
    // You don't need to explicitly close the connection, but this is a way to do it gracefully.
    drop(client);
    let _ = pool_task.await;

    Ok(())
}

fn main() -> Result {
    runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async_main())
}
