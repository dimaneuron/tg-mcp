//! Schema-driven raw TL (de)serialization and invocation.
//!
//! Parses the bundled `api.tl` schema at startup and lets agents call **any**
//! MTProto function by name with JSON parameters, without per-function code.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use tg_mcp_session::Session;
use tg_mcp_tl_parser::tl::{Category, Definition, Parameter, ParameterType, Type};
use tg_mcp_tl_types::{Cursor, Serializable};

const API_TL: &str = include_str!("../../tg-mcp-tl-types/tl/api.tl");

pub struct TlSchema {
    defs: Vec<Definition>,
    by_key: HashMap<String, usize>,
}

impl TlSchema {
    pub fn parse() -> Result<Self, String> {
        let mut defs = Vec::new();
        let mut by_key = HashMap::new();
        for def in tg_mcp_tl_parser::parse_tl_file(API_TL).filter_map(|d| d.ok()) {
            by_key.insert(def.full_name().to_lowercase(), defs.len());
            defs.push(def);
        }
        Ok(Self { defs, by_key })
    }

    fn get(&self, name: &str) -> Option<&Definition> {
        self.by_key.get(&name.to_lowercase()).map(|&i| &self.defs[i])
    }

    fn constructors_of(&self, ty_full_name: &str) -> Vec<&Definition> {
        let needle = ty_full_name.to_lowercase();
        self.defs
            .iter()
            .filter(|d| d.category == Category::Types && d.ty.full_name().to_lowercase() == needle)
            .collect()
    }

    pub fn search(&self, query: &str, limit: u32) -> Value {
        let q = query.to_lowercase();
        let mut out: Vec<Value> = Vec::new();
        let mut push = |d: &Definition, out: &mut Vec<Value>| {
            let params: Vec<String> = d.params.iter().map(|p| p.to_string()).collect();
            out.push(json!({
                "name": d.full_name(),
                "id": format!("{:08x}", d.id),
                "params": params,
                "returns": d.ty.full_name(),
            }));
        };
        // Function definitions first, then constructors.
        for d in self.defs.iter().filter(|d| d.category == Category::Functions) {
            if d.full_name().to_lowercase().contains(&q) {
                push(d, &mut out);
                if out.len() >= limit as usize {
                    return json!({ "results": out });
                }
            }
        }
        for d in self.defs.iter().filter(|d| d.category == Category::Types) {
            if d.full_name().to_lowercase().contains(&q) {
                push(d, &mut out);
                if out.len() >= limit as usize {
                    break;
                }
            }
        }
        json!({ "results": out })
    }
}

pub struct RawInvoker {
    pub schema: Arc<TlSchema>,
    pub handle: tg_mcp_mtsender::SenderPoolHandle,
    pub session: Arc<tg_mcp_session::storages::SqliteSession>,
    pub client: Option<std::sync::Arc<tg_mcp_client::Client>>,
}

const PEER_TYPES: &[&str] = &["InputPeer", "InputChannel", "InputUser", "InputChatPhoto"];

