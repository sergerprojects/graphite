# Graphite beta guide

Graphite listens to your calls, writes the transcript on your Mac, and drafts a summary when the meeting ends. Audio is not kept.

## Install
Paste this in Terminal (Apple Silicon Mac, macOS 14.4 or newer):

```
curl -fsSL https://raw.githubusercontent.com/sergerprojects/graphite/main/scripts/install-release.sh | bash
```

Follow the setup screens. Calendar setup is optional. Configure meeting AI separately in **Settings → AI Setup**.

## Before your first real meeting
- Meeting AI defaults to on-device. Choose ChatGPT or Claude in **Settings → AI Setup** if you want to use your signed-in cloud account.
- Tell the people on the call you are taking notes. Transcribing people can need their consent where you are.
- For meeting titles and reminders, connect your work Google Calendar through ChatGPT or Claude in **Settings → Calendar**. On Mac, you can also choose a synced calendar. See the [setup guide](AGENT-SETUP.md).

## What I would like you to try
1. A normal Google Meet: does the meeting stop on its own within about 10 seconds of you hitting Leave?
2. A group call: are people named correctly in the transcript? (Settings, Capture, "Who is speaking now?" shows what Graphite sees.)
3. **Continue** on a finished meeting: does the new part join the same meeting?
4. Notes: type `# `, `- `, `/` in the notes box.
5. Anything that annoys you.

## When something breaks
Settings, General, **Copy diagnostics**, then **Report a problem**. The report has versions and setup status, no meeting content.

## Updates
Graphite checks once a day and tells you. To update, run the install line again.

## Privacy
Graphite saves transcripts and notes on your computer. Meeting AI processes them on-device by default. If you choose ChatGPT or Claude for meeting AI, Graphite sends the content needed for each request through that account. "Remember voices" is off by default; it saves voiceprints on your Mac only, and some places (Illinois BIPA, EU/UK GDPR) require consent for those. Ask your security or legal team before using it widely.

## Remove it
`bash scripts/uninstall.sh` (keeps your meetings) or `bash scripts/uninstall.sh --everything`.
