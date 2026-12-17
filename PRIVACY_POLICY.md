# Graphite privacy policy

Graphite runs on your computer. This describes what it does with your data.

## What is stored on your computer
- Transcripts, notes, summaries, folders, snapshots of shared screens and settings. Cloud AI requests can send some of this text as described below.
- Audio is analysed in memory and **not saved** unless you turn on "Keep audio files" in Settings.
- Voice fingerprints used to tell speakers apart are kept only for the length of the meeting's end-of-meeting pass, next to that meeting. If you switch on "Remember voices", fingerprints of people the call app named are also kept in `~/.graphite/voices.json` until you press "Forget remembered voices" or delete that file.
- There is no analytics, tracking or crash reporting.

## Network use
- **Model downloads.** Graphite downloads the speech model for transcription. Optional voice and local summary models download when you choose them.
- **Update check.** Once a day Graphite asks GitHub for the latest release number. It sends no personal data.
- **Summaries and chat.** For Claude or ChatGPT, Graphite sends the meeting transcript and relevant text to the provider you choose, under your own account. Depending on the request, this can include notes, the meeting title, attendee names, your question, and earlier messages in the chat. Graphite reads text from saved snapshots on your Mac. On-device AI can use that text. Including extracted screen text in Claude or ChatGPT requests requires a separate opt-in in Settings → Capture. Turning it off applies to future requests and cannot recall earlier ones. The images and audio stay on the device. On-device AI uses a downloaded model for reports, meeting chat, and Slack drafts on your computer. For these AI features, Graphite runs the provider selected in AI Setup, and requests stop if that provider is unavailable.
- **Calendar.** Graphite can read a calendar you select from Apple Calendar on macOS, an iCal link, Google credentials, or an optional ChatGPT or Claude connection. Apple Calendar access uses your Mac’s account and permission settings. Graphite never changes events. Claude Calendar uses your Claude account’s model allowance.

- **Optional local MCP connector on Mac.** When you explicitly enable it for a client, it can read saved meeting titles, transcripts, and summaries. The connector does not use a hosted server. If the assistant uses an online model, any content it fetches enters that assistant’s conversation. Revoking access stops future reads.

## Permissions
Microphone and audio capture (to hear the call). Optionally Accessibility (to read participant names and who is speaking) and Screen Recording (snapshots of shared screens). Snapshots are off by default. During transcription, Graphite uses these permissions to locate an active screen share, capture the call window in memory and save the presentation area. Capturing your own presentation requires a separate setting. Pausing transcription pauses capture. Anything visible inside the presentation itself, including messages shown by the presenter, may appear in the saved image and extracted text.

## Consent
Transcribing other people can require their consent where you live. Graphite does not announce itself to the other participants; that is up to you. Saved voiceprints are biometric data in some places (for example Illinois BIPA, the EU/UK GDPR); the feature is off by default.

## Contact
Open an issue in the project repository for questions about this policy.
