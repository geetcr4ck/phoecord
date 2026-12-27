//! FontLoader: loads Google Fonts into Phoenix's font slots (Equicord: FontLoader).
//!
//! Ported from Equicord `src/equicordplugins/fontLoader/index.tsx` (GPL-3.0-or-later,
//! Copyright (c) 2025 Vendicated and contributors; author vmohammad).

use phoecord_core::{
    Event, EventKind, FontFile, FontPack, FontUpdate, Host, Layer, Manifest, MenuEntry, MenuKind,
    Plugin, Val, Verdict,
};
use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};

pub const PLUGIN_ID: &str = "font_loader";
pub const WEIGHTS: &str = "300;400;500;600;700";
pub const MAX_RESULTS: usize = 12;

const MAX_FONT_FILES: usize = 16;
const MAX_SLUG_LEN: usize = 96;
const MAX_FILENAME_STEM_LEN: usize = 100;
const SLUG_SUFFIX: &str = "-reg-v1";
const SEARCH_URL: &str =
    "https://fonts.google.com/$rpc/fonts.fe.catalog.actions.metadata.MetadataService/FontSearch";
const CSS2_BASE: &str = "https://fonts.googleapis.com/css2?family=";
const GSTATIC_PREFIX: &str = "https://fonts.gstatic.com/";
const CSS2_USER_AGENT: &str = "PhoeCord-FontLoader/1";
const SETTING_SELECTED: &str = "selectedFont";
const SETTING_MONO: &str = "monoFont";
const SETTING_APPLY_CODE: &str = "applyOnCodeBlocks";
const PAGE_ENTRY: &str = "page";
const PAGE_LABEL: &str = "menu-page";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontResult {
    pub family: String,
    pub display_name: String,
    pub authors: Vec<String>,
    pub category: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Css2Error {
    Empty,
    OnlyWoff2,
}

pub struct FontLoader {
    manifest: Manifest,
    ready_state: Mutex<Option<(String, String, bool)>>,
}

impl FontLoader {
    pub fn new() -> FontLoader {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "FontLoader",
            env!("CARGO_PKG_VERSION"),
            "Loads fonts from Google Fonts into Phoenix",
        );
        m.authors = vec!["vmohammad".into(), "geetcr4ck".into()];
        m.vencord = None;
        m.layers = vec![Layer::Theme, Layer::Ui];
        m.fetch = vec![
            "fonts.google.com".into(),
            "fonts.googleapis.com".into(),
            "fonts.gstatic.com".into(),
        ];
        m.menu = vec![MenuEntry::new(PAGE_ENTRY, PAGE_LABEL).in_menu(MenuKind::SettingsPage)];
        FontLoader {
            manifest: m,
            ready_state: Mutex::new(None),
        }
    }
    fn lock_ready(&self) -> MutexGuard<'_, Option<(String, String, bool)>> {
        self.ready_state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    fn on_ready(&self, host: &mut dyn Host) {
        let selected = setting_str(host, SETTING_SELECTED);
        let mono = setting_str(host, SETTING_MONO);
        let apply_code = host
            .setting(SETTING_APPLY_CODE)
            .and_then(|val| val.as_bool())
            .unwrap_or(false);
        let tuple = (
            selected.trim().to_string(),
            mono.trim().to_string(),
            apply_code,
        );
        if self.lock_ready().as_ref() == Some(&tuple) {
            return;
        }

        let (main, mono_role) = effective_roles(&tuple.0, &tuple.1, tuple.2);
        if main.is_none() && mono_role.is_none() {
            *self.lock_ready() = None;
            return;
        }

        let main_role = main.map(|family| {
            let slug = slug_for(&family);
            (family, slug)
        });
        let mono_role = mono_role.map(|family| {
            let slug = slug_for(&family);
            (family, slug)
        });

        let mut seen = HashSet::new();
        let mut missing = Vec::new();
        for (family, slug) in main_role.iter().chain(mono_role.iter()) {
            if seen.insert(slug.as_str()) && !host.font_cache_has(slug) {
                missing.push(family.as_str());
            }
        }
        if !missing.is_empty() {
            *self.lock_ready() = Some(tuple);
            let families = missing.join(", ");
            let fallback = format!(
                "Cached font missing for {families}. Open FontLoader settings and click Apply."
            );
            let body = tr_or(
                host,
                "font_loader-missing-cached",
                &[("families", &families)],
                fallback,
            );
            host.notify("FontLoader", &body);
            return;
        }

        let cached_pack = |(_, slug): (String, String)| FontPack {
            family: String::new(),
            slug,
            files: Vec::new(),
        };
        let update = FontUpdate {
            main: main_role.map(cached_pack),
            mono: mono_role.map(cached_pack),
        };
        match host.apply_fonts(update) {
            Ok(()) => *self.lock_ready() = Some(tuple),
            Err(err) => host.log(&format!("FontLoader: failed to apply cached fonts: {err}")),
        }
    }
}

