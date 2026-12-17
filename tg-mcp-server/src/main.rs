//! tg-mcp-server — MCP (Model Context Protocol) server exposing Telegram via MTProto.
//!
//! Subcommands:
//!   login  — authorize a session by scanning a QR code (writes login-qr.png)
//!   serve  — run the MCP server over stdio (default)
//!
//! Environment: TG_ID, TG_HASH (from my.telegram.org), TG_SESSION (optional
//! session database path, defaults to ~/.tg-mcp/session.db).

mod mcp;
mod raw;
mod telegram;

use std::sync::Arc;

use tg_mcp_mtsender::SenderPool;
use tg_mcp_session::storages::SqliteSession;
use tg_mcp_tl_types as tg_mcp_tl;

fn session_path() -> std::path::PathBuf {
    std::env::var_os("TG_SESSION")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let mut dir = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            dir.push(".tg-mcp");
            std::fs::create_dir_all(&dir).ok();
            dir.push("session.db");
            dir
        })
}

fn credentials() -> Result<(i32, String), String> {
    let id: i32 = std::env::var("TG_ID")
        .map_err(|_| "TG_ID is not set (get it from my.telegram.org)".to_string())?
        .trim()
        .parse()
        .map_err(|_| "TG_ID is not a valid integer".to_string())?;
    let hash = std::env::var("TG_HASH")
        .map_err(|_| "TG_HASH is not set (get it from my.telegram.org)".to_string())?;
    Ok((id, hash.trim().to_string()))
}

async fn open_client() -> Result<(tg_mcp_client::Client, raw::RawInvoker), Box<dyn std::error::Error>> {
    let (api_id, _hash) = credentials().map_err(|e| e.to_string())?;
    let session = Arc::new(SqliteSession::open(session_path()).await?);
    let SenderPool { runner, handle, .. } = tg_mcp_mtsender::SenderPool::new(Arc::clone(&session), api_id);
    let client = tg_mcp_client::Client::new(handle.clone());
    tokio::spawn(runner.run());

    let invoker = raw::RawInvoker {
        schema: Arc::new(raw::TlSchema::parse().map_err(|e| format!("schema error: {e}"))?),
        handle: handle.thin.clone(),
        session: Arc::clone(&session),
        client: None,
    };
    Ok((client, invoker))
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "serve".into());
    let r = match cmd.as_str() {
        "login" => login().await,
        "serve" => serve().await,
        "--help" | "-h" | "help" => {
            print_help();
            Ok(())
        }
        other => Err(format!("unknown command {other:?}; use login, serve or help").into()),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn print_help() {
    println!("tg-mcp-server — Telegram over MCP (MTProto)");
    println!();
    println!("USAGE:");
    println!("  tg-mcp-server login   Authorize a session by QR code");
    println!("  tg-mcp-server serve   Run the MCP server on stdio (default)");
    println!();
    println!("ENV:");
    println!("  TG_ID        api_id from my.telegram.org");
    println!("  TG_HASH      api_hash from my.telegram.org");
    println!("  TG_SESSION   session db path (default ~/.tg-mcp/session.db)");
}

fn prompt(message: &str) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::{BufRead as _, Write as _};
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    out.write_all(message.as_bytes())?;
    out.flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Phone + code + (optional) cloud password login.
async fn phone_login(
    client: tg_mcp_client::Client,
    api_id: i32,
    api_hash: String,
    phone: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    use tg_mcp_client::SignInError;

    let phone = match phone {
        Some(p) => p,
        None => prompt("Phone number (international format): ")?,
    };
    let token = client.request_login_code(&phone, &api_hash).await?;
    let code = prompt("Login code: ")?;
    match client.sign_in(&token, &code).await {
        Ok(_) => {}
        Err(SignInError::PasswordRequired(password_token)) => {
            let hint = password_token.hint().unwrap_or("none");
            let password = prompt(&format!("Cloud password (hint {hint}): "))?;
            client.check_password(password_token, password.as_bytes()).await?;
        }
        Err(e) => return Err(e.into()),
    }
    let me = client.get_me().await?;
    println!("Signed in as {} (@{})", me.full_name(), me.username().unwrap_or_default());
    Ok(())
}

async fn login() -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::AsyncWriteExt;

    // `login [--session <path>] [--qr]` — QR is the only flow; --qr is
    // accepted for explicitness.
    let mut session_override: Option<std::path::PathBuf> = None;
    let args: Vec<String> = std::env::args().skip(2).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--qr" => {}
            "--session" => {
                i += 1;
                session_override = Some(std::path::PathBuf::from(args.get(i).cloned().unwrap_or_default()));
            }
            other => {
                let _ = other;
            }
        }
        i += 1;
    }
    if let Some(path) = session_override {
        std::env::set_var("TG_SESSION", &path);
    }

    // Explicit phone: skip QR entirely.
    let mut phone_flag: Option<String> = None;
    let args: Vec<String> = std::env::args().skip(2).collect();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--phone" {
            i += 1;
            phone_flag = args.get(i).cloned();
        }
        i += 1;
    }

    let (client, _invoker) = open_client().await?;
    let (api_id, api_hash) = credentials()?;

    if client.is_authorized().await? {
        println!("Already authorized.");
        return Ok(());
    }
    if let Some(phone) = phone_flag {
        return phone_login(client, api_id, api_hash, Some(phone)).await;
    }

    let qr_path = std::path::Path::new("login-qr.png");
    let mut shown = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);

    loop {
        if tokio::time::Instant::now() > deadline {
            return Err("login timed out (5 min)".into());
        }

        let result = match client
            .invoke(&tg_mcp_tl_types::functions::auth::ExportLoginToken {
                api_id,
                api_hash: api_hash.clone(),
                except_ids: vec![],
            })
            .await
        {
            Ok(r) => r,
            Err(e) => {
                if e.is("SESSION_PASSWORD_NEEDED") {
                    println!("This account has 2FA enabled; falling back to phone login.");
                    return phone_login(client, api_id, api_hash, None).await;
                }
                return Err(e.into());
            }
        };

        use tg_mcp_tl::enums::auth::LoginToken as Token;
        match result {
            Token::Token(t) => {
                let url = {
                    use base64::Engine as _;
                    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&t.token);
                    format!("tg://login?token={token}")
                };
                if url != shown {
                    shown = url;
                    let img = qrcode::QrCode::new(shown.as_bytes())?
                        .render::<image::Luma<u8>>()
                        .quiet_zone(true)
                        .module_size(12)
                        .build();
                    img.save(qr_path)?;
                    let _ = tokio::io::stdout().write_all(b"\n").await;
                    println!("Scan this QR with Telegram: Settings -> Devices -> Link Desktop Device");
                    println!("QR image: {}", qr_path.display());
                }
            }
            Token::MigrateTo(_) => { /* re-request on next loop */ }
            Token::Success(_) => {
                let me = client.get_me().await?;
                println!("Signed in as {} (@{})", me.full_name(), me.username().unwrap_or_default());
                println!("Session saved; run `tg-mcp-server serve` to start the MCP server.");
                return Ok(());
            }
        }

        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    }
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let (client, mut invoker) = open_client().await?;
    if !client.is_authorized().await? {
        return Err("not authorized; run `tg-mcp-server login` first".into());
    }

    let client = Arc::new(client);
    invoker.client = Some(Arc::clone(&client));
    mcp::run(client, Arc::new(invoker)).await
}
