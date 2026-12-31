//! WSLC resource listing, NDJSON parsing, container stats, run argument building, and progress parsing.

use std::borrow::Cow;
use std::fmt;
use std::time::Duration;

use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value as JsonValue;

use super::locate_wslc;
use crate::api::{LayerProgress, RunContainerOptions, WslcResource, WslcStats};
use crate::platform::run_hidden_command;
use crate::runtime::command::{CommandLogRing, CommandOrigin, with_origin};

/// Zero-copy JSON object key wrapper.
enum JsonKey<'a> {
    Borrowed(&'a str),
    Owned(String),
}

impl JsonKey<'_> {
    fn as_str(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            Self::Owned(s) => s,
        }
    }
}

impl<'de> Deserialize<'de> for JsonKey<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl<'de> Visitor<'de> for KeyVisitor {
            type Value = JsonKey<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object key")
            }
            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(JsonKey::Borrowed(value))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(JsonKey::Owned(value.to_owned()))
            }
            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(JsonKey::Owned(value))
            }
        }
        deserializer.deserialize_str(KeyVisitor)
    }
}

/// Accepts a JSON string, ignoring empty strings and every other JSON type.
struct MaybeString<'de>(Option<Cow<'de, str>>);

impl<'de> Deserialize<'de> for MaybeString<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeString<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(MaybeString(if value.is_empty() {
                    None
                } else {
                    Some(Cow::Borrowed(value))
                }))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(MaybeString(if value.is_empty() {
                    None
                } else {
                    Some(Cow::Owned(value.to_owned()))
                }))
            }
            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(MaybeString(if value.is_empty() {
                    None
                } else {
                    Some(Cow::Owned(value))
                }))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(MaybeString(None))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(MaybeString(None))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(MaybeString(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(MaybeString(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeString(None))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeString(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(MaybeString(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(MaybeString(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Accepts a non-negative JSON integer, ignoring every other JSON type.
struct MaybeU64(Option<u64>);

impl<'de> Deserialize<'de> for MaybeU64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeU64;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(MaybeU64(Some(value)))
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(MaybeU64(u64::try_from(value).ok()))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(MaybeU64(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(MaybeU64(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Parsed resource columns extracted directly while streaming one JSON object.
#[derive(Default)]
struct RawResource<'de> {
    id_key: Option<Cow<'de, str>>,
    names_key: Option<Cow<'de, str>>,
    name_key: Option<Cow<'de, str>>,
    state: Option<Cow<'de, str>>,
    image: Option<Cow<'de, str>>,
    ports: Option<Cow<'de, str>>,
    repository: Option<Cow<'de, str>>,
    tag: Option<Cow<'de, str>>,
    driver: Option<Cow<'de, str>>,
    subnet: Option<Cow<'de, str>>,
    created: Option<Cow<'de, str>>,
    size_bytes_key: Option<u64>,
    size_key: Option<u64>,
}

fn keep<'de>(slot: &mut Option<Cow<'de, str>>, value: Option<Cow<'de, str>>) {
    if slot.is_none() {
        *slot = value;
    }
}

impl<'de> Deserialize<'de> for RawResource<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RawResource<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a WSLC resource object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut raw = RawResource::default();
                while let Some(key) = map.next_key::<JsonKey<'de>>()? {
                    match key.as_str() {
                        "ID" | "Id" | "id" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.id_key, v);
                        }
                        "Names" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            if raw.names_key.is_none() {
                                raw.names_key = v;
                            }
                        }
                        "Name" | "name" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.name_key, v);
                        }
                        "State" | "state" | "Status" | "status" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.state, v);
                        }
                        "Image" | "image" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.image, v);
                        }
                        "Ports" | "ports" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.ports, v);
                        }
                        "Repository" | "repository" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.repository, v);
                        }
                        "Tag" | "tag" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.tag, v);
                        }
                        "Driver" | "driver" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.driver, v);
                        }
                        "Subnet" | "subnet" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.subnet, v);
                        }
                        "CreatedAt" | "Created" | "created" => {
                            let v = map.next_value::<MaybeString>()?.0;
                            keep(&mut raw.created, v);
                        }
                        "SizeBytes" => {
                            raw.size_bytes_key = map.next_value::<MaybeU64>()?.0;
                        }
                        "Size" => {
                            raw.size_key = map.next_value::<MaybeU64>()?.0;
                        }
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(raw)
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawResource::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(RawResource::default())
            }
        }
        deserializer.deserialize_any(V)
    }
}

