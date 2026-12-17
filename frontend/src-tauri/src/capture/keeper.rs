//! Decides which captured frames of a shared screen are worth keeping.
//!
//! A frame is kept when it looks different from the last kept one, has stopped
//! changing for a moment (so a slide mid-transition is skipped), enough time has
//! passed since the last keep, and the per-meeting cap is not reached.

use super::frame::hamming;

fn words_of(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 || w.chars().any(|c| c.is_ascii_digit()))
        .map(|w| w.to_lowercase())
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub struct KeepRules {
    /// Hash distance at or below which two frames count as the same picture.
    pub same_within: u32,
    /// How long a new picture must stay put before it is kept.
    pub settle_secs: f64,
    /// Minimum time between two kept pictures.
    pub min_gap_secs: f64,
    pub max_images: usize,
}

impl Default for KeepRules {
    fn default() -> Self {
        Self {
            same_within: 6,
            settle_secs: 1.0,
            min_gap_secs: 3.0,
            max_images: 60,
        }
    }
}

type Signature = std::sync::Arc<[u16]>;
fn signature(f: &super::frame::Frame) -> Signature {
    let mut points = Vec::with_capacity(512 * 288);
    for y in 0..288 {
        for x in 0..512 {
            let i = ((y * f.h / 288) * f.w + x * f.w / 512) * 4;
            let c = &f.bgra[i..i + 3];
            points
                .push(((c[0] as u16 >> 3) << 10) | ((c[1] as u16 >> 3) << 5) | (c[2] as u16 >> 3));
        }
    }
    points.into()
}

// The top bit is free in RGB555. Mask the pixels that changed during
// settling, so a moving pointer doesn't become part of the saved signature.
const TRANSIENT: u16 = 0x8000;
fn differs(a: u16, b: u16) -> bool {
    (a | b) & TRANSIENT == 0
        && (a != b)
        && ((a & 31).abs_diff(b & 31) > 4
            || ((a >> 5) & 31).abs_diff((b >> 5) & 31) > 4
            || (a >> 10).abs_diff(b >> 10) > 4)
}
fn changed(a: &Signature, b: &Signature, limit: usize) -> bool {
    a.iter()
        .zip(b.iter())
        .filter(|(a, b)| differs(**a, **b))
        .take(limit)
        .count()
        >= limit
}

#[derive(Clone, Debug)]
struct Caption {
    words: std::collections::HashSet<String>,
    numbers: Vec<String>,
    pixels: Option<Signature>,
}