impl Default for FontLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for FontLoader {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name: "READY" })
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name: "READY", .. } = event {
            self.on_ready(host);
        }
        Verdict::Pass
    }
}

fn setting_str(host: &dyn Host, key: &str) -> String {
    host.setting(key)
        .and_then(|val| val.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn tr_or(host: &dyn Host, key: &str, args: &[(&str, &str)], fallback: String) -> String {
    let text = host.t(key, args);
    if text == key { fallback } else { text }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

pub fn slug_for(family: &str) -> String {
    let mut stem = String::new();
    for b in family.bytes() {
        if b.is_ascii_alphanumeric() {
            stem.push(b.to_ascii_lowercase() as char);
        } else if !stem.is_empty() && !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let max_stem = MAX_SLUG_LEN - SLUG_SUFFIX.len();
    let trimmed = stem.trim_end_matches('-');
    let capped = if trimmed.len() > max_stem {
        trimmed[..max_stem].trim_end_matches('-')
    } else {
        trimmed
    };
    if capped.is_empty() {
        let hash = fnv1a_64(family.trim().as_bytes());
        format!("font-{hash:016x}{SLUG_SUFFIX}")
    } else {
        format!("{capped}{SLUG_SUFFIX}")
    }
}

pub fn effective_roles(
    selected: &str,
    mono: &str,
    apply_code: bool,
) -> (Option<String>, Option<String>) {
    let trimmed = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    let main = trimmed(selected);
    let mono = trimmed(mono).or_else(|| apply_code.then(|| main.clone()).flatten());
    (main, mono)
}

pub fn parse_search_response(val: &Val) -> Vec<FontResult> {
    let Some(items) = val.as_list().get(1).map(Val::as_list) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in items {
        let Some(fields) = entry.as_list().get(1).map(Val::as_list) else {
            continue;
        };
        let Some(family) = fields
            .first()
            .and_then(Val::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let display_name = fields
            .get(1)
            .and_then(Val::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(family)
            .to_string();
        let authors = fields
            .get(2)
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .filter_map(Val::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let category = fields.get(3).and_then(Val::as_i64);
        out.push(FontResult {
            family: family.to_string(),
            display_name,
            authors,
            category,
        });
        if out.len() == MAX_RESULTS {
            break;
        }
    }
    out
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn skip_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_css_comment(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

fn next_font_face_block(css: &str, mut i: usize) -> Option<(&str, usize)> {
    const NEEDLE: &[u8] = b"@font-face";
    let bytes = css.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_css_comment(bytes, i);
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            i = skip_quoted(bytes, i, bytes[i]);
            continue;
        }
        let end_kw = i + NEEDLE.len();
        let matched = end_kw <= bytes.len()
            && bytes[i..end_kw].eq_ignore_ascii_case(NEEDLE)
            && bytes.get(end_kw).is_none_or(|b| !is_ident_byte(*b));
        if !matched {
            i += 1;
            continue;
        }

        let mut j = end_kw;
        while j < bytes.len() {
            if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
                j = skip_css_comment(bytes, j);
                continue;
            }
            if bytes[j] == b'{' {
                break;
            }
            if bytes[j] == b';' {
                j = bytes.len();
                break;
            }
            j += 1;
        }
        if j >= bytes.len() || bytes[j] != b'{' {
            i = end_kw;
            continue;
        }

        let body_start = j + 1;
        let mut k = body_start;
        while k < bytes.len() {
            if bytes[k] == b'/' && bytes.get(k + 1) == Some(&b'*') {
                k = skip_css_comment(bytes, k);
                continue;
            }
            if bytes[k] == b'\'' || bytes[k] == b'"' {
                k = skip_quoted(bytes, k, bytes[k]);
                continue;
            }
            if bytes[k] == b'}' {
                return Some((&css[body_start..k], k + 1));
            }
            k += 1;
        }
        return None;
    }
    None
}

fn extract_css_urls(block: &str) -> Vec<&str> {
    const NEEDLE: &[u8] = b"url(";
    let bytes = block.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + NEEDLE.len() <= bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_css_comment(bytes, i);
            continue;
        }
        let prev_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
        if !prev_ok || !bytes[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            i += 1;
            continue;
        }
        let mut j = i + NEEDLE.len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let (url, next) = if bytes[j] == b'\'' || bytes[j] == b'"' {
            let quote = bytes[j];
            let start = j + 1;
            let end_q = skip_quoted(bytes, j, quote);
            if end_q > start && bytes[end_q - 1] == quote {
                let mut close = end_q;
                while close < bytes.len() && bytes[close].is_ascii_whitespace() {
                    close += 1;
                }
                if bytes.get(close) == Some(&b')') {
                    (&block[start..end_q - 1], close + 1)
                } else {
                    i = end_q;
                    continue;
                }
            } else {
                break;
            }
        } else {
            let start = j;
            while j < bytes.len() && bytes[j] != b')' {
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            (&block[start..j], j + 1)
        };
        out.push(url.trim());
        i = next;
    }
    out
}

fn unique_font_filename(path: &str, ext: &str, seen_names: &mut HashSet<String>) -> String {
    let raw_file = path.rsplit('/').next().unwrap_or("");
    let raw_stem = raw_file.rsplit_once('.').map_or("", |(s, _)| s);
    let mut stem = String::new();
    for b in raw_stem.bytes() {
        let ch = if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
            b as char
        } else {
            '_'
        };
        // Skip leading dots and consecutive dots so host filename checks accept the result.
        if ch == '.' && (stem.is_empty() || stem.ends_with('.')) {
            continue;
        }
        stem.push(ch);
        if stem.len() == MAX_FILENAME_STEM_LEN {
            break;
        }
    }
    let stem = stem.trim_end_matches('.');
    let stem = if stem.is_empty() { "font" } else { stem };
    let ext = ext.to_ascii_lowercase();

    let base = format!("{stem}.{ext}");
    if seen_names.insert(base.to_ascii_lowercase()) {
        return base;
    }
    for n in 2.. {
        let candidate = format!("{stem}-{n}.{ext}");
        if seen_names.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}

pub fn parse_css2_font_urls(css: &str) -> Result<Vec<(String, String)>, Css2Error> {
    let mut out = Vec::new();
    let mut seen_urls = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut saw_woff2 = false;
    let mut cursor = 0;

    while let Some((block, next)) = next_font_face_block(css, cursor) {
        cursor = next;
        for url in extract_css_urls(block) {
            let Some(rest) = url.strip_prefix(GSTATIC_PREFIX) else {
                continue;
            };
            if rest.starts_with('/') || url.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'\\') {
                continue;
            }
            let path = rest.split(['?', '#']).next().unwrap_or("");
            let Some((_, ext)) = path.rsplit_once('.') else {
                continue;
            };
            if ext.eq_ignore_ascii_case("woff2") {
                saw_woff2 = true;
                continue;
            }
            if !(ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf")) {
                continue;
            }
            if !seen_urls.insert(url.to_string()) {
                continue;
            }
            let name = unique_font_filename(path, ext, &mut seen_names);
            out.push((url.to_string(), name));
        }
    }

    if !out.is_empty() {
        Ok(out)
    } else if saw_woff2 {
        Err(Css2Error::OnlyWoff2)
    } else {
        Err(Css2Error::Empty)
    }
}

#[allow(dead_code)]
pub(crate) fn search_fonts(host: &mut dyn Host, query: &str) -> Result<Vec<FontResult>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let body = Val::from_json(serde_json::json!([
        [q, null, null, null, null, null, 1],
        [5],
        null,
        16
    ]));
    let headers = [
        ("content-type", "application/json+protobuf"),
        ("x-user-agent", "grpc-web-javascript/0.1"),
    ];
    let resp = host.fetch_with("POST", SEARCH_URL, &headers, Some(&body))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("Google Fonts search returned HTTP {}", resp.status));
    }
    let val = if let Some(body) = resp.body {
        body
    } else if let Some(text) = resp.text {
        let json: serde_json::Value = serde_json::from_str(&text)
            .map_err(|err| format!("Google Fonts search returned invalid JSON: {err}"))?;
        Val::from_json(json)
    } else if let Some(bytes) = resp.bytes {
        let json: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|err| format!("Google Fonts search returned invalid JSON: {err}"))?;
        Val::from_json(json)
    } else {
        return Err("Google Fonts search returned an empty body".into());
    };
    Ok(parse_search_response(&val))
}