impl RawResource<'_> {
    fn into_resource(self, session: &str, kind: &str) -> WslcResource {
        let id = self
            .id_key
            .as_deref()
            .or(self.name_key.as_deref())
            .unwrap_or_default()
            .to_owned();
        let name = match kind {
            "image" => {
                let repo = self.repository.as_deref().unwrap_or_default();
                let tag = self.tag.as_deref().unwrap_or_default();
                if !repo.is_empty() && repo != "<none>" {
                    if !tag.is_empty() && tag != "<none>" {
                        format!("{repo}:{tag}")
                    } else {
                        repo.to_owned()
                    }
                } else {
                    self.names_key
                        .or(self.id_key)
                        .map(Cow::into_owned)
                        .unwrap_or_else(|| id.clone())
                }
            }
            _ => self
                .names_key
                .or(self.name_key)
                .or(self.id_key)
                .map(Cow::into_owned)
                .unwrap_or_else(|| id.clone()),
        };
        WslcResource {
            kind: kind.to_owned(),
            session: session.to_owned(),
            id,
            name,
            state: self.state.map(Cow::into_owned),
            image: self.image.map(Cow::into_owned),
            ports: self.ports.map(Cow::into_owned),
            driver: self.driver.map(Cow::into_owned),
            subnet: self.subnet.map(Cow::into_owned),
            size_bytes: self.size_bytes_key.or(self.size_key),
            created: self.created.map(Cow::into_owned),
        }
    }
}

fn first_str(v: &JsonValue, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(|x| x.as_str())
            && !s.is_empty()
        {
            return Some(s.to_owned());
        }
    }
    None
}

fn skip_json_ws(bytes: &[u8], i: &mut usize) {
    while let Some(&b) = bytes.get(*i) {
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
            *i += 1;
        } else {
            break;
        }
    }
}

/// Scans an escape-free JSON string starting at `*i` (which must point at `"`).
/// Returns `None` for escapes, control characters, or truncated input so serde can handle them.
fn scan_plain_string<'a>(line: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = line.as_bytes();
    if bytes.get(*i) != Some(&b'"') {
        return None;
    }
    let start = *i + 1;
    let mut end = start;
    while let Some(&b) = bytes.get(end) {
        match b {
            b'"' => {
                *i = end + 1;
                return line.get(start..end);
            }
            b'\\' | 0..=0x1f => return None,
            _ => end += 1,
        }
    }
    None
}

