//! A signed, data-only overlay. No remote URLs, commands, or model settings are
//! accepted by the fetcher. The notes, templates and prompts travel together.
use crate::summary::templates::Template;
use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use reqwest::header::{HeaderValue, ETAG, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    io::{Read, Write},
    path::Path,
    sync::RwLock,
    time::Duration,
};
use tauri::{AppHandle, Manager};

const URL: &str =
    "https://raw.githubusercontent.com/sergerprojects/graphite/graphite-content/content-v1.json";
const LIMIT: usize = 512 * 1024;
const FILE: &str = "content-v1.json";
const INVALID: &str = "Content verification failed.";
const OFFLINE: &str = "Could not check for new content.";
const STORAGE: &str = "Could not save new content.";
static CURRENT: RwLock<Option<Content>> = RwLock::new(None);
static FETCH: tokio::sync::Mutex<Option<HeaderValue>> = tokio::sync::Mutex::const_new(None);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Content {
    schema: String,
    revision: u64,
    recipes: Vec<Recipe>,
    prompts: Vec<Prompt>,
    #[serde(default)]
    note_templates: Vec<Note>,
    #[serde(skip_serializing)]
    templates: BTreeMap<String, Template>,
    release_notes: Vec<Release>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    id: String,
    name: String,
    prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prompt {
    id: String,
    label: String,
    question: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    key: String,
    label: String,
    body: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    date: String,
    items: Vec<String>,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
}
fn unique<'a>(ids: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = HashSet::new();
    ids.into_iter()
        .all(|id| seen.insert(id) && seen.len() <= 100)
}

impl Content {
    fn valid(&self) -> bool {
        self.schema == "graphite-content-v1"
            && (1..=9_007_199_254_740_991).contains(&self.revision)
            && unique(self.recipes.iter().map(|v| v.id.as_str()))
            && unique(self.prompts.iter().map(|v| v.id.as_str()))
            && unique(self.note_templates.iter().map(|v| v.key.as_str()))
            && unique(self.release_notes.iter().map(|v| v.version.as_str()))
            && self.recipes.iter().all(|v| {
                valid_id(&v.id)
                    && text(&v.name, 80)
                    && matches!(v.output.as_deref(), None | Some("email"))
                    && text(&v.prompt, if v.output.is_some() { 1760 } else { 2000 })
                    && v.prompt.encode_utf16().count() <= 1500
            })
            && self
                .prompts
                .iter()
                .all(|v| valid_id(&v.id) && text(&v.label, 96) && text(&v.question, 2000))
            && self.note_templates.iter().all(|v| {
                valid_id(&v.key)
                    && text(&v.label, 96)
                    && text(&v.body, 8192)
                    && !v.body.contains(['<', '>'])
                    && !["](", "![", "]:", "://"].iter().any(|s| v.body.contains(s))
            })
            && self.templates.len() <= 100
            && self.templates.iter().all(|(id, t)| {
                valid_id(id)
                    && t.validate().is_ok()
                    && text(&t.name, 128)
                    && text(&t.description, 2048)
                    && t.sections.len() <= 40
                    && t.sections
                        .iter()
                        .all(|s| text(&s.title, 256) && text(&s.instruction, 8192))
            })
            && self.release_notes.iter().all(|v| {
                v.version.split('.').count() == 3
                    && v.version.split('.').all(|part| part.parse::<u32>().is_ok())
                    && chrono::NaiveDate::parse_from_str(&v.date, "%Y-%m-%d").is_ok()
                    && !v.items.is_empty()
                    && v.items.len() <= 40
                    && v.items.iter().all(|s| text(s, 2048))
            })
    }
}

