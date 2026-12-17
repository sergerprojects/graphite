# Shared-screen snapshot validation

Run from the Graphite checkout on macOS with Swift and the Rust dependencies available.

```sh
cargo test --offline -p meetily --lib capture::snapshot_replay -- --include-ignored --nocapture
```

The replay creates temporary fictional slides, demo screens and spreadsheets. It uses simulated Accessibility trees and window pixels, then runs Graphite's detector, crop, change detection, Apple Vision OCR and local storage. Each screen holds for six simulated seconds with a moving cursor. Two presenters share a template and six screens recur. The separate crop test uses a colored marker for a private panel.

| Simulated layout | Distinct screens saved | Duplicates | Private marker in crop |
| --- | ---: | ---: | --- |
| Meet in Chrome | 24/24 | 0 | No |
| Slack Desktop Huddle | 24/24 | 0 | No |
| Teams Desktop | 24/24 | 0 | No |
| Zoom Desktop | 24/24 | 0 | No |

## Before rollout

Actual app windows and live share detection remain unverified. Use fictional content and consenting test participants for each client.

1. Enable snapshots and start a test recording. Verify no images appear before sharing. Show 24 distinct stable screens, repeat six, switch presenters and include a dark slide, a one-cell edit and an animated demo.
2. Open chat, overlap another app, move between displays and detach the share where supported. Check every image for unrelated content. If the share cannot be isolated, expect capture to wait.
3. Pause, resume, stop sharing and end the recording. Verify no new images save during pause or after sharing ends. Check the own-share switch and denied permissions separately.
4. Try the camera button and Command-Shift-S. Jump from images to the transcript while live and after reopening. Check a unique fictional slide phrase in local Ask and summaries. Keep cloud sharing off.
5. Record client and macOS versions, distinct screens saved, duplicate saves and any unintended content. Require at least 95% of stable screens, fewer than 5% duplicate saves and zero unrelated content per client. Hold rollout for any privacy failure.
