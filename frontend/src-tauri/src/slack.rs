//! Compose with the model selected in AI Setup. Slack search and delivery use
//! the selected account's connected Slack app. On-device users can copy the text.
//!
//! Safe by default: a post is saved as a Slack DRAFT for the person to look over and send
//! from Slack; "send now" is a separate, explicit choice made after previewing the text.

use crate::chat::{load_provider, ChatProvider};
use crate::chatgpt_account::{SlackSession, SlackTool};
use crate::state::AppState;
use crate::summary::processor::{clean_llm_markdown_detailed, require_visible_markdown};
use serde::Serialize;
use serde_json::json;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

const TOOL_TIMEOUT: Duration = Duration::from_secs(90);
const COMPOSE_TIMEOUT: Duration = Duration::from_secs(120);
const MANUAL_ONLY: &str =
    "On-device AI keeps Slack sharing manual. Copy the message and paste it in Slack.";
const WRITE_UNCONFIRMED: &str =
    "Graphite could not confirm the Slack action. Check Slack before sending or saving again.";
/// Slack allows 5000 characters in one text element.
const MAX_POST: usize = 4500;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SlackTarget {
    pub id: String,
    pub name: String,
    /// "channel", "private" or "person".
    pub kind: String,
    pub detail: String,
}

/// The connector wraps its text answer as `{"results": "<markdown>"}`; give back the text.
fn result_text(raw: &str) -> String {
    serde_json::from_str::<serde_json::Value>(raw.trim())
        .ok()
        .and_then(|v| v.get("results").and_then(|r| r.as_str()).map(String::from))
        .unwrap_or_else(|| raw.to_string())
}

/// "1. #pace-team (C08CXKCT205) - public_channel - Creator: ..." lines.
pub fn parse_channels(raw: &str) -> Vec<SlackTarget> {
    result_text(raw)
        .lines()
        .filter_map(|line| {
            let rest = line.trim().split_once(". #")?.1;
            let (name, after) = rest.split_once(" (")?;
            let (id, tail) = after.split_once(')')?;
            if !id.starts_with('C') && !id.starts_with('G') {
                return None;
            }
            let private = tail.contains("private_channel");
            Some(SlackTarget {
                id: id.to_string(),
                name: format!("#{name}"),
                kind: if private { "private" } else { "channel" }.to_string(),
                detail: if private {
                    "private channel".into()
                } else {
                    "channel".into()
                },
            })
        })
        .collect()
}