impl RawInvoker {
    /// Resolve a peer by name/@username/id from the dialog list, mapping it to
    /// the raw constructor requested by `want` ("InputPeer", "InputChannel" or
    /// "InputUser").
    async fn resolve_peer_raw(&self, target: &str, want: &str) -> Result<Value, String> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| "peer resolution unavailable".to_string())?;
        let mut dialogs = client.iter_dialogs();
        let want_id: Option<i64> = target.trim().parse().ok().filter(|v| *v != 0);
        let norm = target.trim().trim_start_matches('@').to_lowercase();

        while let Some(dialog) = dialogs.next().await.map_err(|e| format!("dialog scan failed: {e}"))? {
            let peer = dialog.peer();
            let bare = peer.id().bare_id_unchecked();
            let name = peer.name().unwrap_or_default().to_lowercase();
            let username = peer.username().map(|u| u.to_lowercase());
            let matched = Some(bare) == want_id
                || name == norm
                || username.as_deref() == Some(norm.as_str());
            if !matched {
                continue;
            }

            // The peer ref bundles id + access_hash from the session cache.
            let r = dialog.peer_ref();
            let id = r.id;
            let hash = r.auth.hash();
            let bare = id.bare_id_unchecked();
            use tg_mcp_session::types::PeerKind;
            let kind = id.kind();

            return Ok(match want {
                "InputChannel" => json!({
                    "@type": "InputChannel", "channel_id": bare, "access_hash": hash
                }),
                "InputUser" => json!({
                    "@type": "InputUser", "user_id": bare, "access_hash": hash
                }),
                // InputPeer: users and channels get dedicated constructors,
                // small groups are addressed by bare chat id.
                _ => match kind {
                    PeerKind::User => json!({
                        "@type": "InputPeerUser", "user_id": bare, "access_hash": hash
                    }),
                    PeerKind::Channel => json!({
                        "@type": "InputPeerChannel", "channel_id": bare, "access_hash": hash
                    }),
                    PeerKind::Chat => json!({ "@type": "InputPeerChat", "chat_id": bare }),
                },
            });
        }
        Err(format!("peer {target:?} not found in dialogs"))
    }

    /// Pre-process invocation params: replace peer-typed string values
    /// (chat name, @username or id) with resolved raw structures.
    async fn resolve_peer_params(
        &self,
        def: &Definition,
        params: &Value,
    ) -> Result<Value, String> {
        if !params.is_object() && !params.is_array() {
            return Ok(params.clone());
        }
        let mut out = params.clone();
        self.resolve_in_def(def, &mut out).await?;
        Ok(out)
    }

    fn resolve_in_def<'a>(
        &'a self,
        def: &'a Definition,
        value: &'a mut Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let obj = match value.as_object_mut() {
                Some(o) => o,
                None => return Ok(()),
            };
            for p in &def.params {
                let ty = match &p.ty {
                    ParameterType::Normal(n) => &n.ty,
                    ParameterType::Flags => continue,
                };
                let field = match obj.get_mut(&p.name) {
                    Some(f) => f,
                    None => continue,
                };
                self.resolve_in_value(ty, field).await?;
            }
            Ok(())
        })
    }

    fn resolve_in_value<'a>(
        &'a self,
        ty: &'a Type,
        value: &'a mut Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            if ty.generic_ref {
                return Ok(());
            }
            // vector<inner>
            if ty.name().eq_ignore_ascii_case("vector") {
                if let Some(inner) = ty.generic_arg.as_deref() {
                    if let Some(items) = value.as_array_mut() {
                        for item in items {
                            self.resolve_in_value(inner, item).await?;
                        }
                        return Ok(());
                    }
                }
                return Ok(());
            }

            let full = ty.full_name().to_string();
            if PEER_TYPES.iter().any(|t| t.eq_ignore_ascii_case(&full)) {
                if let Some(s) = value.as_str() {
                    let resolved = self.resolve_peer_raw(s, ty.name()).await?;
                    *value = resolved;
                    return Ok(());
                }
                return Ok(());
            }

            // Nested constructor object: recurse into its own definition.
            let ctor = value.get("@type").and_then(Value::as_str).map(str::to_string);
            if let Some(ctor) = ctor {
                if let Some(nested) = self.schema.get(&ctor) {
                    let nested = nested.clone();
                    let mut v = value.clone();
                    self.resolve_in_def(&nested, &mut v).await?;
                    *value = v;
                }
            }
            Ok(())
        })
    }
}

impl RawInvoker {
    pub async fn invoke(&self, function: &str, params: Value) -> Result<Value, String> {
        let def = self
            .schema
            .get(function)
            .filter(|d| d.category == Category::Functions)
            .ok_or_else(|| {
                format!(
                    "function {function:?} not found; use tl_search to find names \
                     (names are namespace-qualified, e.g. \"channels.InviteToChannel\")"
                )
            })?
            .clone();

        // Peer-typed string params (names/@usernames/ids) are resolved here.
        let params_value = self.resolve_peer_params(&def, &params).await?;
        let empty = Map::new();
        let params_obj = params_value.as_object().unwrap_or(&empty);

        // serialize_def writes the constructor id itself.
        let mut body = Vec::new();
        serialize_def(&self.schema, &def, params_obj, &mut body)?;

        let dc_id = self
            .session
            .home_dc_id()
            .map_err(|e| format!("no home DC (not authorized?): {e}"))?;
        let response = self
            .handle
            .raw_invoke_in_dc(dc_id, body)
            .await
            .map_err(|e| format!("invoke failed: {e}"))?;

        if std::env::var_os("TG_MCP_DEBUG").is_some() {
            eprintln!("response hex ({} bytes): {}", response.len(), hex_encode(&response));
            eprintln!(
                "return type: {} name={} bare={} generic_arg={:?}",
                def.ty.full_name(),
                def.ty.name(),
                def.ty.bare,
                def.ty.generic_arg.as_deref().map(|t| t.full_name())
            );
        }
        let mut cursor = Cursor::from_slice(&response);
        deserialize_response(&self.schema, &def.ty, &mut cursor)
    }
}

