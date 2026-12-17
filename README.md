# tg-mcp

A set of Rust crates to interact with Telegram's API, plus **tg-mcp-server** — a
Model Context Protocol (MCP) server that exposes Telegram to AI agents.

> A fork of the excellent [grammers] project, rebranded and extended.

## tg-mcp-server

An MCP server over stdio that lets any MCP client (Claude, Cursor, BB, …) use a
full Telegram account via MTProto — not just bots.

### Install

Download a prebuilt binary from [Releases], or build from source (Rust 1.80+):

```sh
cargo build --release -p tg-mcp-server
# binary: target/release/tg-mcp-server
```

### Setup

1. Get a free `api_id` / `api_hash` at <https://my.telegram.org> (API development tools).
2. Log in by scanning a QR code with your Telegram app:

```sh
export TG_ID=12345 TG_HASH=abcdef0123456789
tg-mcp-server login        # prints a QR (also saved to login-qr.png)
```

The session is stored at `~/.tg-mcp/session.db` (override with `TG_SESSION`).
The session file grants full access to the account — keep it secret.

### Run

```sh
tg-mcp-server serve        # MCP over stdio (default)
```

Example MCP client config (e.g. for Claude Desktop / BB mcp-hub):

```json
{
  "tg": {
    "command": "/path/to/tg-mcp-server",
    "args": ["serve"],
    "env": { "TG_ID": "12345", "TG_HASH": "abcdef0123456789" }
  }
}
```

### Tools

| Tool            | Description                                        |
|-----------------|----------------------------------------------------|
| `whoami`        | Authorized account info (id, name, username, phone)|
| `list_dialogs`  | Recent chats: users, groups, channels              |
| `get_history`   | Read recent messages of a chat                     |
| `send_message`  | Send text to a user, group or channel              |
| `create_channel`| Create a broadcast channel                         |
| `tl_search`     | Search the raw TL schema for functions/types       |
| `invoke`        | Call ANY MTProto function by name with JSON params |

## Library crates

## Current status

It works! The high-level interface is slowly taking shape, and it can already be used to [build
real projects], such as [RSS bots].

For an up-to-date taste on how the library looks like, refer to the [client examples] folder.

For the API reference, please refer to <https://docs.rs/tg-mcp-client/>.

## Crates

![Diagram depicting the crate hierarchy](assets/crate-hierarchy.svg)

* **[tg-mcp-client]**: high-level API. Depends on:
  * `tg-mcp-tl-types` to both [invoke requests] and wrap [raw types].
  * `tg-mcp-session` to persist home [datacenter], logged-in user and [cache peers].
  * `tg-mcp-mtsender` to connect to Telegram's servers and exchange messages.
  * `tg-mcp-crypto` to support [Two-Factor Authentication] logins.
* **[tg-mcp-mtsender]**: network connection to Telegram. Depends on:
  * `tg-mcp-tl-types` to initialize the connection and offer an ergonomic [RPC interface].
  * `tg-mcp-session` to persist the DC configuration and corresponding [Authorization Key]s.
  * `tg-mcp-mtproto` to serialize messages and manage the connection state.
  * `tg-mcp-crypto` for efficient buffer usage.
* **[tg-mcp-session]**: session storages for the client. Depends on:
  * `tg-mcp-tl-types` to provide a more ergonomic interface over peers.
* **[tg-mcp-mtproto]**: implementation of the [Mobile Transport Protocol]. Depends on:
  * `tg-mcp-tl-types` to invoke and parse the core messages of the protocol.
  * `tg-mcp-crypto` to encrypt the communication with Telegram.
* **[tg-mcp-tl-types]**: generated Rust types for a certain layer. Depends on:
  * `tg-mcp-tl-gen` to generate the Rust code that makes up the crate itself.
  * `tg-mcp-tl-parser` to parse the TL files with all definitions used by Telegram.
* **[tg-mcp-crypto]**: cryptography-related methods.
* **[tg-mcp-tl-gen]**: Rust code generator from TL definitions. Depends on:
  * `tg-mcp-tl-parser` to compose functions referencing the parsed definition types.
