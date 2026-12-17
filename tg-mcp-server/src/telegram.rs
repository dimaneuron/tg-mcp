//! Telegram tool implementations backing the MCP server.

use std::sync::Arc;

use tg_mcp_client::Client;
use tg_mcp_client::peer::Peer;
use tg_mcp_session::types::PeerRef;

use serde_json::{json, Value};

pub type ToolResult = Result<Value, String>;

pub struct Telegram {
    client: Arc<Client>,
}

impl Telegram {
    pub fn new(client: Arc<Client>) -> Self {
        Self { client }
    }

    /// Resolve a peer by title/username/bare-id from the dialog list.
    async fn resolve_peer(&self, target: &str) -> Result<(PeerRef, String), String> {
        let mut dialogs = self.client.iter_dialogs();
        let want_id: Option<i64> = target.trim().parse().ok().filter(|v| *v != 0);
        let target_norm = target.trim().trim_start_matches('@').to_lowercase();

        while let Some(dialog) = dialogs
            .next()
            .await
            .map_err(|e| format!("failed to list dialogs: {e}"))?
        {
            let peer = dialog.peer();
            let id = peer.id();
            let bare = id.bare_id_unchecked();
            let name = peer.name().unwrap_or_default().to_lowercase();

            if Some(bare) == want_id
                || name == target_norm
                || peer.username() == Some(target_norm.as_str())
            {
                let title = peer.name().unwrap_or("(unnamed)").to_string();
                return Ok((dialog.peer_ref(), title));
            }
        }
        Err(format!("peer {target:?} not found in dialogs"))
    }

    pub async fn whoami(&self) -> ToolResult {
        let me = self
            .client
            .get_me()
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "id": me.id().bare_id_unchecked(),
            "name": me.full_name(),
            "username": me.username(),
            "phone": me.phone(),
        }))
    }

    pub async fn list_dialogs(&self, limit: u32) -> ToolResult {
        let mut dialogs = self.client.iter_dialogs();
        let mut items = Vec::new();
        while let Some(dialog) = dialogs
            .next()
            .await
            .map_err(|e| e.to_string())?
        {
            let peer = dialog.peer();
            items.push(json!({
                "id": peer.id().bare_id_unchecked(),
                "name": peer.name(),
                "username": peer.username(),
                "kind": match peer {
                    Peer::User(_) => "user",
                    Peer::Group(_) => "group",
                    Peer::Channel(_) => "channel",
                    Peer::Community(_) => "community",
                },
            }));
            if items.len() >= limit as usize {
                break;
            }
        }
        Ok(json!({ "dialogs": items }))
    }

    pub async fn get_history(&self, peer: &str, limit: u32) -> ToolResult {
        let (peer_ref, title) = self.resolve_peer(peer).await?;
        let mut messages = self.client.iter_messages(peer_ref);
        let mut items = Vec::new();
        while let Some(message) = messages
            .next()
            .await
            .map_err(|e| e.to_string())?
        {
            let text = message.text();
            items.push(json!({
                "id": message.id(),
                "text": if text.is_empty() { None } else { Some(text) },
            }));
            if items.len() >= limit as usize {
                break;
            }
        }
        Ok(json!({ "peer": title, "messages": items }))
    }

    pub async fn send_message(&self, peer: &str, text: &str) -> ToolResult {
        let (peer_ref, title) = self.resolve_peer(peer).await?;
        let message = self
            .client
            .send_message(peer_ref, text)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({ "sent_to": title, "message_id": message.id() }))
    }

    pub async fn create_channel(&self, title: &str, about: &str) -> ToolResult {
        let result = self
            .client
            .invoke(&tg_mcp_tl_types::functions::channels::CreateChannel {
                title: title.to_string(),
                about: about.to_string(),
                broadcast: true,
                megagroup: false,
                for_import: false,
                forum: false,
                geo_point: None,
                address: None,
                ttl_period: None,
            })
            .await
            .map_err(|e| e.to_string())?;

        let chats = match result {
            tg_mcp_tl_types::enums::Updates::Updates(u) => u.chats,
            tg_mcp_tl_types::enums::Updates::Combined(u) => u.chats,
            _ => return Err("unexpected response from Telegram".into()),
        };
        let mut created = Vec::new();
        for chat in chats {
            if let tg_mcp_tl_types::enums::Chat::Channel(c) = chat {
                created.push(json!({
                    "id": c.id,
                    "title": c.title,
                    "username": c.username,
                }));
            }
        }
        Ok(json!({ "created": created }))
    }
}