/// Zero-copy parse for flat single-line JSON objects; returns `None` when the full serde path is needed.
fn try_parse_fast<'a>(line: &'a str) -> Option<RawResource<'a>> {
    let bytes = line.as_bytes();
    let mut i = 0;
    skip_json_ws(bytes, &mut i);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let mut raw = RawResource::default();
    skip_json_ws(bytes, &mut i);
    if bytes.get(i) == Some(&b'}') {
        i += 1;
        skip_json_ws(bytes, &mut i);
        return (i == bytes.len()).then_some(raw);
    }
    loop {
        let key = scan_plain_string(line, &mut i)?;
        skip_json_ws(bytes, &mut i);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        skip_json_ws(bytes, &mut i);
        if matches!(
            key,
            "ID" | "Id"
                | "id"
                | "Names"
                | "Name"
                | "name"
                | "State"
                | "state"
                | "Status"
                | "status"
                | "Image"
                | "image"
                | "Ports"
                | "ports"
                | "Repository"
                | "repository"
                | "Tag"
                | "tag"
                | "Driver"
                | "driver"
                | "Subnet"
                | "subnet"
                | "CreatedAt"
                | "Created"
                | "created"
        ) {
            let s = scan_plain_string(line, &mut i)?;
            let v = if s.is_empty() {
                None
            } else {
                Some(Cow::Borrowed(s))
            };
            match key {
                "ID" | "Id" | "id" => keep(&mut raw.id_key, v),
                "Names" => {
                    if raw.names_key.is_none() {
                        raw.names_key = v;
                    }
                }
                "Name" | "name" => keep(&mut raw.name_key, v),
                "State" | "state" | "Status" | "status" => keep(&mut raw.state, v),
                "Image" | "image" => keep(&mut raw.image, v),
                "Ports" | "ports" => keep(&mut raw.ports, v),
                "Repository" | "repository" => keep(&mut raw.repository, v),
                "Tag" | "tag" => keep(&mut raw.tag, v),
                "Driver" | "driver" => keep(&mut raw.driver, v),
                "Subnet" | "subnet" => keep(&mut raw.subnet, v),
                _ => keep(&mut raw.created, v),
            }
        } else if matches!(key, "SizeBytes" | "Size") {
            let start = i;
            let mut value: u64 = 0;
            while let Some(&b) = bytes.get(i) {
                if !b.is_ascii_digit() {
                    break;
                }
                value = value.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
                i += 1;
            }
            let digits = i - start;
            if digits == 0 || (digits > 1 && bytes[start] == b'0') {
                return None;
            }
            if !matches!(
                bytes.get(i),
                Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}')
            ) {
                return None;
            }
            if key == "SizeBytes" {
                raw.size_bytes_key = Some(value);
            } else {
                raw.size_key = Some(value);
            }
        } else {
            match bytes.get(i) {
                Some(b'"') => {
                    scan_plain_string(line, &mut i)?;
                }
                Some(b'-') | Some(b'0'..=b'9') => {
                    if bytes[i] == b'-' {
                        i += 1;
                    }
                    let start = i;
                    while let Some(&b) = bytes.get(i) {
                        if b.is_ascii_digit() {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    if i == start
                        || !matches!(
                            bytes.get(i),
                            Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}')
                        )
                    {
                        return None;
                    }
                }
                Some(b't') if line[i..].starts_with("true") => i += 4,
                Some(b'f') if line[i..].starts_with("false") => i += 5,
                Some(b'n') if line[i..].starts_with("null") => i += 4,
                _ => return None,
            }
            if !matches!(
                bytes.get(i),
                Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}')
            ) {
                return None;
            }
        }
        skip_json_ws(bytes, &mut i);
        match bytes.get(i) {
            Some(b',') => i += 1,
            Some(b'}') => {
                i += 1;
                skip_json_ws(bytes, &mut i);
                return (i == bytes.len()).then_some(raw);
            }
            _ => return None,
        }
        skip_json_ws(bytes, &mut i);
    }
}

/// Parses NDJSON (or JSON array) lines into structured [`WslcResource`] records.
pub fn parse_wslc_ndjson(session: &str, kind: &str, output: &str) -> Vec<WslcResource> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        let mut out: Vec<WslcResource> = serde_json::from_str::<Vec<RawResource<'_>>>(trimmed)
            .unwrap_or_default()
            .into_iter()
            .map(|raw| raw.into_resource(session, kind))
            .collect();
        out.shrink_to_fit();
        return out;
    }
    let estimated_lines = trimmed.bytes().filter(|&b| b == b'\n').count() + 1;
    let mut out = Vec::with_capacity(estimated_lines);
    for line in trimmed.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let parsed = try_parse_fast(l).or_else(|| serde_json::from_str::<RawResource<'_>>(l).ok());
        if let Some(raw) = parsed {
            out.push(raw.into_resource(session, kind));
        }
    }
    out.shrink_to_fit();
    out
}

/// Lists containers, images, volumes, and networks in parallel for an accessible session.
pub fn list_resources_with_runner<F>(session: &str, runner: F) -> Result<Vec<WslcResource>, String>
where
    F: Fn(&[String]) -> Result<(i32, String, String), String> + Sync,
{
    let c_args = vec![
        "--session".to_owned(),
        session.to_owned(),
        "list".to_owned(),
        "--all".to_owned(),
        "--no-trunc".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
    ];
    let i_args = vec![
        "--session".to_owned(),
        session.to_owned(),
        "images".to_owned(),
        "--all".to_owned(),
        "--digests".to_owned(),
        "--no-trunc".to_owned(),
        "--verbose".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
    ];
    let v_args = vec![
        "--session".to_owned(),
        session.to_owned(),
        "volume".to_owned(),
        "list".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
    ];
    let n_args = vec![
        "--session".to_owned(),
        session.to_owned(),
        "network".to_owned(),
        "list".to_owned(),
        "--no-trunc".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
    ];

    let (r_c, r_i, r_v, r_n) = std::thread::scope(|s| {
        let h1 = s.spawn(|| runner(&c_args));
        let h2 = s.spawn(|| runner(&i_args));
        let h3 = s.spawn(|| runner(&v_args));
        let h4 = s.spawn(|| runner(&n_args));
        (
            h1.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h2.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h3.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h4.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
        )
    });

    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (kind, res) in [
        ("container", r_c),
        ("image", r_i),
        ("volume", r_v),
        ("network", r_n),
    ] {
        match res {
            Ok((0, stdout, _)) => out.extend(parse_wslc_ndjson(session, kind, &stdout)),
            Ok((code, _, stderr)) => {
                errors.push(format!("{kind} (exit {code}): {}", stderr.trim()))
            }
            Err(err) => errors.push(format!("{kind}: {err}")),
        }
    }
    if !errors.is_empty() {
        return Err(format!(
            "ERR_COMMAND_FAILED: failed to list WSLC resources: {}",
            errors.join("; ")
        ));
    }
    Ok(out)
}

