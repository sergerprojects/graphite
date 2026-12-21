# Graphite content and application updates

## Content without a restart

The main window checks on startup, every minute while visible, on reconnect, and when focused after a minute away. **What’s new → Refresh** checks immediately. GitHub caching and an offline device can delay delivery. The app sends a fixed HTTPS request with an optional cache validator. It sends no meeting data. Downloaded data cannot select tools, modify model settings, or execute code.

The full overlay lives in `content-v1.json` at the root of the separate `graphite-content` branch of `sergerprojects/graphite`. Publishing this branch avoids the desktop build trigger on main. No feed is required for bundled defaults. Clients verify the signature with Graphite’s bundled updater public key and validate the data before replacing the last good copy in app data. A newer revision replaces the entire overlay. Omit an override to restore a bundled default. Personal recipes, custom summary templates, edited questions and hidden questions take priority.

1. Start from the current authoring JSON. For a first publication see `frontend/src-tauri/tests/content/example.json` for the shape only. Replace all fictional examples. Use stable IDs. Keep the schema at `graphite-content-v1` and increase the integer revision. To roll back, sign the previous content with a higher revision.
2. Provide arrays for recipes, prompts, noteTemplates and releaseNotes, plus an object keyed by summary template ID for templates. Use empty arrays or an empty object when needed. List releases newest first. Only publish text appropriate for a public repository. Check prompt changes and run locally on fictional data.
3. Run the following from the repository root with a new output path. The signing key stays on the maintainer’s machine. Never commit the key.

```sh
python3 scripts/sign-content.py /path/to/authoring.json /tmp/content-v1.json
(cd frontend/src-tauri && GRAPHITE_CONTENT_PATH=/tmp/content-v1.json cargo test --offline --lib live_content::tests::validate_release_content -- --ignored --nocapture)
```

4. After approval, publish only the verified envelope as `content-v1.json` on the content branch. Keep the authoring source locally. Check the raw GitHub response against the envelope and use Refresh in a test app. Never use the test key or the fictional fixture as production content.

## Desktop updates

Recording, capture permissions, native integrations and UI code require a new signed desktop build. Existing users need the first desktop update containing this code. The regular updater downloads and verifies a package in memory. An ordinary quit can apply a complete staged package. Hiding the window, ending a meeting or finishing a download does not install it. No network fetch occurs during quit. An explicit Update and restart remains available.

Recording startup, live or paused capture, stopping, saving, and native summary work block quit and installation. A blocked quit is cancelled. Quit again when the work is done. An incomplete save skips auto-install for the session. Mac requires a writable Applications location. Windows uses the verified NSIS installer with /S /UPDATE and no relaunch flag.

Before wide rollout, test the installed Mac and Windows packages on disposable profiles. Check a normal quit, duplicate quits, a failed save, a paused recording, a quit during summary generation, and an offline next launch. Confirm the new version on reopening and compare saved meeting counts and transcripts.