* **[tg-mcp-tl-parser]**: a [Type Language] parser.

## Security

It is recommended to always use [cargo-crev] to verify the trustworthiness of each of your
dependencies, including this one.

As far as I know, this code has not been audited, so if, for any reason, you're using this crate
where security is critical, I strongly encourage you to review at least `tg-mcp-crypto` and the
authentication part of `tg-mcp-mtproto`. I am not a security expert, although I trust my code
enough to use it myself.

If you know about some published audit for this crate, please let me know, so that I can link it
here and review the issues found.

## License

All the libraries and binaries contained in this repository are licensed under either of

* Apache License, Version 2.0 ([LICENSE-APACHE] or
  http://www.apache.org/licenses/LICENSE-2.0)

* MIT license ([LICENSE-MIT] or http://opensource.org/licenses/MIT)

at your option.

## Contribution

Thank you for considering to contribute! I'll try my best to provide quick, constructive feedback
on your issues or pull requests. Please do call me out if you think my behaviour is not acceptable
at any time. I will try to keep the discussion as technical as possible. Similarly, I will not
tolerate poor behaviour from your side towards other people (including myself).

**Please only submit issues and pull requests authored entirely by you or other fellow humans.**
If you don't feel capable of authoring code yourself, I encourage you to still try, as I believe
that's the best way to learn and get better. If you're still not comfortable, please submit a
feature-request instead, for discussion, so that someone else can implement it instead.

You may use translation assistance if writing English is also not something you're comfortable with.
But please choose a translation tool that doesn't overly try to rewrite and twist your thoughts.
Browsers like Firefox have a decently good offline translator built-in that you may use.

It is recommended to run these commands to make the Git experience a bit nicer:

```sh
git config --local blame.ignoreRevsFile .git-blame-ignore-revs
cp pre-commit .git/hooks/
```

If you don't have the time to [contribute code], you may contribute by [reporting issues] or
feature ideas. Please note that every feature added will increase maintenance burden on my part,
so be mindful when suggesting things. It may be possible that your idea could exist as its own
crate, offered as [extensions to tg-mcp].

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[build real projects]: https://codeberg.org/Lonami/tg-mcp/wiki/Real-world-projects
[RSS bots]: https://codeberg.org/Lonami/srsrssrsbot
[client examples]: tg-mcp-client/examples
[Mobile Transport Protocol]: https://core.telegram.org/mtproto
[Type Language]: https://core.telegram.org/mtproto/TL
[tg-mcp-client]: tg-mcp-client/
[tg-mcp-crypto]: tg-mcp-crypto/
[tg-mcp-mtproto]: tg-mcp-mtproto/
[tg-mcp-mtsender]: tg-mcp-mtsender/
[tg-mcp-session]: tg-mcp-session/
[tg-mcp-tl-gen]: tg-mcp-tl-gen/
[tg-mcp-tl-parser]: tg-mcp-tl-parser/
[tg-mcp-tl-types]: tg-mcp-tl-types/
[invoke requests]: https://core.telegram.org/methods
[raw types]: https://core.telegram.org/schema
[datacenter]: https://core.telegram.org/api/datacenter
[cache peers]: https://core.telegram.org/api/peers
[Two-Factor Authentication]: https://core.telegram.org/api/srp
[RPC interface]: https://core.telegram.org/api/invoking
[Authorization Key]: https://core.telegram.org/mtproto/auth_key
[scrape-docs]: bin/scrape-docs/
[tl-to-json]: bin/tl-to-json/
[tl-json]: https://core.telegram.org/schema/json
[cargo-crev]: https://crates.io/crates/cargo-crev
[LICENSE-APACHE]: LICENSE-APACHE
[LICENSE-MIT]: LICENSE-MIT
[contribute code]: https://codeberg.org/Lonami/srsrssrsbot/pulls
[reporting issues]: https://codeberg.org/Lonami/srsrssrsbot/issues/new
[extensions to tg-mcp]: https://codeberg.org/Lonami/tg-mcp/wiki/Client-extensions

[grammers]: https://codeberg.org/Lonami/grammers
[Releases]: https://github.com/dimaneuron/tg-mcp/releases