/// Returns the first JSON object from an inspect result (array or object).
fn first_json_object(value: &JsonValue) -> Option<&JsonValue> {
    match value {
        JsonValue::Array(items) => items.first(),
        JsonValue::Object(_) => Some(value),
        _ => None,
    }
}

fn json_looks_in_use(value: &JsonValue) -> bool {
    match value {
        JsonValue::Array(items) => !items.is_empty(),
        JsonValue::Object(map) => !map.is_empty(),
        JsonValue::String(text) => !text.trim().is_empty(),
        JsonValue::Number(n) => n.as_u64().unwrap_or(0) > 0,
        JsonValue::Bool(b) => *b,
        JsonValue::Null => false,
    }
}

fn is_dangling_image(resource: &WslcResource) -> bool {
    let name = resource.name.as_str();
    if name.contains("<none>") {
        return true;
    }
    let last_colon = name.rfind(':');
    let last_slash = name.rfind('/');
    last_colon.is_none_or(|colon| last_slash.is_some_and(|slash| colon < slash))
}

fn is_anonymous_volume(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Computes the resources that `prune` will remove for `kind` using inspection.
pub fn prune_candidates(
    log_ring: &CommandLogRing,
    session: &str,
    kind: &str,
) -> Result<Vec<WslcResource>, String> {
    let list = list_resources(log_ring, session)?;
    match kind {
        "image" => {
            let mut out = Vec::new();
            for resource in list.into_iter().filter(|r| r.kind == "image") {
                if !is_dangling_image(&resource) {
                    continue;
                }
                let id = if resource.id.is_empty() {
                    resource.name.as_str()
                } else {
                    resource.id.as_str()
                };
                if let Ok(inspect) = inspect_resource(log_ring, session, "image", id)
                    && let Some(obj) = first_json_object(&inspect)
                    && obj.get("Containers").is_some_and(json_looks_in_use)
                {
                    continue;
                }
                out.push(resource);
            }
            Ok(out)
        }
        "volume" => {
            let mut out = Vec::new();
            for resource in list.into_iter().filter(|r| r.kind == "volume") {
                if !resource
                    .driver
                    .as_deref()
                    .unwrap_or("")
                    .eq_ignore_ascii_case("guest")
                    || !is_anonymous_volume(&resource.name)
                {
                    continue;
                }
                let id = if resource.id.is_empty() {
                    resource.name.as_str()
                } else {
                    resource.id.as_str()
                };
                let Ok(inspect) = inspect_resource(log_ring, session, "volume", id) else {
                    continue;
                };
                let Some(obj) = first_json_object(&inspect) else {
                    continue;
                };
                let driver = obj.get("Driver").and_then(|v| v.as_str()).unwrap_or("");
                let options_empty = obj.get("Options").is_none_or(|v| match v {
                    JsonValue::Null => true,
                    JsonValue::String(text) => text.trim().is_empty(),
                    JsonValue::Object(map) => map.is_empty(),
                    _ => false,
                });
                if driver.eq_ignore_ascii_case("guest") && options_empty {
                    out.push(resource);
                }
            }
            Ok(out)
        }
        other => Err(format!(
            "ERR_INVALID_ARGUMENT: prune is not supported for resource kind `{other}`"
        )),
    }
}

/// Returns true when a network currently lists any connected containers.
pub fn network_has_containers(log_ring: &CommandLogRing, session: &str, id: &str) -> Option<bool> {
    let inspect = inspect_resource(log_ring, session, "network", id).ok()?;
    let obj = first_json_object(&inspect)?;
    let containers = obj.get("Containers")?;
    Some(json_looks_in_use(containers))
}

/// Lists all resources in `session` via `wslc.exe` in parallel.
pub fn list_resources(
    log_ring: &CommandLogRing,
    session: &str,
) -> Result<Vec<WslcResource>, String> {
    let exe = locate_wslc()
        .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
        .display()
        .to_string();
    list_resources_with_runner(session, |args| {
        let out = with_origin(CommandOrigin::BackgroundProbe, || {
            run_hidden_command(
                log_ring,
                "wslc",
                &exe,
                args,
                None,
                None,
                Duration::from_secs(20),
                None,
                None,
            )
        })?;
        Ok((out.exit_code, out.stdout, out.stderr))
    })
}

/// Inspects a resource (`container`, `image`, `volume`, or `network`) returning parsed JSON.
pub fn inspect_resource(
    log_ring: &CommandLogRing,
    session: &str,
    kind: &str,
    id: &str,
) -> Result<JsonValue, String> {
    let exe = locate_wslc()
        .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
        .display()
        .to_string();
    let args = match kind {
        "container" => vec![
            "--session".to_owned(),
            session.to_owned(),
            "inspect".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
            id.to_owned(),
        ],
        "image" | "volume" | "network" => vec![
            "--session".to_owned(),
            session.to_owned(),
            kind.to_owned(),
            "inspect".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
            id.to_owned(),
        ],
        _ => {
            return Err(format!(
                "ERR_INVALID_ARGUMENT: unknown resource kind `{kind}`"
            ));
        }
    };
    let out = with_origin(CommandOrigin::UserOperation, || {
        run_hidden_command(
            log_ring,
            "wslc",
            &exe,
            &args,
            None,
            None,
            Duration::from_secs(20),
            None,
            None,
        )
    })?;
    if !out.success() {
        return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
    }
    match serde_json::from_str(&out.stdout) {
        Ok(value) => Ok(value),
        Err(_) => Ok(JsonValue::String(out.stdout)),
    }
}

/// Fetches a single stats snapshot for a running container.
pub fn container_stats(
    log_ring: &CommandLogRing,
    session: &str,
    id: &str,
) -> Result<Vec<WslcStats>, String> {
    let exe = locate_wslc()
        .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
        .display()
        .to_string();
    let args = vec![
        "--session".to_owned(),
        session.to_owned(),
        "stats".to_owned(),
        "--no-stream".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
        id.to_owned(),
    ];
    let out = with_origin(CommandOrigin::BackgroundProbe, || {
        run_hidden_command(
            log_ring,
            "wslc",
            &exe,
            &args,
            None,
            None,
            Duration::from_secs(15),
            None,
            None,
        )
    })?;
    if !out.success() {
        return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
    }
    let mut rows = Vec::new();
    for line in out.stdout.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<JsonValue>(l) {
            rows.push(WslcStats {
                id: first_str(&v, &["ID", "Container", "id"]).unwrap_or_else(|| id.to_owned()),
                name: first_str(&v, &["Name", "name"]).unwrap_or_default(),
                cpu_percent: first_str(&v, &["CPUPerc", "cpuPercent"])
                    .unwrap_or_else(|| "0%".to_owned()),
                mem_usage: first_str(&v, &["MemUsage", "memUsage"]).unwrap_or_default(),
                mem_percent: first_str(&v, &["MemPerc", "memPercent"])
                    .unwrap_or_else(|| "0%".to_owned()),
                net_io: first_str(&v, &["NetIO", "netIo"]).unwrap_or_default(),
                block_io: first_str(&v, &["BlockIO", "blockIo"]).unwrap_or_default(),
                pids: first_str(&v, &["PIDs", "pids"]).unwrap_or_else(|| "0".to_owned()),
            });
        }
    }
    Ok(rows)
}