fn public_key() -> Result<String, &'static str> {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).map_err(|_| INVALID)?;
    decode(
        config["plugins"]["updater"]["pubkey"]
            .as_str()
            .ok_or(INVALID)?,
    )
}
fn decode(encoded: &str) -> Result<String, &'static str> {
    String::from_utf8(STANDARD.decode(encoded.trim()).map_err(|_| INVALID)?).map_err(|_| INVALID)
}
fn verify(raw: &[u8], key: &str) -> Result<Content, &'static str> {
    if raw.len() > LIMIT {
        return Err(INVALID);
    }
    let envelope: Envelope = serde_json::from_slice(raw).map_err(|_| INVALID)?;
    let sig = Signature::decode(&decode(&envelope.signature)?).map_err(|_| INVALID)?;
    let payload = STANDARD.decode(envelope.payload).map_err(|_| INVALID)?;
    PublicKey::decode(key)
        .map_err(|_| INVALID)?
        .verify(&payload, &sig, false)
        .map_err(|_| INVALID)?;
    let value: Content = serde_json::from_slice(&payload).map_err(|_| INVALID)?;
    if !value.valid() {
        return Err(INVALID);
    }
    Ok(value)
}

fn read_cache(dir: &Path, key: &str) -> Option<Content> {
    let mut bytes = Vec::new();
    std::fs::File::open(dir.join(FILE))
        .ok()?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    verify(&bytes, key).ok()
}

pub fn restore(app: &AppHandle) {
    if let (Ok(dir), Ok(key), Ok(mut guard)) =
        (app.path().app_data_dir(), public_key(), CURRENT.write())
    {
        *guard = read_cache(&dir, &key);
    }
}

pub fn template(id: &str) -> Option<Template> {
    CURRENT.read().ok()?.as_ref()?.templates.get(id).cloned()
}
pub fn template_ids() -> Vec<String> {
    CURRENT
        .read()
        .ok()
        .and_then(|c| c.as_ref().map(|v| v.templates.keys().cloned().collect()))
        .unwrap_or_default()
}

#[tauri::command]
pub fn cached_live_content() -> Option<Content> {
    CURRENT.read().ok()?.clone()
}

fn install(
    dir: &Path,
    raw: &[u8],
    key: &str,
    state: &RwLock<Option<Content>>,
) -> Result<Content, &'static str> {
    let next = verify(raw, key)?;
    if let Some(previous) = state.read().map_err(|_| STORAGE)?.as_ref() {
        if next.revision < previous.revision {
            return Err("Stale content revision.");
        }
        if next.revision == previous.revision {
            return Ok(previous.clone());
        }
    }
    std::fs::create_dir_all(dir).map_err(|_| STORAGE)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| STORAGE)?;
    temp.write_all(raw).map_err(|_| STORAGE)?;
    temp.as_file().sync_all().map_err(|_| STORAGE)?;
    temp.persist(dir.join(FILE)).map_err(|_| STORAGE)?;
    *state.write().map_err(|_| STORAGE)? = Some(next.clone());
    Ok(next)
}

async fn download(
    url: &str,
    tag: Option<&HeaderValue>,
) -> Result<Option<(Vec<u8>, Option<HeaderValue>)>, &'static str> {
    let mut request = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| OFFLINE)?
        .get(url);
    if let Some(value) = tag {
        request = request.header(IF_NONE_MATCH, value.clone());
    }
    let mut response = request.send().await.map_err(|_| OFFLINE)?;
    if tag.is_some() && response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    let etag = response.headers().get(ETAG).cloned();
    if response.status() != reqwest::StatusCode::OK {
        return Err(OFFLINE);
    }
    if response.content_length().is_some_and(|n| n > LIMIT as u64) {
        return Err(INVALID);
    }
    let mut raw = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| OFFLINE)? {
        if chunk.len() > LIMIT - raw.len() {
            return Err(INVALID);
        }
        raw.extend_from_slice(&chunk);
    }
    Ok(Some((raw, etag)))
}

