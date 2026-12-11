# Graphite local MCP

Claude Desktop and the Codex view of the ChatGPT desktop app can use this connector to search saved Graphite meetings, read a saved summary, and retrieve a complete transcript. The server runs on your Mac using standard input and output. It needs Python 3, an installed Graphite library, and a client that allows local MCP. It needs no separate API key or hosted service.

The connector reads committed meeting and transcript rows only. It uses the normal Graphite database in read-only mode. It does not read unfinished recordings, audio, screenshots, app credentials, or live recovery files. When an assistant reads a meeting, the returned text enters that assistant's conversation. Use your organization’s approved AI account and data rules.

## Connect with your assistant

In Graphite on Mac, open **Settings → AI Setup** and choose **Copy setup prompt**. Paste it into your approved work assistant. Use an assistant that can configure a supported local MCP client on your Mac. It should set up a fictional library first and verify a transcript through the connected tool. Approve access to your saved meetings only after the check succeeds. The assistant can ask you to restart its own app when required.

If your workspace does not allow that local connection, setup stops there. Support in regular Chat has not been verified.

## Manual setup for developers

Use an absolute path for both Python 3 and the connector file. In the examples, replace /absolute/path/to/graphite with the folder where you keep Graphite’s source. Run command -v python3 to find the Python executable. The opt-in covers all saved meetings, including future saved meetings.

To enable Claude Desktop, run:

```sh
python3 /absolute/path/to/graphite/tools/graphite-local-mcp/graphite_mcp.py access grant --client claude-desktop
```

In Claude Desktop, open Settings, Developer, Edit Config and add this entry inside its existing mcpServers object. Keep other entries. Reopen Claude Desktop.

```json
{
  "mcpServers": {
    "graphite-local": {
      "command": "/absolute/path/to/python3",
      "args": [
        "/absolute/path/to/graphite/tools/graphite-local-mcp/graphite_mcp.py",
        "serve", "--client", "claude-desktop"
      ]
    }
  }
}
```

If your workspace permits this local MCP server, enable Codex in the ChatGPT desktop app with:

```sh
python3 /absolute/path/to/graphite/tools/graphite-local-mcp/graphite_mcp.py access grant --client codex
```

In Codex, add a local command (stdio) server named graphite-local using the Python executable and the arguments below. Start a new Codex chat after saving the server. Managed workspace requirements can block custom servers. The saved-library connector did not pass verification in a managed Codex workspace. Verify the saved-library server is allowed before pointing it at a real library.

```toml
[mcp_servers.graphite-local]
command = "/absolute/path/to/python3"
args = ["/absolute/path/to/graphite/tools/graphite-local-mcp/graphite_mcp.py", "serve", "--client", "codex"]
```

Try a prompt such as “Use Graphite to find my saved meeting about the kickoff. Read the transcript and cite timestamps for the decisions.” To read the whole transcript, the assistant follows each page until there is no next page.

## Disconnect

Run the revoke command with the label you enabled. Revocation stops future reads, including from an already running connector. Previously returned text stays in the assistant's conversation. The labels control the two client configurations under your Mac user account. They do not isolate programs running as that same Mac user.

```sh
python3 /absolute/path/to/graphite/tools/graphite-local-mcp/graphite_mcp.py access revoke --client claude-desktop
python3 /absolute/path/to/graphite/tools/graphite-local-mcp/graphite_mcp.py access revoke --client codex
```

## Test with fictional meetings

From the Graphite source folder, run:

```sh
python3 -B -m unittest discover -s tools/graphite-local-mcp -v
```

To test an assistant with a fictional library, run the fixture generator below. Use the directory it prints. Add "--fixture", "/absolute/fixture/directory" before "serve" in that assistant’s server arguments, and grant access with the same fixture option and client label. Fixture mode uses only the generated library and isolated permissions.

```sh
python3 -B tools/graphite-local-mcp/make_fixture.py
python3 -B tools/graphite-local-mcp/graphite_mcp.py --fixture /absolute/fixture/directory access grant --client codex
```
