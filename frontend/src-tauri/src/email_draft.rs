//! Open a composition window for review. No send action, stored credentials or message logs.

const MAX_BYTES: usize = if cfg!(windows) { 2_000 } else { 8_000 };
const TOO_LONG: &str =
    "This draft is too long to open directly. Copy it and paste it into a new email.";
const INVALID: &str = "Use plain email addresses separated by commas in To, Cc and Bcc.";

fn addresses(csv: &str) -> Result<String, String> {
    if csv.chars().any(char::is_control) {
        return Err(INVALID.into());
    }
    if csv.trim().is_empty() {
        return Ok(String::new());
    }
    let mut result = Vec::new();
    for address in csv.split(',').map(str::trim) {
        let (local, host) = address.split_once('@').ok_or(INVALID)?;
        if address.len() > 254
            || local.is_empty()
            || local.len() > 64
            || local.starts_with('.')
            || local.ends_with('.')
            || local.contains("..")
            || !local
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            || !host.contains('.')
            || host.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(INVALID.into());
        }
        result.push(address.replace('+', "%2B"));
    }
    Ok(result.join(","))
}

// RFC 6068 uses %20 for spaces. Form encoding would turn them into literal plus signs.
fn encode(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            write!(&mut out, "%{b:02X}").unwrap();
        }
    }
    out
}

fn mailto(to: &str, cc: &str, bcc: &str, subject: &str, body: &str) -> Result<String, String> {
    if [to, cc, bcc, subject, body]
        .iter()
        .any(|s| s.len() > MAX_BYTES)
    {
        return Err(TOO_LONG.into());
    }
    if subject
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("Keep the email subject on one line.".into());
    }
    if body
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(
            "Remove unsupported control characters or copy the text into a new email.".into(),
        );
    }
    let mut url = format!("mailto:{}", addresses(to)?);
    let body = body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n");
    let mut separator = '?';
    for (key, value) in [
        ("cc", addresses(cc)?),
        ("bcc", addresses(bcc)?),
        ("subject", encode(subject)),
        ("body", encode(&body)),
    ] {
        if !value.is_empty() {
            url.push(separator);
            url.push_str(key);
            url.push('=');
            url.push_str(&value);
            separator = '&';
        }
    }
    if url.len() > MAX_BYTES {
        return Err(TOO_LONG.into());
    }
    Ok(url)
}

#[cfg(not(windows))]
fn launch(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn launch(url: &str) -> bool {
    // Avoid cmd /C start, which interprets query separators as shell syntax.
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let null = std::ptr::null();
    // SAFETY: wide is NUL-terminated and lives through this synchronous call.
    unsafe { ShellExecuteW(0, null, wide.as_ptr(), null, null, 1) > 32 }
}

#[tauri::command]
pub async fn open_email_draft(
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    body: String,
) -> Result<(), String> {
    let url = mailto(&to, &cc, &bcc, &subject, &body)?;
    if tauri::async_runtime::spawn_blocking(move || launch(&url))
        .await
        .unwrap_or(false)
    {
        Ok(())
    } else {
        Err("Couldn’t open your default mail app. Copy the draft into a new email or set a default mail app.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_fields_and_preserves_unicode_and_lines() {
        assert_eq!(mailto("a+demo@example.com, b@example.com", "c@example.org","d@example.net",
            "Café & next?", "Hi\n\nA + B\r\n&bcc=x#%").unwrap(),
            "mailto:a%2Bdemo@example.com,b@example.com?cc=c@example.org&bcc=d@example.net&subject=Caf%C3%A9%20%26%20next%3F&body=Hi%0D%0A%0D%0AA%20%2B%20B%0D%0A%26bcc%3Dx%23%25");
        assert_eq!(
            mailto("", "", "", "", "Draft").unwrap(),
            "mailto:?body=Draft"
        );
    }

    #[test]
    fn rejects_header_injection_and_non_addresses() {
        for bad in [
            "a@b.com\r\nBcc:z@example.com",
            "a@b.com%0D%0A",
            "a@b.com?cc=z@example.com",
            "mailto:a@example.net",
            "https://example.com",
            "a@@example.net",
            "a@example.com,",
            "@example.com",
            "a@.com",
            "x..y@example.com",
            "a@example.com; b@example.com",
        ] {
            assert!(mailto(bad, "", "", "", "").is_err());
            assert!(mailto("", bad, "", "", "").is_err());
            assert!(mailto("", "", bad, "", "").is_err());
        }
        assert!(mailto("", "", "", "hello\nBcc:z@example.com", "").is_err());
        assert!(mailto("", "", "", "", "draft\0").is_err());
    }

    #[test]
    fn offers_copy_instead_of_truncating() {
        let body = "a".repeat(MAX_BYTES - "mailto:?body=".len());
        assert_eq!(mailto("", "", "", "", &body).unwrap().len(), MAX_BYTES);
        assert_eq!(mailto("", "", "", "", &(body + "a")).unwrap_err(), TOO_LONG);
        assert_eq!(
            mailto("", "", "", "", "é".repeat(MAX_BYTES / 3).as_str()).unwrap_err(),
            TOO_LONG
        );
    }
}