/// Serialize one definition (constructor id included unless the type is bare).
fn serialize_def(
    schema: &TlSchema,
    def: &Definition,
    params: &Map<String, Value>,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if !def.ty.bare {
        out.extend(def.id.to_le_bytes());
    }

    // Compute the flags value(s) first: a bit is set for every flagged
    // parameter that is present in the JSON.
    let mut flags: HashMap<String, u32> = HashMap::new();
    for p in &def.params {
        if let ParameterType::Normal(n) = &p.ty {
            if let Some(flag) = &n.flag {
                if params.contains_key(&p.name) && !params.get(&p.name).is_some_and(Value::is_null)
                {
                    *flags.entry(flag.name.clone()).or_insert(0) |= 1 << flag.index;
                }
            }
        }
    }

    for p in &def.params {
        match &p.ty {
            ParameterType::Flags => {
                let v = flags.get(&p.name).copied().unwrap_or(0);
                out.extend(v.to_le_bytes());
            }
            ParameterType::Normal(n) => {
                let value = params.get(&p.name);
                if n.flag.is_some() {
                    match value {
                        None | Some(Value::Null) => continue,
                        Some(Value::Bool(false)) => continue,
                        _ => {}
                    }
                }
                let value =
                    value.ok_or_else(|| format!("missing required parameter {:?}", p.name))?;
                if value.is_null() {
                    return Err(format!("parameter {:?} cannot be null", p.name));
                }
                serialize_value(schema, &n.ty, value, out)?;
            }
        }
    }
    Ok(())
}