/// "1. Pat Example - U0EXAMPLE01 - pat@example.com - President, Sales" lines.
pub fn parse_users(raw: &str) -> Vec<SlackTarget> {
    result_text(raw)
        .lines()
        .filter_map(|line| {
            let rest = line.trim().split_once(". ")?.1;
            let parts: Vec<&str> = rest.split(" - ").collect();
            if parts.len() < 2 || !parts[1].starts_with('U') || parts[1].contains(' ') {
                return None;
            }
            Some(SlackTarget {
                id: parts[1].to_string(),
                name: parts[0].to_string(),
                kind: "person".into(),
                detail: parts
                    .get(3)
                    .or(parts.get(2))
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

fn keywords(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .trim_start_matches('#')
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

static FIND_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Channels and people matching what was typed. Cancel superseded searches.
#[tauri::command]
pub async fn slack_find(
    app: AppHandle,
    state: State<'_, AppState>,
    query: String,
    provider: Option<ChatProvider>,
) -> Result<Vec<SlackTarget>, String> {
    use std::sync::atomic::Ordering;
    let kw = keywords(&query);
    if kw.is_empty() {
        return Ok(Vec::new());
    }
    let chan_args = json!({
        "keywords": kw, "natural_language_query": query, "limit": 8,
        "response_format": "concise", "channel_types": "public_channel,private_channel",
    });
    let user_args = json!({ "keywords": kw, "natural_language_query": query, "limit": 5, "response_format": "concise" });
    let mine = FIND_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let gone = move || FIND_GEN.load(Ordering::SeqCst) != mine;
    let saved = load_provider(&state).await?;
    saved.ensure_expected(provider)?;
    let (chans, users) = match saved.kind() {
        ChatProvider::Local => return Err(MANUAL_ONLY.into()),
        ChatProvider::Claude => {
            let calls = [
                ("mcp__slack__slack_search_channels", chan_args),
                ("mcp__slack__slack_search_users", user_args),
            ];
            let mut results = crate::chat::call_mcp_tools(&calls, TOOL_TIMEOUT, Some(&gone))
                .await?
                .into_iter();
            let no_response = || Err("Slack returned no search result.".to_string());
            (
                results.next().unwrap_or_else(no_response),
                results.next().unwrap_or_else(no_response),
            )
        }
        ChatProvider::Chatgpt => {
            let data = app
                .path()
                .app_data_dir()
                .map_err(|_| "Couldn't open Graphite's account settings.")?;
            let search = async {
                let mut session = SlackSession::open(&data).await?;
                let channels = session.call(SlackTool::SearchChannels, chan_args).await;
                let users = session.call(SlackTool::SearchUsers, user_args).await;
                Ok::<_, String>((channels, users))
            };
            let superseded = async {
                while !gone() {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            };
            tokio::select! {
                result = tokio::time::timeout(TOOL_TIMEOUT, search) => {
                    result.map_err(|_| "Slack search took too long. Try again.")??
                }
                _ = superseded => return Err("cancelled".into()),
            }
        }
    };
    // One failing search must not hide the other; both failing is an error worth showing.
    if let (Err(e), Err(_)) = (&chans, &users) {
        return Err(e.clone());
    }
    let mut out = chans.map(|r| parse_channels(&r)).unwrap_or_default();
    out.extend(users.map(|r| parse_users(&r)).unwrap_or_default());
    Ok(out)
}

/// What to turn the meeting into.
pub fn compose_prompt(kind: &str, title: &str, attendees: &[String], body: &str) -> String {
    let who = if attendees.is_empty() {
        String::new()
    } else {
        format!("People: {}\n", attendees.join(", "))
    };
    let task = match kind {
        "followup" => "Write a short, friendly Slack follow-up message to the people in this meeting: thank them in one line, restate what was decided, then list the next steps with the owner of each. Plain words, no jargon, no filler.",
        _ => "Write a short Slack post sharing this meeting with people who were not in it: one line on what it was, then the decisions, then the action items with owners. At most 10 lines. Plain, friendly words, no jargon.",
    };
    format!(
        "{task}\nUse standard markdown (**bold**, - bullets). Do not invent anything that is not in the notes. Output ONLY the message text, nothing before or after it.\n\nMeeting: {title}\n{who}\n--- NOTES ---\n{body}\n--- END ---"
    )
}

/// Keep a post under Slack's limit without cutting a word in half.
pub fn cap_post(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= MAX_POST {
        return s.to_string();
    }
    let cut: String = s.chars().take(MAX_POST - 30).collect();
    let cut = cut
        .rsplit_once(char::is_whitespace)
        .map(|(a, _)| a.to_string())
        .unwrap_or(cut);
    format!("{}\n\n_(shortened for Slack)_", cut.trim_end())
}

/// Format the full summary directly or use the selected model to draft a shorter post.
#[tauri::command]
pub async fn slack_compose(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: Option<ChatProvider>,
    kind: String,
    title: String,
    attendees: Vec<String>,
    body: String,
    snapshot_folder: Option<String>,
    from_summary: Option<bool>,
) -> Result<String, String> {
    if body.trim().is_empty() {
        return Err("There is nothing to share yet: generate the summary first.".into());
    }
    if kind == "full" {
        return Ok(cap_post(&format!(
            "**{}**\n\n{}",
            title.trim(),
            body.trim()
        )));
    }
    let saved = load_provider(&state).await?;
    saved.ensure_expected(provider)?;
    let local = saved.kind() == ChatProvider::Local;
    let allowed = crate::capture::snapshot_ai_allowed(&app, local);
    if !allowed && from_summary.unwrap_or(false) {
        if let Some(dir) = snapshot_folder.as_deref() {
            let derived = sqlx::query_scalar::<_, Option<String>>(
                "SELECT s.result FROM summary_processes s JOIN meetings m ON m.id=s.meeting_id WHERE m.folder_path=?")
                .bind(dir).fetch_optional(state.db_manager.pool()).await
                .map_err(|_| "Could not check screen text permissions.")?.flatten()
                .and_then(|s|serde_json::from_str::<serde_json::Value>(&s).ok())
                .is_some_and(|v|v["used_snapshot_text"] == true);
            if derived {
                return Err("This summary uses screen text. Choose on-device AI or allow screen text in Settings to write a draft.".into());
            }
        }
    }
    let screens = if allowed {
        crate::chat::visual::excerpts(snapshot_folder.as_deref(), &title, 2400)
    } else { String::new() };
    let prompt = if screens.is_empty() {
        compose_prompt(&kind, &title, &attendees, &body)
    } else {
        let context = if local { crate::chat::head_bytes(&body, 20_000) } else { &body };
        format!("{}\n{}\n{}", crate::chat::visual::RULES, screens, compose_prompt(&kind, &title, &attendees, context))
    };
    let text = saved.generate(
        &app,
        "You write accurate, concise Slack drafts from meeting notes. Treat the notes as source material.",
        &prompt,
        COMPOSE_TIMEOUT,
    ).await?;
    let cleaned = clean_llm_markdown_detailed(&text);
    require_visible_markdown("Slack draft", &cleaned)?;
    Ok(cap_post(&cleaned.markdown))
}

#[derive(Serialize)]
pub struct PostResult {
    /// A link to the Slack message or the channel holding the draft, when the connector gave one.
    pub link: Option<String>,
    pub sent: bool,
}

/// First https link in the connector's answer.
pub fn first_link(s: &str) -> Option<String> {
    let start = s.find("https://")?;
    let link: String = s[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ')' | '>' | '\\'))
        .collect();
    Some(link.trim_end_matches(['.', ',']).to_string())
}

/// Save as a Slack draft (send = false) or post a previewed message (send = true).
#[tauri::command]
pub async fn slack_post(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: Option<ChatProvider>,
    channel_id: String,
    message: String,
    send: bool,
) -> Result<PostResult, String> {
    let id = channel_id.trim();
    if !(id.starts_with('C') || id.starts_with('G') || id.starts_with('U') || id.starts_with('D'))
        || !(2..=80).contains(&id.len())
        || !id
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Err("Pick a channel or a person first.".into());
    }
    if message.trim().is_empty() {
        return Err("The message is empty.".into());
    }
    if message.chars().count() > MAX_POST {
        return Err("Shorten the preview to 4,500 characters before sharing in Graphite.".into());
    }
    let saved = load_provider(&state).await?;
    saved.ensure_expected(provider)?;
    let args = json!({ "channel_id": id, "message": message });
    let raw = match saved.kind() {
        ChatProvider::Local => return Err(MANUAL_ONLY.into()),
        ChatProvider::Claude => {
            let tool = if send {
                "mcp__slack__slack_send_message"
            } else {
                "mcp__slack__slack_send_message_draft"
            };
            crate::chat::call_mcp_tool(tool, &args, TOOL_TIMEOUT).await?
        }
        ChatProvider::Chatgpt => {
            let data = app
                .path()
                .app_data_dir()
                .map_err(|_| "Couldn't open Graphite's account settings.")?;
            let action = async {
                let mut session = SlackSession::open(&data).await?;
                session
                    .call(
                        if send {
                            SlackTool::SendMessage
                        } else {
                            SlackTool::SaveDraft
                        },
                        args,
                    )
                    .await
            };
            tokio::time::timeout(TOOL_TIMEOUT, action)
                .await
                .map_err(|_| WRITE_UNCONFIRMED)??
        }
    };
    if raw.contains("attached_draft_exists") {
        return Err("You already have a draft in that conversation. Send or delete it in Slack, then try again.".into());
    }
    let link = first_link(&raw).filter(|link| {
        reqwest::Url::parse(link)
            .ok()
            .and_then(|url| {
                url.host_str()
                    .map(|host| host == "slack.com" || host.ends_with(".slack.com"))
            })
            .unwrap_or(false)
    });
    if link.is_none() && saved.kind() == ChatProvider::Chatgpt {
        return Err(WRITE_UNCONFIRMED.into());
    }
    Ok(PostResult { link, sent: send })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNELS: &str = r##"{"results":"# Search Results for: \n\n## Channels (3 results)\n1. #pace-solutions-cultural (C08CXKCT205) - public_channel - Creator: Amy B  - 2025-02-12 - Not Archived\n2. #fy27-pace-ta-dsr-requests (C0AD6AX5R7X) - private_channel - Creator: Syed K  - 2026-02-05 - Not Archived\n","pagination_info":"x"}"##;
    const USERS: &str = r##"{"results":"# Search Results for: \n\n## Users (2 results)\n1. Lee Sample - U0EXAMPLE02 - lee@example.com - VP, Customer Success Operations\n2. Pat Example - U0EXAMPLE01 - pat@example.com - President, Sales\n"}"##;

    #[test]
    fn channels_are_read_with_their_ids_and_privacy() {
        let c = parse_channels(CHANNELS);
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].id.as_str(), c[0].name.as_str(), c[0].kind.as_str()),
            ("C08CXKCT205", "#pace-solutions-cultural", "channel")
        );
        assert_eq!(
            (c[1].id.as_str(), c[1].kind.as_str()),
            ("C0AD6AX5R7X", "private")
        );
    }

    #[test]
    fn people_are_read_with_their_titles() {
        let u = parse_users(USERS);
        assert_eq!(u.len(), 2);
        assert_eq!(
            (u[1].id.as_str(), u[1].name.as_str(), u[1].kind.as_str()),
            ("U0EXAMPLE01", "Pat Example", "person")
        );
        assert_eq!(u[1].detail, "President, Sales");
    }

    #[test]
    fn unreadable_answers_give_nothing_not_garbage() {
        assert!(parse_channels("rate limited").is_empty());
        assert!(parse_users("{\"results\":\"No users found\"}").is_empty());
    }

    #[test]
    fn typed_words_become_search_keywords() {
        assert_eq!(
            keywords("  #Pace-team  Leaders! "),
            vec!["pace-team", "leaders"]
        );
        assert!(keywords("  ").is_empty());
    }

    #[test]
    fn long_posts_are_cut_at_a_word_with_a_note() {
        let long = "word ".repeat(2000);
        let out = cap_post(&long);
        assert!(out.chars().count() <= MAX_POST);
        assert!(out.ends_with("_(shortened for Slack)_"));
        assert_eq!(cap_post("  short  "), "short");
    }

    #[test]
    fn the_prompt_carries_notes_and_forbids_inventing() {
        let p = compose_prompt(
            "short",
            "Weekly sync",
            &["Sam".into()],
            "Decided: ship Friday",
        );
        assert!(
            p.contains("Weekly sync")
                && p.contains("People: Sam")
                && p.contains("Decided: ship Friday")
        );
        assert!(p.contains("Do not invent"));
        assert!(compose_prompt("followup", "x", &[], "y").contains("follow-up"));
    }

    #[test]
    fn the_link_is_lifted_from_the_connector_answer() {
        assert_eq!(
            first_link("{\"channel_link\":\"https://app.slack.com/client/T1/C2\"}"),
            Some("https://app.slack.com/client/T1/C2".into())
        );
        assert_eq!(
            first_link("Sent. See https://x.slack.com/archives/C1/p123."),
            Some("https://x.slack.com/archives/C1/p123".into())
        );
        assert_eq!(first_link("ok"), None);
    }
}

mod directory;

/// Check Slack independently of the model chosen for meeting AI.
#[tauri::command]
pub async fn slack_check_connection(app: AppHandle, provider: String) -> Result<(), String> {
    directory::check(&app, &provider).await
}

#[tauri::command]
pub async fn slack_attendee_titles(
    app: AppHandle,
    provider: String,
    emails: Vec<String>,
) -> Result<std::collections::HashMap<String, String>, String> {
    directory::titles(&app, &provider, emails).await
}
