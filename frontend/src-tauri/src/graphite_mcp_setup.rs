use tauri::AppHandle;

#[cfg(target_os = "macos")]
fn setup_prompt(server: &str, fixture: &str) -> String {
    let server = serde_json::json!(server);
    let fixture = serde_json::json!(fixture);
    format!(
        r#"Set up my Graphite meeting library in this assistant. I use Graphite on this Mac. Please do the local setup and checks for me using this client's approved local stdio MCP configuration, preserving my other connections. If this client or workspace disallows local MCP, tell me which step is blocked and stop. Keep the connector local and use my existing approved account.

Graphite installed these two scripts. Use their paths as exact arguments:
- Server: {server}
- Fictional library generator: {fixture}

1. Locate an existing Python 3 on this Mac. Run the fictional library generator with it and capture the temporary directory it prints. Pick a stable short lowercase client label such as claude-desktop or codex, using only a-z, 0-9 and hyphens. Run the server script with arguments `--fixture <printed directory> access grant --client <label>` to authorize only that fictional library.
2. Add a temporary local MCP connection named graphite-fictional that runs Python 3 with arguments `[server path, "--fixture", printed directory, "serve", "--client", label]`. Ask me to restart this assistant only if it requires a restart. In the connected assistant, call Graphite's `get_meeting_transcript` tool with meeting ID `fictional-glider-check`. Confirm the actual marker phrase and time returned by the tool. An independent command-line test cannot substitute for a successful tool call in this assistant.
3. Once that succeeds, ask me whether I want this assistant to read all saved Graphite meetings, including future saved meetings and full transcripts. Explain that the server runs locally, and meeting text fetched by an online AI enters that assistant's conversation. Wait for my explicit approval before granting access or requesting any real meeting content.
4. If I approve, configure a separate local MCP connection named graphite-local with arguments `[server path, "serve", "--client", label]` and enable it with the server's `access grant --client <label>` command. Confirm tool availability. Finish by revoking the temporary fixture grant and removing only the temporary connection you added. To disconnect the real library later, run `access revoke --client <label>` with the same server and remove its client entry. Previously shared text stays in the assistant conversation."#
    )
}

#[tauri::command]
pub fn graphite_mcp_setup_prompt(_app: AppHandle) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        use tauri::{path::BaseDirectory, Manager};
        let resolve = |file: &str| -> Result<String, String> {
            let path = _app
                .path()
                .resolve(file, BaseDirectory::Resource)
                .map_err(|_| {
                    "Couldn't find the Graphite connector bundled with this app.".to_string()
                })?;
            if !path.is_file() {
                return Err("This Graphite build is missing the bundled connector.".into());
            }
            path.into_os_string()
                .into_string()
                .map_err(|_| "Couldn't read the installed Graphite path.".into())
        };
        let server = resolve("local-mcp/graphite_mcp.py")?;
        let fixture = resolve("local-mcp/make_fixture.py")?;
        Ok(setup_prompt(&server, &fixture))
    }
    #[cfg(not(target_os = "macos"))]
    Err("The Graphite local connector is currently available on Mac.".into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::setup_prompt;

    #[test]
    fn handoff_uses_exact_bundled_paths_and_tests_fictional_meetings_before_asking_access() {
        let server = "/Applications/Graphite Test.app/Contents/Resources/local-mcp/graphite_mcp.py";
        let fixture =
            "/Applications/Graphite Test.app/Contents/Resources/local-mcp/make_fixture.py";
        let prompt = setup_prompt(server, fixture);
        assert!(prompt.contains(&format!("\"{server}\"")));
        assert!(prompt.contains(&format!("\"{fixture}\"")));
        let fictional_call = prompt.find("fictional-glider-check").unwrap();
        let approval = prompt.find("Wait for my explicit approval").unwrap();
        let real_connection = prompt.find("If I approve, configure").unwrap();
        assert!(fictional_call < approval && approval < real_connection);
        assert!(prompt.contains("disallows local MCP"));
        assert!(prompt.contains("access revoke"));
        assert!(!prompt.contains("Harbor Apricot 7531"));
    }
}