fn numbers(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter(|s| s.chars().any(|c| c.is_ascii_digit()))
        .map(str::to_lowercase)
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Keeper {
    rules: KeepRules,
    last_kept: Option<u64>,
    /// Every picture kept so far, so a slide that comes back (or a crop that flips between two
    /// versions of the same slide) is not saved again.
    seen: Vec<u64>,
    /// The words on each kept picture.
    texts: Vec<Caption>,
    last_kept_at: f64,
    candidate: Option<(u64, f64)>,
    kept: usize,
    detail_seen: Vec<Signature>,
    detail_candidate: Option<(Signature, f64)>,
}

impl Keeper {
    pub fn new(rules: KeepRules) -> Self {
        Self {
            rules,
            ..Default::default()
        }
    }

    /// Keep fine detail alongside the coarse slide hash. A digit changing
    /// in one cell can leave all 64 average-hash bits untouched. Sampling a
    /// fixed, bounded grid costs at most 288 KiB per retained slide.
    pub fn offer_frame(&mut self, frame: &super::frame::Frame, t: f64, manual: bool) -> bool {
        if self.kept >= self.rules.max_images {
            return false;
        }
        let mut fine = signature(frame);
        if !manual {
            let Some((prev, since)) = self.detail_candidate.take() else {
                self.detail_candidate = Some((fine, t));
                return false;
            };
            // Tolerate small local motion during settling. Compare the
            // remaining stable pixels strictly, even for single-cell edits.
            if changed(&prev, &fine, 320) {
                self.detail_candidate = Some((fine, t));
                return false;
            }
            if t - since < self.rules.settle_secs
                || (self.kept > 0 && t - self.last_kept_at < self.rules.min_gap_secs)
            {
                self.detail_candidate = Some((fine, since));
                return false;
            }
            // Slide the comparison window forward even on a duplicate. A
            // small edit seen for the first time may itself be transient.
            self.detail_candidate = Some((fine.clone(), t));
            for (p, q) in std::sync::Arc::make_mut(&mut fine)
                .iter_mut()
                .zip(prev.iter())
            {
                if differs(*p, *q) {
                    *p = TRANSIENT;
                }
            }
            if self
                .detail_seen
                .iter()
                .rev()
                .any(|old| !changed(old, &fine, 5))
            {
                return false;
            }
        }
        if self.detail_seen.len() >= self.rules.max_images {
            self.detail_seen.remove(0);
        }
        self.detail_seen.push(fine);
        self.detail_candidate = None;
        self.kept += 1;
        self.last_kept_at = t;
        true
    }
    pub fn set_kept(&mut self, n: usize) {
        self.kept = n;
    }

    pub fn kept(&self) -> usize {
        self.kept
    }

    /// Offer the hash of the frame seen at `t` seconds. True = save this frame.
    pub fn offer(&mut self, hash: u64, t: f64) -> bool {
        if self.kept >= self.rules.max_images {
            return false;
        }
        if let Some(last) = self.last_kept {
            if hamming(hash, last) <= self.rules.same_within {
                self.candidate = None; // back to what we already have
                return false;
            }
        }
        // Seen before, earlier in this meeting: unique pictures only.
        if self
            .seen
            .iter()
            .any(|h| hamming(hash, *h) <= self.rules.same_within.min(3))
        {
            self.candidate = None;
            return false;
        }
        match self.candidate {
            Some((c, since)) if hamming(hash, c) <= self.rules.same_within => {
                let settled = t - since >= self.rules.settle_secs;
                let spaced =
                    self.last_kept.is_none() || t - self.last_kept_at >= self.rules.min_gap_secs;
                if settled && spaced {
                    self.last_kept = Some(hash);
                    self.seen.push(hash);
                    self.last_kept_at = t;
                    self.candidate = None;
                    self.kept += 1;
                    true
                } else {
                    false
                }
            }
            _ => {
                self.candidate = Some((hash, t));
                false
            }
        }
    }

    /// True when everything readable on this picture was already on a picture kept earlier (the same
    /// slide cut a little differently). Pictures with almost no text are never called repeats.
    pub fn text_is_repeat(&self, text: &str) -> bool {
        let words = words_of(text);
        if words.len() < 8 {
            return false;
        }
        let values = numbers(text);
        self.texts.iter().any(|old| {
            // Keep value order and signs. Identical captions do not prove
            // that a chart, live product view or diagram is unchanged.
            old.numbers == values
                && words.is_subset(&old.words)
                && match (&old.pixels, self.detail_seen.last()) {
                    (Some(a), Some(b)) => !changed(a, b, 80),
                    _ => true,
                }
        })
    }

    /// Remember the words of a picture that was saved.
    pub fn remember_text(&mut self, text: &str) {
        if self.texts.len() >= self.rules.max_images.max(1) {
            self.texts.remove(0);
        }
        self.texts.push(Caption {
            words: words_of(text),
            numbers: numbers(text),
            pixels: self.detail_seen.last().cloned(),
        });
    }

    /// The picture offered last was a repeat after all: it does not count as kept.
    pub fn undo_keep(&mut self) {
        self.kept = self.kept.saturating_sub(1);
    }

    /// Forget the previous picture (a new share started).
    pub fn reset_picture(&mut self) {
        self.detail_candidate = None;
        self.last_kept = None;
        self.candidate = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_template_numeric_edit_settles_and_a_failed_save_can_retry() {
        let mut a = super::super::frame::Frame::new(900, 500, vec![255; 900 * 500 * 4]).unwrap();
        for x in 0..900 * 50 {
            a.bgra[x * 4..x * 4 + 3].fill(0);
        }
        let mut b = a.clone();
        for y in 120..132 {
            for x in 350..354 {
                let i = (y * 900 + x) * 4;
                b.bgra[i..i + 3].fill(0);
            }
        }
        assert_eq!(a.ahash(), b.ahash());
        let mut k = Keeper::default();
        assert!(!k.offer_frame(&a, 0., false));
        assert!(k.offer_frame(&a, 1., false));
        k.remember_text("Quarterly plan for the commercial segment revenue target 7 million");
        assert!(!k.offer_frame(&b, 4., false));
        let mut failed = k.clone();
        assert!(failed.offer_frame(&b, 5., false));
        assert!(!failed
            .text_is_repeat("Quarterly plan for the commercial segment revenue target 8 million"));
        assert!(k.offer_frame(&b, 6., false));
        assert!(!k.offer_frame(&a, 10., false));
        assert!(!k.offer_frame(&a, 11., false));
        assert!(k.offer_frame(&a, 12., true));
        assert_eq!(k.kept(), 3);
    }
    #[test]
    fn cursor_motion_does_not_prevent_a_keep_or_create_repeats() {
        let mut k = Keeper::default();
        let mut saved = vec![];
        for t in 0..12 {
            let mut f =
                super::super::frame::Frame::new(960, 540, vec![255; 960 * 540 * 4]).unwrap();
            for y in 120..132 {
                let i = 4 * (y * 960 + 50 + t * 50);
                f.bgra[i..i + 32].fill(20);
            }
            if t >= 6 {
                for y in 280..294 {
                    let i = 4 * (y * 960 + 670);
                    f.bgra[i..i + 24].fill(0);
                }
            }
            if k.offer_frame(&f, t as f64, false) {
                saved.push(t);
            }
        }
        assert_eq!(saved, [1, 7]);
    }

    #[test]
    fn identical_caption_allows_a_changed_chart_or_swapped_cell_values() {
        let mut k = Keeper::default();
        let caption = "Quarterly plan for the commercial segment revenue target 7 million risk 9";
        let mut f = super::super::frame::Frame::new(640, 360, vec![255; 640 * 360 * 4]).unwrap();
        assert!(k.offer_frame(&f, 0., true));
        k.remember_text(caption);
        assert!(k.text_is_repeat(caption));
        assert!(!k.text_is_repeat(
            "Quarterly plan for the commercial segment revenue target 9 million risk 7"
        ));
        f.bgra[..640 * 10 * 4].fill(10);
        assert!(!k.offer_frame(&f, 4., false));
        assert!(k.offer_frame(&f, 5., false));
        assert!(!k.text_is_repeat(caption));
    }
    const A: u64 = 0x0000_0000_FFFF_FFFF;
    const B: u64 = 0xFFFF_FFFF_0000_0000;
    const C: u64 = 0x0F0F_0F0F_0F0F_0F0F;

    #[test]
    fn keeps_a_picture_only_after_it_settles() {
        let mut k = Keeper::new(KeepRules::default());
        assert!(!k.offer(A, 0.0), "first sighting is only a candidate");
        assert!(!k.offer(A, 0.5), "not settled yet");
        assert!(k.offer(A, 1.1));
        assert!(!k.offer(A, 2.0), "same picture again");
        assert_eq!(k.kept(), 1);
    }

    #[test]
    fn a_slide_that_comes_back_is_not_kept_twice() {
        let mut k = Keeper::new(KeepRules::default());
        k.offer(A, 0.0);
        assert!(k.offer(A, 1.5));
        k.offer(B, 5.0);
        assert!(k.offer(B, 6.5));
        // back to the first slide, and it stays there
        k.offer(A, 10.0);
        assert!(!k.offer(A, 12.0), "already kept earlier");
        assert_eq!(k.kept(), 2);
    }

    #[test]
    fn the_same_words_cut_differently_are_a_repeat() {
        let mut k = Keeper::new(KeepRules::default());
        let slide = "Agentforce for Marketing Starter 60K org year Includes Unmetered Agentic Content Active Campaigns Planning Paths";
        assert!(!k.text_is_repeat(slide));
        k.remember_text(slide);
        assert!(k.text_is_repeat("Agentforce for Marketing Starter 60K org year Includes Unmetered Agentic Content Active Campaigns"));
        assert!(!k.text_is_repeat("Roadmap Expansion Adoption Scorecard Readiness Activation Discovery Prioritization Governance Charter"));
        assert!(!k.text_is_repeat("too short"));
    }

    #[test]
    fn a_flicker_that_never_settles_is_skipped() {
        let mut k = Keeper::new(KeepRules::default());
        for (i, h) in [A, B, A, B, A, B].into_iter().enumerate() {
            assert!(!k.offer(h, i as f64));
        }
        assert_eq!(k.kept(), 0);
    }

    #[test]
    fn next_slide_is_kept_after_the_minimum_gap() {
        let mut k = Keeper::new(KeepRules::default());
        k.offer(A, 0.0);
        assert!(k.offer(A, 2.0));
        k.offer(B, 2.5);
        assert!(!k.offer(B, 4.0), "settled but only 2s since the last keep");
        assert!(k.offer(B, 5.1));
        assert_eq!(k.kept(), 2);
    }

    #[test]
    fn returning_to_an_older_slide_is_not_kept_again() {
        let mut k = Keeper::new(KeepRules::default());
        k.offer(A, 0.0);
        k.offer(A, 2.0);
        k.offer(B, 10.0);
        assert!(k.offer(B, 12.0));
        k.offer(A, 20.0);
        assert!(
            !k.offer(A, 22.0),
            "unique pictures only: A was already kept"
        );
    }

    #[test]
    fn stops_at_the_cap() {
        let rules = KeepRules {
            max_images: 2,
            ..KeepRules::default()
        };
        let mut k = Keeper::new(rules);
        k.offer(A, 0.0);
        assert!(k.offer(A, 2.0));
        k.offer(B, 10.0);
        assert!(k.offer(B, 12.0));
        k.offer(C, 20.0);
        assert!(!k.offer(C, 22.0));
        assert_eq!(k.kept(), 2);
    }

    #[test]
    fn reset_forgets_the_last_picture_but_not_what_was_kept() {
        let mut k = Keeper::new(KeepRules::default());
        k.offer(A, 0.0);
        assert!(k.offer(A, 2.0));
        k.reset_picture();
        k.offer(A, 100.0);
        assert!(
            !k.offer(A, 102.0),
            "a share that stops and starts again does not repeat a kept picture"
        );
        k.offer(B, 110.0);
        assert!(k.offer(B, 112.0), "a new picture after the reset is kept");
    }
}