#[allow(dead_code)]
pub(crate) fn download_family(host: &mut dyn Host, family: &str) -> Result<FontPack, String> {
    let family = family.trim();
    if family.is_empty() {
        return Err("Font family name is empty".into());
    }
    let encoded = crate::music_rich_presence::encode_component(family);
    let headers = [("user-agent", CSS2_USER_AGENT)];
    let primary = format!("{CSS2_BASE}{encoded}:wght@{WEIGHTS}&display=swap");
    let mut resp = host.fetch_with("GET", &primary, &headers, None)?;
    if resp.status == 400 {
        let fallback = format!("{CSS2_BASE}{encoded}&display=swap");
        resp = host.fetch_with("GET", &fallback, &headers, None)?;
    }
    if !(200..300).contains(&resp.status) {
        return Err(format!("Google Fonts CSS2 returned HTTP {}", resp.status));
    }
    let css = resp
        .text
        .or_else(|| resp.bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
        .ok_or_else(|| "Google Fonts CSS2 returned an empty body".to_string())?;
    let mut urls = parse_css2_font_urls(&css).map_err(|err| match err {
        Css2Error::OnlyWoff2 => format!("{family} only exposes woff2 files, not TTF or OTF"),
        Css2Error::Empty => format!("No usable TTF or OTF URLs found for {family}"),
    })?;
    urls.truncate(MAX_FONT_FILES);

    let mut files = Vec::with_capacity(urls.len());
    for (url, name) in urls {
        let font_resp = host.fetch_with("GET", &url, &[], None)?;
        if !(200..300).contains(&font_resp.status) {
            return Err(format!(
                "Font file {name} returned HTTP {}",
                font_resp.status
            ));
        }
        let bytes = font_resp
            .bytes
            .filter(|b| !b.is_empty())
            .ok_or_else(|| format!("Font file {name} returned an empty body"))?;
        files.push(FontFile { name, bytes });
    }
    // Leave family empty so the host records the verified SFNT name instead of rejecting display aliases.
    Ok(FontPack {
        family: String::new(),
        slug: slug_for(family),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::HostResponse;
    use std::collections::{HashMap, HashSet};

    type FetchCall = (String, String, Vec<(String, String)>, Option<Val>);

    #[derive(Default)]
    struct FakeHost {
        settings: HashMap<String, Val>,
        cached: HashSet<String>,
        applied: Vec<FontUpdate>,
        fetch_answers: HashMap<String, HostResponse>,
        fetch_calls: Vec<FetchCall>,
        notes: Vec<(String, String)>,
        logs: Vec<String>,
    }

    impl FakeHost {
        fn with_setting(mut self, key: &str, val: Val) -> Self {
            self.settings.insert(key.into(), val);
            self
        }

        fn with_cached(mut self, slug: &str) -> Self {
            self.cached.insert(slug.into());
            self
        }

        fn with_fetch_text(mut self, method: &str, url: &str, status: u16, text: &str) -> Self {
            let mut resp = HostResponse::new(status);
            resp.text = Some(text.into());
            self.fetch_answers.insert(format!("{method} {url}"), resp);
            self
        }

        fn with_fetch_bytes(
            mut self,
            method: &str,
            url: &str,
            status: u16,
            bytes: Vec<u8>,
        ) -> Self {
            let mut resp = HostResponse::new(status);
            resp.bytes = Some(bytes);
            self.fetch_answers.insert(format!("{method} {url}"), resp);
            self
        }
    }

    impl Host for FakeHost {
        fn setting(&self, key: &str) -> Option<Val> {
            self.settings.get(key).cloned()
        }
        fn kv_get(&self, _: &str) -> Option<Val> {
            None
        }
        fn kv_set(&mut self, _: &str, _: Val) {}
        fn self_id(&self) -> Option<u64> {
            Some(42)
        }
        fn notify(&mut self, title: &str, body: &str) {
            self.notes.push((title.into(), body.into()));
        }
        fn log(&mut self, message: &str) {
            self.logs.push(message.into());
        }
        fn emit_send(&mut self, _: i64, _: Val) {}
        fn guild_emojis(&self, _: u64) -> Vec<u64> {
            Vec::new()
        }
        fn channel_guild(&self, _: u64) -> Option<u64> {
            None
        }
        fn fetch_with(
            &mut self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&Val>,
        ) -> Result<HostResponse, String> {
            let hdrs = headers
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            self.fetch_calls
                .push((method.into(), url.into(), hdrs, body.cloned()));
            Ok(self
                .fetch_answers
                .get(&format!("{method} {url}"))
                .cloned()
                .unwrap_or_else(|| HostResponse::new(404)))
        }
        fn font_cache_has(&self, slug: &str) -> bool {
            self.cached.contains(slug)
        }
        fn apply_fonts(&mut self, update: FontUpdate) -> Result<(), String> {
            self.applied.push(update);
            Ok(())
        }
    }

    fn fire_ready(plugin: &FontLoader, host: &mut dyn Host) {
        let mut payload = Val::from_json(serde_json::json!({"op": 0, "t": "READY", "d": {}}));
        let mut extra = Vec::new();
        assert_eq!(
            plugin.on_event(
                host,
                Event::Dispatch {
                    name: "READY",
                    payload: &mut payload,
                    extra: &mut extra,
                },
            ),
            Verdict::Pass
        );
    }

    fn is_valid_slug(slug: &str) -> bool {
        let b = slug.as_bytes();
        !b.is_empty()
            && b.len() <= 96
            && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
            && b[1..]
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
    }

    #[test]
    fn parse_search_response_handles_equicord_shape_and_malformed_json() {
        let mut entries = Vec::new();
        entries.push(serde_json::json!(["bad-entry"]));
        entries.push(serde_json::json!(["x", [123, "bad"]]));
        for i in 0..15 {
            entries.push(serde_json::json!([
                format!("id-{i}"),
                [
                    format!("Font {i}"),
                    format!("Display {i}"),
                    ["Author A", 99, "  Author B  "],
                    2,
                    null,
                    null,
                    []
                ]
            ]));
        }
        let valid = Val::from_json(serde_json::json!([null, entries]));
        let parsed = parse_search_response(&valid);
        assert_eq!(parsed.len(), MAX_RESULTS);
        assert_eq!(
            parsed[0],
            FontResult {
                family: "Font 0".into(),
                display_name: "Display 0".into(),
                authors: vec!["Author A".into(), "Author B".into()],
                category: Some(2),
            }
        );

        let fallback_name = Val::from_json(serde_json::json!([null, [["id", ["Inter"]]]]));
        assert_eq!(
            parse_search_response(&fallback_name),
            vec![FontResult {
                family: "Inter".into(),
                display_name: "Inter".into(),
                authors: Vec::new(),
                category: None,
            }]
        );

        for malformed in [
            Val::Null,
            Val::from_json(serde_json::json!({})),
            Val::from_json(serde_json::json!([])),
            Val::from_json(serde_json::json!([null, "nope"])),
            Val::from_json(serde_json::json!([null, [null, 42, ["x", {}]]])),
        ] {
            assert!(parse_search_response(&malformed).is_empty());
        }
    }

    #[test]
    fn parse_css2_extracts_unique_gstatic_ttf_and_otf_urls() {
        let multi = r#"
/* latin */
@font-face {
  font-family: 'Inter';
  font-weight: 400;
  src: url(https://fonts.gstatic.com/s/inter/v18/regular.ttf) format('truetype');
}
@font-face {
  font-family: 'Inter';
  font-weight: 700;
  src: url("https://fonts.gstatic.com/s/inter/v18/bold.ttf?v=2") format('truetype');
}
@font-face {
  font-family: 'Inter';
  font-weight: 500;
  src: url('https://fonts.gstatic.com/s/inter/v18/medium.OTF') format('opentype');
}
@font-face {
  font-family: 'Inter';
  font-weight: 600;
  src: url(https://fonts.gstatic.com/other/regular.ttf) format('truetype');
}
"#;
        let parsed = parse_css2_font_urls(multi).unwrap();
        assert_eq!(parsed.len(), 4);
        assert_eq!(
            parsed[0],
            (
                "https://fonts.gstatic.com/s/inter/v18/regular.ttf".into(),
                "regular.ttf".into()
            )
        );
        assert_eq!(
            parsed[1],
            (
                "https://fonts.gstatic.com/s/inter/v18/bold.ttf?v=2".into(),
                "bold.ttf".into()
            )
        );
        assert_eq!(
            parsed[2],
            (
                "https://fonts.gstatic.com/s/inter/v18/medium.OTF".into(),
                "medium.otf".into()
            )
        );
        assert_eq!(parsed[3].1, "regular-2.ttf");

        let mut variable = String::new();
        for weight in [300, 400, 500, 600, 700] {
            variable.push_str(&format!(
                "@font-face {{ font-weight: {weight}; src: url(https://fonts.gstatic.com/s/inter/v18/Inter%5Bopsz%2Cwght%5D.ttf) format('truetype'); }}\n"
            ));
        }
        let deduped = parse_css2_font_urls(&variable).unwrap();
        assert_eq!(deduped.len(), 1);
        assert_eq!(
            deduped[0].0,
            "https://fonts.gstatic.com/s/inter/v18/Inter%5Bopsz%2Cwght%5D.ttf"
        );
        assert!(deduped[0].1.ends_with(".ttf"));
        assert!(
            deduped[0]
                .1
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        );
    }

    #[test]
    fn parse_css2_rejects_woff2_only_http_and_foreign_hosts() {
        let woff2_only = r#"
@font-face {
  src: url(https://fonts.gstatic.com/s/inter/v18/regular.woff2) format('woff2');
}
"#;
        assert_eq!(parse_css2_font_urls(woff2_only), Err(Css2Error::OnlyWoff2));

        let rejected_sources = r#"
@font-face { src: url(http://fonts.gstatic.com/s/inter/v18/http.ttf); }
@font-face { src: url(https://evil.example/s/inter/v18/foreign.ttf); }
@font-face { src: url(https://fonts.gstatic.com.evil.example/s/inter/v18/spoof.ttf); }
@font-face { src: url(https://fonts.gstatic.com/s/inter/v18/file.woff); }
"#;
        assert_eq!(
            parse_css2_font_urls(rejected_sources),
            Err(Css2Error::Empty)
        );
        assert_eq!(parse_css2_font_urls(""), Err(Css2Error::Empty));
    }

    #[test]
    fn effective_roles_follows_mono_precedence_over_apply_on_code_blocks() {
        assert_eq!(
            effective_roles("Inter", "", false),
            (Some("Inter".into()), None)
        );
        assert_eq!(
            effective_roles("Inter", "", true),
            (Some("Inter".into()), Some("Inter".into()))
        );
        assert_eq!(
            effective_roles("Inter", "JetBrains Mono", false),
            (Some("Inter".into()), Some("JetBrains Mono".into()))
        );
        assert_eq!(
            effective_roles("  Inter  ", "  JetBrains Mono  ", true),
            (Some("Inter".into()), Some("JetBrains Mono".into()))
        );
        assert_eq!(
            effective_roles("", "Fira Code", false),
            (None, Some("Fira Code".into()))
        );
        assert_eq!(effective_roles("   ", "", true), (None, None));
    }

    #[test]
    fn slug_for_normalizes_spaces_symbols_and_length() {
        assert_eq!(slug_for("Inter"), "inter-reg-v1");
        assert_eq!(slug_for("  Open   Sans!  "), "open-sans-reg-v1");
        assert_eq!(slug_for("IBM--Plex & Mono"), "ibm-plex-mono-reg-v1");
        assert_eq!(slug_for("---Roboto---"), "roboto-reg-v1");

        let long = slug_for(&"Very Long Font Family Name ".repeat(8));
        assert!(is_valid_slug(&long), "invalid long slug: {long}");
        assert!(long.ends_with("-reg-v1"));
        assert!(long.len() <= 96);

        let cjk_a = slug_for("日本語");
        let cjk_b = slug_for("한국어");
        assert!(is_valid_slug(&cjk_a), "invalid fallback slug: {cjk_a}");
        assert!(cjk_a.ends_with("-reg-v1"));
        assert_eq!(cjk_a, slug_for("日本語"));
        assert_ne!(cjk_a, cjk_b);
    }

    #[test]
    fn ready_with_cache_hit_applies_cached_with_zero_fetches() {
        let plugin = FontLoader::new();
        assert!(plugin.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(plugin.wants_gateway());

        let slug = slug_for("Inter");
        let mut host = FakeHost::default()
            .with_setting("selectedFont", Val::Str("Inter".into()))
            .with_setting("applyOnCodeBlocks", Val::Bool(true))
            .with_cached(&slug);

        fire_ready(&plugin, &mut host);

        assert!(host.fetch_calls.is_empty());
        assert!(host.notes.is_empty());
        assert_eq!(host.applied.len(), 1);
        let expected = FontPack {
            family: String::new(),
            slug,
            files: Vec::new(),
        };
        assert_eq!(host.applied[0].main, Some(expected.clone()));
        assert_eq!(host.applied[0].mono, Some(expected));

        // Repeated READY with unchanged settings skips duplicate apply.
        fire_ready(&plugin, &mut host);
        assert_eq!(host.applied.len(), 1);
    }

    #[test]
    fn ready_with_cache_miss_notifies_once_without_fetching() {
        let plugin = FontLoader::new();
        let mut host = FakeHost::default()
            .with_setting("selectedFont", Val::Str("Inter".into()))
            .with_setting("monoFont", Val::Str("JetBrains Mono".into()))
            .with_cached(&slug_for("Inter"));

        fire_ready(&plugin, &mut host);
        fire_ready(&plugin, &mut host);

        assert!(host.fetch_calls.is_empty());
        assert!(host.applied.is_empty());
        assert_eq!(host.notes.len(), 1);
        assert!(host.notes[0].1.contains("JetBrains Mono"));
        assert!(!host.notes[0].1.contains("Inter"));
    }

    #[test]
    fn download_family_retries_400_leaves_family_empty_and_caps_at_16() {
        let primary = "https://fonts.googleapis.com/css2?family=Open%20Sans:wght@300;400;500;600;700&display=swap";
        let fallback = "https://fonts.googleapis.com/css2?family=Open%20Sans&display=swap";
        let mut css = String::new();
        let mut host = FakeHost::default().with_fetch_text("GET", primary, 400, "");
        for i in 0..18 {
            let url = format!("https://fonts.gstatic.com/s/opensans/v1/w{i}.ttf");
            css.push_str(&format!("@font-face {{ src: url({url}); }}\n"));
            host = host.with_fetch_bytes("GET", &url, 200, vec![0, 1, 0, 0, i as u8]);
        }
        host = host.with_fetch_text("GET", fallback, 200, &css);

        let pack = download_family(&mut host, "Open Sans").unwrap();
        assert_eq!(pack.family, "");
        assert_eq!(pack.slug, "open-sans-reg-v1");
        assert_eq!(pack.files.len(), 16);
        assert_eq!(host.fetch_calls[0].1, primary);
        assert_eq!(
            host.fetch_calls[0].2,
            vec![("user-agent".into(), "PhoeCord-FontLoader/1".into())]
        );
        assert_eq!(host.fetch_calls[1].1, fallback);
        assert_eq!(host.fetch_calls.len(), 18);
    }

    #[test]
    fn search_fonts_matches_equicord_rpc_and_parses_text_json() {
        let rpc_body = serde_json::json!([
            null,
            [["roboto", ["Roboto", "Roboto", ["Christian Robertson"], 1]]]
        ])
        .to_string();
        let mut host = FakeHost::default().with_fetch_text("POST", SEARCH_URL, 200, &rpc_body);
        let results = search_fonts(&mut host, "  Roboto  ").unwrap();
        assert_eq!(
            results,
            vec![FontResult {
                family: "Roboto".into(),
                display_name: "Roboto".into(),
                authors: vec!["Christian Robertson".into()],
                category: Some(1),
            }]
        );
        assert_eq!(host.fetch_calls.len(), 1);
        assert_eq!(
            host.fetch_calls[0].2,
            vec![
                ("content-type".into(), "application/json+protobuf".into()),
                ("x-user-agent".into(), "grpc-web-javascript/0.1".into()),
            ]
        );
        assert_eq!(
            host.fetch_calls[0].3,
            Some(Val::from_json(serde_json::json!([
                ["Roboto", null, null, null, null, null, 1],
                [5],
                null,
                16
            ])))
        );
    }
}