fn serialize_value(schema: &TlSchema, ty: &Type, value: &Value, out: &mut Vec<u8>) -> Result<(), String> {
    if ty.generic_ref {
        return Err("generic references (!Type) are not supported".into());
    }

    // vector<inner> (bare vectors omit the constructor id).
    if ty.name().eq_ignore_ascii_case("vector") {
        let inner = ty
            .generic_arg
            .as_deref()
            .ok_or_else(|| "vector without element type".to_string())?;
        let items = value
            .as_array()
            .ok_or_else(|| "expected a JSON array for vector".to_string())?;
        if !ty.bare {
            out.extend(0x1cb5c415u32.to_le_bytes()); // vector#1cb5c415
        }
        out.extend((items.len() as i32).to_le_bytes());
        for item in items {
            serialize_value(schema, inner, item, out)?;
        }
        return Ok(());
    }

    match ty.name() {
        "int" | "int32" | "# Bit" => {
            let v = json_int(value)? as i32;
            out.extend(v.to_le_bytes());
        }
        "long" | "int53" | "int64" => {
            // Access hashes are unsigned 64-bit; pass them through bit-exact.
            let v = json_int(value)? as u64;
            out.extend(v.to_le_bytes());
        }
        "double" => {
            let v = value
                .as_f64()
                .or_else(|| json_int(value).ok().map(|v| v as f64))
                .ok_or_else(|| "expected a number for double".to_string())?;
            out.extend(v.to_le_bytes());
        }
        "int128" => {
            let bytes = hex_decode(value, 16)?;
            out.extend_from_slice(&bytes);
        }
        "int256" => {
            let bytes = hex_decode(value, 32)?;
            out.extend_from_slice(&bytes);
        }
        "string" => {
            let s = value
                .as_str()
                .ok_or_else(|| "expected a string".to_string())?;
            write_tl_string(s.as_bytes(), out);
        }
        "bytes" => {
            let bytes = decode_bytes(value)?;
            write_tl_string(&bytes, out);
        }
        "bool" => {
            let b = value
                .as_bool()
                .ok_or_else(|| "expected true or false".to_string())?;
            let id: u32 = if b { 0x997275b5 } else { 0xbc799737 };
            out.extend(id.to_le_bytes());
        }
        "true" => {
            // `true` is a bare flag-type: presence alone, nothing serialized.
            if value != &Value::Bool(true) {
                return Err("expected true".into());
            }
        }
        "X" => {
            let bytes = decode_bytes(value)?;
            out.extend_from_slice(&bytes);
        }
        name => {
            // A named constructor. The JSON must be an object with "@type"
            // naming it (or rely on the parameter type if only one constructor
            // exists for it).
            let obj = value
                .as_object()
                .ok_or_else(|| format!("expected an object for {name:?} (use {{\"@type\": ...}})"))?;
            let ctor = obj
                .get("@type")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .or_else(|| {
                    // Unambiguous shorthand: single constructor for this type.
                    let ctors = schema.constructors_of(ty.full_name());
                    (ctors.len() == 1).then(|| ctors[0].full_name().to_string())
                })
                .ok_or_else(|| {
                    let names: Vec<&str> = schema
                        .constructors_of(ty.full_name())
                        .iter()
                        .map(|d| d.full_name())
                        .take(12)
                        .collect();
                    format!(
                        "type {name:?} is abstract; pass an object with \"@type\" naming one of: {}",
                        names.join(", ")
                    )
                })?;
            let def = schema
                .get(&ctor)
                .ok_or_else(|| format!("constructor {ctor:?} not found in schema"))?;
            serialize_def(schema, def, obj, out)?;
        }
    }
    Ok(())
}

fn json_int(value: &Value) -> Result<i128, String> {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .or_else(|| value.as_f64().map(|f| f as i128))
        .ok_or_else(|| "expected an integer (number or numeric string)".to_string())
}

fn hex_decode(value: &Value, expected_len: usize) -> Result<Vec<u8>, String> {
    let s = value
        .as_str()
        .ok_or_else(|| format!("expected a hex string of {expected_len} bytes"))?;
    let s = s.trim_start_matches("0x");
    let bytes = (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16))
        .collect::<Result<Vec<u8>, _>>()
        .map_err(|e| format!("invalid hex: {e}"))?;
    if bytes.len() != expected_len {
        return Err(format!("expected {expected_len} bytes, got {}", bytes.len()));
    }
    Ok(bytes)
}

fn decode_bytes(value: &Value) -> Result<Vec<u8>, String> {
    let s = value
        .as_str()
        .ok_or_else(|| "expected a string".to_string())?;
    use base64::Engine as _;
    // Prefer base64; fall back to raw bytes.
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s))
        .or_else(|_| Ok::<_, base64::DecodeError>(s.as_bytes().to_vec()))
        .map_err(|e| format!("invalid bytes: {e}"))
}

fn write_tl_string(data: &[u8], out: &mut Vec<u8>) {
    let len = data.len();
    if len < 254 {
        out.push(len as u8);
        out.extend_from_slice(data);
        out.extend(std::iter::repeat(0u8).take((4 - (len + 1) % 4) % 4));
    } else if len <= 0xff_ffff {
        out.push(254);
        out.extend_from_slice(&(len as u32).to_le_bytes()[..3]);
        out.extend_from_slice(data);
        out.extend(std::iter::repeat(0u8).take((4 - len % 4) % 4));
    } else {
        out.push(255);
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.extend_from_slice(data);
        // No padding needed at this size (length is 8 bytes).
    }
}

// ---------------------------------------------------------------------------
// Deserialization (response -> JSON)
// ---------------------------------------------------------------------------