#[tauri::command]
pub async fn refresh_live_content(app: AppHandle) -> Result<Content, &'static str> {
    let mut tag = FETCH.lock().await;
    let Some((raw, next_tag)) = download(URL, tag.as_ref()).await? else {
        return cached_live_content().ok_or(OFFLINE);
    };
    let dir = app.path().app_data_dir().map_err(|_| STORAGE)?;
    let content =
        tokio::task::spawn_blocking(move || install(&dir, &raw, &public_key()?, &CURRENT))
            .await
            .map_err(|_| STORAGE)??;
    // Cache validators only after this exact reply has been authenticated and saved.
    *tag = next_tag;
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    const V1: &[u8] = include_bytes!("../tests/content/v1.json");
    const V2: &[u8] = include_bytes!("../tests/content/v2.json");
    fn test_key() -> String {
        decode(include_str!("../tests/content/test.pub")).unwrap()
    }

    #[test]
    fn accepts_only_signed_forward_revisions_and_restores_offline() {
        let dir = tempfile::tempdir().unwrap();
        let state = RwLock::new(None);
        let key = test_key();
        assert!(verify(V1, &public_key().unwrap()).is_err());
        assert!(read_cache(dir.path(), &key).is_none());
        let first = install(dir.path(), V1, &key, &state).unwrap();
        assert_eq!(first.recipes[0].id, "handoff");
        assert_eq!(first.prompts[0].id, "missed");
        assert_eq!(first.note_templates[0].body, "## Handoff\n- [ ] ");
        assert_eq!(first.templates["handoff"].sections[0].title, "Actions");
        assert_eq!(first.release_notes[0].version, "0.9.58");
        assert_eq!(install(dir.path(), V2, &key, &state).unwrap().revision, 2);
        assert!(install(dir.path(), V1, &key, &state).is_err());
        let mut tampered: serde_json::Value = serde_json::from_slice(V2).unwrap();
        tampered["signature"] =
            serde_json::from_slice::<serde_json::Value>(V1).unwrap()["signature"].clone();
        assert!(install(
            dir.path(),
            &serde_json::to_vec(&tampered).unwrap(),
            &key,
            &state
        )
        .is_err());
        assert_eq!(read_cache(dir.path(), &key).unwrap().revision, 2);
        std::fs::write(dir.path().join(FILE), b"truncated").unwrap();
        assert!(read_cache(dir.path(), &key).is_none());
        assert_eq!(state.read().unwrap().as_ref().unwrap().revision, 2);
    }

    #[test]
    fn rejects_invalid_and_unsafe_sections_before_activation() {
        let good = verify(V1, &test_key()).unwrap();
        let mut bad = good.clone();
        bad.prompts.push(bad.prompts[0].clone());
        assert!(!bad.valid());
        let mut bad = good.clone();
        bad.note_templates[0].body = "![x](https://example.com)".into();
        assert!(!bad.valid());
        let mut bad = good.clone();
        bad.templates.get_mut("handoff").unwrap().sections.clear();
        assert!(!bad.valid());
        let mut bad = good;
        bad.revision = 0;
        assert!(!bad.valid());
    }

    #[tokio::test]
    async fn local_http_exercises_transport_signature_and_cache() {
        use std::net::TcpListener;
        for (header, body, valid) in [
            ("200 OK".to_owned(), V1, true),
            (
                "302 Found\r\nLocation: https://example.invalid/".to_owned(),
                V1,
                false,
            ),
            ("200 OK".to_owned(), &b"corrupt"[..], false),
            ("200 OK".to_owned(), &vec![0; LIMIT + 1][..], false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/content-v1.json", listener.local_addr().unwrap());
            let data = body.to_owned();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).unwrap();
                assert!(buf[..n].starts_with(b"GET /content-v1.json "));
                write!(
                    socket,
                    "HTTP/1.1 {header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                )
                .unwrap();
                let _ = socket.write_all(&data);
            });
            let dir = tempfile::tempdir().unwrap();
            let result = download(&url, None).await.and_then(|reply| {
                install(
                    dir.path(),
                    &reply.ok_or(INVALID)?.0,
                    &test_key(),
                    &RwLock::new(None),
                )
            });
            assert_eq!(result.is_ok(), valid);
            assert_eq!(dir.path().join(FILE).exists(), valid);
            server.join().unwrap();
        }
    }

    #[test]
    #[ignore = "offline preflight for a maintainer-signed file"]
    fn validate_release_content() {
        let file = std::env::var("GRAPHITE_CONTENT_PATH").unwrap();
        let doc = verify(&std::fs::read(file).unwrap(), &public_key().unwrap())
            .expect("invalid signed content");
        println!("Verified revision {}", doc.revision);
    }
}