/// Validates [`RunContainerOptions`] and builds `wslc run` CLI arguments.
pub fn build_run_args(session: &str, opts: &RunContainerOptions) -> Result<Vec<String>, String> {
    if opts.image.trim().is_empty() {
        return Err("ERR_INVALID_ARGUMENT: container image is required".to_owned());
    }
    if opts.remove_on_exit && opts.restart_policy.eq_ignore_ascii_case("always") {
        return Err(
            "ERR_INVALID_ARGUMENT: removeOnExit (--rm) conflicts with restartPolicy=always"
                .to_owned(),
        );
    }
    let mut args = vec!["--session".to_owned(), session.to_owned(), "run".to_owned()];
    if opts.interactive {
        args.push("-i".to_owned());
        args.push("-t".to_owned());
    } else {
        args.push("-d".to_owned());
    }
    if let Some(name) = opts
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--name".to_owned());
        args.push(name.to_owned());
    }
    if !opts.restart_policy.is_empty() && opts.restart_policy != "no" {
        args.push("--restart".to_owned());
        args.push(opts.restart_policy.clone());
    }
    if opts.remove_on_exit {
        args.push("--rm".to_owned());
    }
    for p in &opts.ports {
        let host = p.host_port.trim();
        let cont = p.container_port.trim();
        if host.is_empty() || cont.is_empty() {
            return Err(
                "ERR_INVALID_ARGUMENT: port mapping requires host and container ports".to_owned(),
            );
        }
        let proto = if p.protocol.eq_ignore_ascii_case("udp") {
            "udp"
        } else {
            "tcp"
        };
        let spec = if let Some(ip) = p
            .host_ip
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            format!("{ip}:{host}:{cont}/{proto}")
        } else {
            format!("{host}:{cont}/{proto}")
        };
        args.push("--publish".to_owned());
        args.push(spec);
    }
    for m in &opts.mounts {
        if m.source.trim().is_empty() || m.target.trim().is_empty() {
            return Err("ERR_INVALID_ARGUMENT: mount requires source and target".to_owned());
        }
        let kind = if m.mount_type == "volume" {
            "volume"
        } else {
            "bind"
        };
        let mut spec = format!(
            "type={kind},source={},target={}",
            m.source.trim(),
            m.target.trim()
        );
        if m.readonly {
            spec.push_str(",readonly");
        }
        args.push("--mount".to_owned());
        args.push(spec);
    }
    for e in &opts.env {
        if e.key.trim().is_empty() {
            return Err(
                "ERR_INVALID_ARGUMENT: environment variable key cannot be empty".to_owned(),
            );
        }
        args.push("--env".to_owned());
        args.push(format!("{}={}", e.key.trim(), e.value));
    }
    for l in &opts.labels {
        if l.key.trim().is_empty() {
            return Err("ERR_INVALID_ARGUMENT: label key cannot be empty".to_owned());
        }
        args.push("--label".to_owned());
        args.push(format!("{}={}", l.key.trim(), l.value));
    }
    if let Some(ep) = opts
        .entrypoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--entrypoint".to_owned());
        args.push(ep.to_owned());
    }
    if let Some(wd) = opts
        .workdir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--workdir".to_owned());
        args.push(wd.to_owned());
    }
    if let Some(user) = opts
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--user".to_owned());
        args.push(user.to_owned());
    }
    if let Some(net) = opts
        .network
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("--network".to_owned());
        args.push(net.to_owned());
    }
    if let Some(cpus) = opts
        .cpus
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if cpus.parse::<f64>().is_err_and(|_| true) || cpus.parse::<f64>().unwrap_or(0.0) <= 0.0 {
            return Err("ERR_INVALID_ARGUMENT: CPU cores must be positive".to_owned());
        }
        args.push("--cpus".to_owned());
        args.push(cpus.to_owned());
    }
    if let Some(mem) = opts.memory_mib {
        if mem < 4 {
            return Err("ERR_INVALID_ARGUMENT: memory limit must be at least 4 MiB".to_owned());
        }
        args.push("--memory".to_owned());
        args.push(format!("{mem}m"));
    }
    args.push(opts.image.trim().to_owned());
    args.extend(opts.command.iter().cloned());
    Ok(args)
}

/// Parses a single pull/push progress line into a normalized [`LayerProgress`].
pub fn parse_layer_progress_line(line: &str) -> Option<LayerProgress> {
    let trimmed = line.trim();
    let (id, rest) = trimmed.split_once(':')?;
    let id = id.trim();
    if id.len() < 6 || id.len() > 72 || id.contains(' ') {
        return None;
    }
    let detail = rest.trim();
    let lower = detail.to_ascii_lowercase();
    let status = if lower.contains("pull complete")
        || lower.contains("pushed")
        || lower.contains("already exists")
    {
        "complete"
    } else if lower.contains("extract") {
        "extracting"
    } else if lower.contains("verif") {
        "verifying"
    } else if lower.contains("download") || lower.contains("pulling fs") {
        "downloading"
    } else if lower.contains("push") || lower.contains("upload") {
        "uploading"
    } else {
        "pending"
    };
    Some(LayerProgress {
        id: id.to_owned(),
        status: status.to_owned(),
        detail: detail.to_owned(),
    })
}