/// Deserialize an RPC response body guided by the function's return type.
fn deserialize_response(schema: &TlSchema, return_ty: &Type, cursor: &mut Cursor) -> Result<Value, String> {
    let is_vector = return_ty.name().eq_ignore_ascii_case("vector");
    if !is_vector {
        return deserialize_value(schema, cursor);
    }
    // A response vector may be boxed (vector#1cb5c415 first) or bare
    // (element count first). Peek the first 4 bytes to tell them apart.
    let inner = return_ty
        .generic_arg
        .as_deref()
        .ok_or_else(|| "vector return type without element type".to_string())?;
    let mut first = [0u8; 4];
    cursor
        .read_exact(&mut first)
        .map_err(|e| format!("truncated vector: {e}"))?;
    let mut len: usize;
    if u32::from_le_bytes(first) == 0x1cb5c415 {
        let mut len_bytes = [0u8; 4];
        cursor
            .read_exact(&mut len_bytes)
            .map_err(|e| format!("truncated vector: {e}"))?;
        len = u32::from_le_bytes(len_bytes) as usize;
    } else {
        len = u32::from_le_bytes(first) as usize;
    }
    len = len.min(10_000);
    let mut items = Vec::with_capacity(len);
    for _ in 0..len {
        items.push(deserialize_typed(schema, inner, cursor)?);
    }
    return Ok(json!({ "@type": "Vector", "items": items }));
    #[allow(unreachable_code)]
    {
    let mut len_bytes = [0u8; 4];
    cursor
        .read_exact(&mut len_bytes)
        .map_err(|e| format!("truncated vector: {e}"))?;
    let len = u32::from_le_bytes(len_bytes) as usize;
    let mut items = Vec::with_capacity(len.min(10_000));
    for _ in 0..len {
        items.push(deserialize_typed(schema, inner, cursor)?);
    }
    Ok(json!({ "@type": "Vector", "items": items }))
    }
}

#[allow(dead_code)]
fn deserialize_value(schema: &TlSchema, cursor: &mut Cursor) -> Result<Value, String> {
    let mut id_bytes = [0u8; 4];
    cursor
        .read_exact(&mut id_bytes)
        .map_err(|e| format!("truncated response: {e}"))?;
    let id = u32::from_le_bytes(id_bytes);

    let def = lookup_constructor(schema, id).ok_or_else(|| {
        let mut rest = Vec::new();
        let _ = cursor.read_to_end(&mut rest);
        format!(
            "response constructor {:08x} not found in schema; raw hex: {}",
            id,
            hex_encode(&rest)
        )
    })?;

    deserialize_def(schema, def, cursor)
}

fn lookup_constructor(schema: &TlSchema, id: u32) -> Option<&Definition> {
    schema
        .defs
        .iter()
        .find(|d| d.category == Category::Types && d.id == id)
}

fn deserialize_def(schema: &TlSchema, def: &Definition, cursor: &mut Cursor) -> Result<Value, String> {
    let mut obj = Map::new();
    obj.insert("@type".into(), Value::String(def.full_name().into()));

    // Flag values encountered so far for this definition.
    let mut flags: HashMap<String, u32> = HashMap::new();
    if std::env::var_os("TG_MCP_DEBUG").is_some() {
        eprintln!("deserialize_def {} at pos {}", def.full_name(), cursor.pos());
    }
    for p in &def.params {
        match &p.ty {
            ParameterType::Flags => {
                let mut b = [0u8; 4];
                cursor
                    .read_exact(&mut b)
                    .map_err(|e| format!("truncated in flags: {e}"))?;
                let v = u32::from_le_bytes(b);
                obj.insert(p.name.clone(), json!(v));
                flags.insert(p.name.clone(), v);
            }
            ParameterType::Normal(n) => {
                if let Some(flag) = &n.flag {
                    let set = flags
                        .get(&flag.name)
                        .copied()
                        .unwrap_or(0)
                        & (1 << flag.index)
                        != 0;
                    if !set {
                        continue;
                    }
                }
                let value = deserialize_typed(schema, &n.ty, cursor)?;
                obj.insert(p.name.clone(), value);
            }
        }
    }
    Ok(Value::Object(obj))
}

fn deserialize_typed(schema: &TlSchema, ty: &Type, cursor: &mut Cursor) -> Result<Value, String> {
    if ty.generic_ref {
        return Err("generic references are not supported in responses".into());
    }

    if ty.name().eq_ignore_ascii_case("vector") {
        let inner = ty
            .generic_arg
            .as_deref()
            .ok_or_else(|| "vector without element type".to_string())?;
        // A field vector may be boxed (vector#1cb5c415 first) or bare
        // (count first). Peek the first 4 bytes to tell them apart.
        let mut first = [0u8; 4];
        cursor
            .read_exact(&mut first)
            .map_err(|e| format!("truncated vector: {e}"))?;
        let len = if u32::from_le_bytes(first) == 0x1cb5c415 {
            let mut len_bytes = [0u8; 4];
            cursor
                .read_exact(&mut len_bytes)
                .map_err(|e| format!("truncated vector: {e}"))?;
            u32::from_le_bytes(len_bytes) as usize
        } else {
            u32::from_le_bytes(first) as usize
        };
        let len = len.min(10_000);
        let mut items = Vec::with_capacity(len);
        for _ in 0..len {
            items.push(deserialize_typed(schema, inner, cursor)?);
        }
        return Ok(Value::Array(items));
    }

    match ty.name() {
        "int" | "int32" => {
            let mut b = [0u8; 4];
            cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(json!(i32::from_le_bytes(b)))
        }
        "long" | "int53" | "int64" => {
            let mut b = [0u8; 8];
            cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(json!(i64::from_le_bytes(b)))
        }
        "double" => {
            let mut b = [0u8; 8];
            cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(json!(f64::from_le_bytes(b)))
        }
        "int128" => {
            let mut b = [0u8; 16];
            cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(Value::String(hex_encode(&b)))
        }
        "int256" => {
            let mut b = [0u8; 32];
            cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(Value::String(hex_encode(&b)))
        }
        "string" => {
            let bytes = read_tl_string(cursor)?;
            Ok(Value::String(
                String::from_utf8(bytes).unwrap_or_else(|e| format!("(invalid utf8: {e})")),
            ))
        }
        "bytes" => {
            let bytes = read_tl_string(cursor)?;
            Ok(Value::String(hex_encode(&bytes)))
        }
        "bool" => {
            let mut b = [0u8; 4];
            cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
            Ok(json!(u32::from_le_bytes(b) == 0x997275b5))
        }
        "true" => {
            // Flagged `true` fields occupy no bytes.
            Ok(json!(true))
        }
        name => {
            if std::env::var_os("TG_MCP_DEBUG").is_some() {
                eprintln!("deserialize_typed boxed ctor for {name:?} at pos {}", cursor.pos());
            }
            let mut id_bytes = [0u8; 4];
            cursor
                .read_exact(&mut id_bytes)
                .map_err(|e| format!("truncated constructor: {e}"))?;
            let id = u32::from_le_bytes(id_bytes);
            let def = lookup_constructor(schema, id).ok_or_else(|| {
                let mut rest = Vec::new();
                let _ = cursor.read_to_end(&mut rest);
                format!(
                    "nested constructor {id:08x} not found in schema; rest hex: {}",
                    hex_encode(&rest)
                )
            })?;
            deserialize_def(schema, def, cursor)
        }
    }
}

fn read_tl_string(cursor: &mut Cursor) -> Result<Vec<u8>, String> {
    let first = cursor.read_byte().map_err(|e| e.to_string())?;
    let len: usize;
    let header: usize;
    if first < 254 {
        len = first as usize;
        header = 1;
    } else if first == 254 {
        let mut b = [0u8; 3];
        cursor
            .read_exact(&mut b)
            .map_err(|e| format!("truncated string length: {e}"))?;
        len = (b[0] as usize) | ((b[1] as usize) << 8) | ((b[2] as usize) << 16);
        header = 4;
    } else {
        return Err("255-length strings are not supported".into());
    }
    let mut data = vec![0u8; len];
    cursor
        .read_exact(&mut data)
        .map_err(|e| format!("truncated string body: {e}"))?;
    let consumed = header + len;
    let padding = (4 - consumed % 4) % 4;
    for _ in 0..padding {
        cursor.read_byte().map_err(|e| format!("truncated padding: {e}"))?;
    }
    Ok(data)
}

fn hex_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push_str(&format!("{b:02x}"));
    }
    s
}
