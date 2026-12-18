//! Who is speaking right now, read from the call app's own interface.
//!
//! - Google Meet (Chrome): every participant is a tile; the speaking tile carries a CSS
//!   class that sits on exactly one tile at a time and moves as people talk. Meet's class
//!   names are scrambled and change, so we start from the names seen in other tools and
//!   also *learn* the marker: a class that is on exactly one tile whenever it is present
//!   and has been seen on at least two different tiles.
//! - Slack Desktop: a profile tile contains an active-speaker overlay.
//! - Zoom: a tile's accessibility description ends ", active speaker".
//! - Microsoft Teams: the speaking tile carries the class `vdi-frame-occlusion`.
//!
//! Everything here is a pure function of the accessibility tree, so it is tested against
//! trees shaped like real dumps.

use super::ax::Node;
use std::collections::{HashMap, HashSet};

/// Classes reported by other open-source Meet tools as "this tile is speaking".
/// (`BlxGDf` is only your own mic level, so it is left out.)
const MEET_KNOWN_MARKERS: &[&str] = &["v5h6Xc", "Oaajhc"];
const TEAMS_MARKER: &str = "vdi-frame-occlusion";

/// One participant tile.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub name: String,
    pub is_self: bool,
    pub classes: HashSet<String>,
    /// Size of the tile on screen; when a name appears twice (their video tile and the
    /// "Name (Presenting)" box) the smaller one is the video tile.
    pub area: f64,
    /// x, y, width, height in screen points.
    pub rect: [f64; 4],
}

fn rect_ok(f: &[f64; 4]) -> bool {
    let (w, h) = (f[2], f[3]);
    // Small on purpose: with a dozen people, Meet's side strip is two columns of tiles about
    // 110 x 70 points each, and tiles that were not recognised ended up in the snapshots.
    w >= 70.0 && h >= 45.0 && (1.0..=2.4).contains(&(w / h))
}

/// Two boxes that are the same place on screen (a few points of slack).
fn same_rect(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 3.0)
}

fn contains(outer: &[f64; 4], inner: &[f64; 4]) -> bool {
    let (cx, cy) = (inner[0] + inner[2] / 2.0, inner[1] + inner[3] / 2.0);
    cx >= outer[0] && cx <= outer[0] + outer[2] && cy >= outer[1] && cy <= outer[1] + outer[3]
}

fn plausible_name(t: &str) -> bool {
    let t = t.trim();
    let n = t.chars().count();
    (2..=60).contains(&n) && t.chars().any(|c| c.is_alphabetic()) && !t.contains('\n')
}

/// Words that mark interface text, never a person.
const UI_WORDS: &[&str] = &[
    "microphone", "camera", "settings", "audio", "video", "effects", "reactions", "captions", "caption", "present",
    "presenting", "presentation", "share", "pin", "unpin", "mute", "unmute", "raise", "leave", "more", "options", "turn", "meeting",
    "call", "chat", "people", "activities", "host", "controls", "background", "layout", "frame", "tile", "spotlight",
];

/// Does this label look like a person's name (rather than a button or text from a shared screen)?
pub fn looks_like_a_name(t: &str) -> bool {
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.is_empty() || words.len() > 5 || !plausible_name(t) {
        return false;
    }
    if words.iter().any(|w| UI_WORDS.contains(&w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()))) {
        return false;
    }
    // The clock in Meet's header ("4:03 PM") is text too, never a person.
    if words.iter().any(|w| matches!(w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()), "am" | "pm")) {
        return false;
    }
    // "Copper cable upgrade" is text from a slide: most words of a name start with a capital.
    let caps = words.iter().filter(|w| w.chars().next().map(|c| c.is_uppercase()).unwrap_or(false)).count();
    caps * 2 >= words.len() && caps >= 1
}

fn all_classes(n: &Node, out: &mut HashSet<String>) {
    out.extend(n.dom_classes.iter().cloned());
    for c in &n.children {
        all_classes(c, out);
    }
}

/// How much of `region` is covered by people's video tiles (0.0 to 1.0). A real presentation
/// is a picture or document with, at most, a small strip of tiles beside it; when tiles fill
/// the region it is just the call itself ("Presentation" is still in Meet's tree, but nobody
/// is showing anything), and a snapshot would only be faces.
pub fn tile_coverage(region: [f64; 4], tiles: &[Tile]) -> f64 {
    let area = region[2] * region[3];
    if area <= 0.0 {
        return 0.0;
    }
    let overlap = |t: &[f64; 4]| {
        let w = (region[0] + region[2]).min(t[0] + t[2]) - region[0].max(t[0]);
        let h = (region[1] + region[3]).min(t[1] + t[3]) - region[1].max(t[1]);
        if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
    };
    (tiles.iter().map(|t| overlap(&t.rect)).sum::<f64>() / area).min(1.0)
}

/// The shared content's area: the stage minus the strip of people's tiles beside or
/// under it (their moving video would otherwise end up in every picture).
pub fn without_tile_strip(stage: [f64; 4], tiles: &[Tile]) -> [f64; 4] {
    let mut out = stage;
    let right_from = stage[0] + stage[2] * 0.6;
    let bottom_from = stage[1] + stage[3] * 0.6;
    let (right_edge, bottom_edge) = (stage[0] + stage[2] * 1.1, stage[1] + stage[3] * 1.1);

    // Tiles lined up the same way make a strip: a row shares a top edge, a column a left edge.
    // (A tile at the far right of a bottom row is NOT a column: its left edge is shared with
    // at most the tile above it.)
    let lined_up = |keys: Vec<f64>, need: usize| -> Option<f64> {
        let mut sorted = keys.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        sorted
            .iter()
            .filter(|k| keys.iter().filter(|o| (**o - **k).abs() <= 6.0).count() >= need)
            .copied()
            .reduce(f64::min)
    };
    let in_bottom: Vec<&Tile> = tiles.iter().filter(|t| t.rect[1] >= bottom_from - 4.0 && t.rect[1] < bottom_edge).collect();
    let in_right: Vec<&Tile> = tiles.iter().filter(|t| t.rect[0] >= right_from - 4.0 && t.rect[0] < right_edge).collect();
    // A big call in a wide window puts the people in a grid down the right side: several columns
    // AND three or more rows reaching up the stage. Every row of that grid is "a row of three",
    // so without this check the bottom of the slide would be cut off at the grid's lowest rows.
    let mut tops: Vec<f64> = in_right.iter().map(|t| t.rect[1]).collect();
    tops.sort_by(|a, b| a.total_cmp(b));
    tops.dedup_by(|a, b| (*a - *b).abs() <= 6.0);
    let grid_at_right = tops.len() >= 3 && tops.iter().any(|y| *y < bottom_from - 4.0);
    // A row of three or more wins: in a two-row strip the far-right tiles share a left edge but
    // are not a column. Otherwise two tiles down the right side (a 1:1 or a small call) are one.
    let row_y = if grid_at_right { None } else { lined_up(in_bottom.iter().map(|t| t.rect[1]).collect(), 3) };
    if let Some(y) = row_y {
        out[3] = (y - 2.0 - stage[1]).max(0.0);
    } else if let Some(x) = lined_up(in_right.iter().map(|t| t.rect[0]).collect(), 2) {
        out[2] = (x - 2.0 - stage[0]).max(0.0);
    }
    out
}

/// How much of `tile` lies inside `region`, as a share of the tile (0 to 1).
fn share_of_tile_inside(region: &[f64; 4], tile: &[f64; 4]) -> f64 {
    let w = (region[0] + region[2]).min(tile[0] + tile[2]) - region[0].max(tile[0]);
    let h = (region[1] + region[3]).min(tile[1] + tile[3]) - region[1].max(tile[1]);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    (w * h / (tile[2] * tile[3]).max(1.0)).min(1.0)
}

/// The biggest rectangle inside `region` that no participant tile sticks into. Works for any
/// strip shape (one column, two columns, a row, an L): while a tile still overlaps the region,
/// cut the region on whichever side of that tile keeps the most area. A tile that is only
/// grazed (a few points of slack in the reported positions) is left alone. Gives back the
/// original region when cutting would throw most of it away: then the tiles were misread.
pub fn without_tiles(region: [f64; 4], tiles: &[Tile]) -> [f64; 4] {
    const GRAZE: f64 = 0.12;
    let mut out = region;
    for _ in 0..24 {
        let worst = tiles
            .iter()
            .map(|t| (share_of_tile_inside(&out, &t.rect), t))
            .filter(|(share, _)| *share > GRAZE)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, t)) = worst else { break };
        let (r, x1, y1) = (t.rect, out[0] + out[2], out[1] + out[3]);
        let (tx1, ty1) = (r[0] + r[2], r[1] + r[3]);
        let candidates = [
            [out[0], out[1], (r[0] - 2.0 - out[0]).max(0.0), out[3]],
            [tx1 + 2.0, out[1], (x1 - tx1 - 2.0).max(0.0), out[3]],
            [out[0], out[1], out[2], (r[1] - 2.0 - out[1]).max(0.0)],
            [out[0], ty1 + 2.0, out[2], (y1 - ty1 - 2.0).max(0.0)],
        ];
        let best = candidates.iter().copied().max_by(|a, b| (a[2] * a[3]).total_cmp(&(b[2] * b[3]))).unwrap_or(out);
        if best[2] * best[3] <= 0.0 {
            break;
        }
        out = best;
    }
    if out[2] * out[3] < 0.35 * region[2] * region[3] {
        return region;
    }
    out
}

/// A positive group count overrides a partial two-tile gallery. Never
/// interpret arbitrary numbers from a presentation or chat as attendance.
pub(super) fn meet_has_group_count(page: &Node) -> bool {
    let mut group = false;
    page.walk(&mut |node| {
        if node.role != "AXButton" { return; }
        for text in [&node.title, &node.desc, &node.value] {
            let lower = text.to_ascii_lowercase();
            if lower.contains("show everyone") || lower.contains("participants") || lower.contains("people in") {
                group |= lower.split(|c: char| !c.is_ascii_digit())
                    .any(|n| n.parse::<usize>().is_ok_and(|count| count > 2));
            }
        }
    });
    group
}

/// Participant tiles of a Meet page: the smallest tile-shaped box around each name label.
pub fn meet_tiles(page: &Node) -> Vec<Tile> {
    // (tile frame key, label, label y, tile node)
    let mut found: Vec<([i64; 4], String, f64, &Node)> = Vec::new();
    fn visit<'a>(n: &'a Node, path: &mut Vec<&'a Node>, found: &mut Vec<([i64; 4], String, f64, &'a Node)>) {
        if n.role == "AXStaticText" && !matches!(n.value.trim(), "Very bad" | "Very good" | "Bad" | "Good" | "Fair")
            && looks_like_a_name(&plain_name(&n.value)) {
            if let Some(tf) = n.frame {
                // nearest ancestor that looks like a tile and contains this label...
                let near = path.iter().rposition(|a| a.frame.map(|f| rect_ok(&f) && contains(&f, &tf)).unwrap_or(false));
                if let Some(mut i) = near {
                    // ...then the outermost wrapper with the same rectangle: Meet puts the
                    // "speaking" class on a wrapper around the tile, not on the tile's inner box.
                    let base = path[i].frame.unwrap();
                    while i > 0 && path[i - 1].frame.map(|f| same_rect(&f, &base)).unwrap_or(false) {
                        i -= 1;
                    }
                    let tile = path[i];
                    let f = tile.frame.unwrap();
                    let key = [f[0] as i64, f[1] as i64, f[2] as i64, f[3] as i64];
                    found.push((key, n.value.trim().to_string(), tf[1], tile));
                }
            }
        }
        path.push(n);
        for c in &n.children {
            visit(c, path, found);
        }
        path.pop();
    }
    visit(page, &mut Vec::new(), &mut found);

    // How many tiles show each label: "Pin" or "More options" repeat on most tiles and are
    // interface, names do not.
    let tile_count = found.iter().map(|f| f.0).collect::<HashSet<_>>().len();
    let mut tiles_with: HashMap<&str, HashSet<[i64; 4]>> = HashMap::new();
    for (key, text, _, _) in &found {
        tiles_with.entry(text.as_str()).or_default().insert(*key);
    }
    // One name per tile: among the labels unique to it, the one lowest on screen.
    let mut best: HashMap<[i64; 4], (String, f64, &Node)> = HashMap::new();
    for (key, text, y, node) in &found {
        if tile_count >= 3 && tiles_with[text.as_str()].len() * 2 > tile_count {
            continue;
        }
        let better = best.get(key).map_or(true, |(old, by, _)| {
            marks_self(text) && !marks_self(old) || marks_self(text) == marks_self(old) && *y > *by
        });
        if better {
            best.insert(*key, (text.clone(), *y, *node));
        }
    }
    let mut tiles: Vec<Tile> = Vec::new();
    for (name, _, node) in best.values() {
        let mut classes = HashSet::new();
        all_classes(node, &mut classes);
        let f = node.frame.unwrap_or_default();
        let is_self = marks_self(name);
        let name = plain_name(name);
        let mut tile = Tile { name: name.clone(), is_self, classes, area: f[2] * f[3], rect: f };
        match tiles.iter_mut().find(|t| t.name == name) {
            Some(existing) if tile.area < existing.area => {
                tile.is_self |= existing.is_self;
                *existing = tile;
            }
            Some(existing) => existing.is_self |= tile.is_self,
            None => tiles.push(tile),
        }
    }
    // A "tile" that holds other tiles is a container (a wrapper around the whole grid that
    // carries every tile's classes, speaking marker included): never a person.
    let rects: Vec<[f64; 4]> = tiles.iter().map(|t| t.rect).collect();
    let encloses = |o: &[f64; 4], i: &[f64; 4]| {
        o != i && i[0] >= o[0] - 2.0 && i[1] >= o[1] - 2.0 && i[0] + i[2] <= o[0] + o[2] + 2.0 && i[1] + i[3] <= o[1] + o[3] + 2.0
    };
    // Meet may nest the floating preview in a full-size participant tile.
    // Preserve only a video tile with its own lower label and one small inset.
    // Never inherit the inset's active-speaker marker.
    tiles.retain_mut(|t| {
        let key = t.rect.map(|v| v as i64);
        let Some((_, y, node)) = best.get(&key) else { return false };
        let mut nested = HashSet::new();
        node.walk(&mut |child| {
            if let Some(rect) = child.frame {
                if encloses(&t.rect, &rect) && rects.contains(&rect) {
                    nested.insert(rect.map(|v| v as i64));
                }
            }
        });
        if nested.is_empty() { return true; }
        if nested.len() != 1 || *y < t.rect[1] + t.rect[3] * 0.8 { return false; }
        let inset = *nested.iter().next().unwrap();
        if (inset[2] * inset[3]) as f64 > t.area * 0.15 { return false; }
        fn collect(n: &Node, inset: [i64; 4], classes: &mut HashSet<String>) {
            if n.frame.is_some_and(|r| r.map(|v| v as i64) == inset) { return; }
            classes.extend(n.dom_classes.iter().cloned());
            for child in &n.children { collect(child, inset, classes); }
        }
        t.classes.clear();
        collect(node, inset, &mut t.classes);
        t.classes.contains("dkjMxf")
    });
    // Meet can omit "(You)" entirely. A hidden join announcement identifies
    // the other participant independently of preview size. Never use geometry
    // alone, a visible chat message, or a conflicting announcement.
    if tiles.len() == 2 && !tiles.iter().any(|t| t.is_self) && !meet_has_group_count(page) {
        let outer = usize::from(tiles[1].area > tiles[0].area);
        let inner = 1 - outer;
        let big = &tiles[outer];
        let small = &tiles[inner];
        if big.classes.contains("dkjMxf") && small.area < big.area * 0.15 && encloses(&big.rect, &small.rect) {
            let mut joined = HashSet::new();
            page.walk(&mut |n| {
                if n.role != "AXGroup" || !n.frame.is_some_and(|r| r[2] == 1. && r[3] == 1.) { return; }
                for child in &n.children {
                    if child.role != "AXStaticText" || child.frame != n.frame { continue; }
                    if let Some(name) = child.value.trim().strip_suffix(" joined") {
                        joined.insert(name.to_string());
                    }
                }
            });
            if joined.len() == 1 && joined.contains(&big.name) {
                tiles[inner].is_self = true;
            }
        }
    }
    tiles.sort_by(|a, b| a.name.cmp(&b.name));
    tiles
}

fn marks_self(raw: &str) -> bool {
    let raw = raw.trim();
    raw.rsplit_once(" (").and_then(|(_, suffix)| suffix.strip_suffix(')')).is_some_and(|suffix| {
        suffix.split(',').any(|tag| tag.trim().eq_ignore_ascii_case("you"))
    })
}

/// "Alex Morgan (Presenting, annotating)" / "Alex Morgan (You)" -> "Alex Morgan".
fn plain_name(raw: &str) -> String {
    let t = raw.trim();
    match t.rfind(" (") {
        Some(i) if t.ends_with(')') => t[..i].trim().to_string(),
        _ => t.to_string(),
    }
}

#[derive(Debug, Default, Clone)]
struct TokenStat {
    /// Different tiles this class has been the only holder on.
    tiles: HashSet<String>,
    /// Ticks it was present on exactly one tile / on more than one.
    sole: u32,
    shared: u32,
}

/// Finds which class marks the speaking tile, and reports who is speaking each tick.
#[derive(Debug, Default)]
pub struct MarkerTracker {
    stats: HashMap<String, TokenStat>,
}

impl MarkerTracker {
    /// Names marked as speaking in this snapshot of the tiles.
    pub fn observe(&mut self, tiles: &[Tile]) -> Vec<String> {
        if tiles.len() < 2 {
            return Vec::new();
        }
        let mut holders: HashMap<&str, Vec<&str>> = HashMap::new();
        for t in tiles {
            for c in &t.classes {
                holders.entry(c.as_str()).or_default().push(t.name.as_str());
            }
        }
        for (token, who) in &holders {
            if who.len() == tiles.len() {
                continue; // on every tile: decoration
            }
            let s = self.stats.entry((*token).to_string()).or_default();
            if who.len() == 1 {
                s.sole += 1;
                s.tiles.insert(who[0].to_string());
            } else {
                s.shared += 1;
            }
        }

        // Keep simultaneous or disagreeing known markers as ambiguous evidence.
        let mut known: Vec<_> = MEET_KNOWN_MARKERS.iter()
            .filter_map(|token| holders.get(token))
            .filter(|who| who.len() < tiles.len())
            .flatten().map(|name| name.to_string()).collect();
        known.sort();
        known.dedup();
        if !known.is_empty() {
            return known;
        }

        // A learned marker has moved between tiles and is almost always exclusive.
        // Several candidate markers pointing at different people cannot identify a speaker.
        let mut learned: Vec<_> = self.stats.iter()
            .filter(|(_, s)| s.tiles.len() >= 2 && s.shared * 10 <= s.sole)
            .filter_map(|(token, _)| holders.get(token.as_str()).filter(|who| who.len() == 1))
            .map(|who| who[0].to_string()).collect();
        learned.sort();
        learned.dedup();
        learned
    }
}

/// A webinar may show just one presenter without any active-speaker flag.
/// This is only a candidate, never a voice-training marker.
pub fn webinar_candidate(window: &Node) -> Option<String> {
    if window.truncated || window.id != "zm.meeting.window.main" || window.title != "Zoom Webinar"
        || !window.children.iter().any(|c| c.role == "AXUnknown" && c.desc == "Share content")
    { return None; }
    let mut tiles = window.children.iter().filter(|n| n.role == "AXTabGroup");
    let tile = tiles.next()?;
    if tiles.next().is_some() { return None; }
    let name = tile.desc.strip_suffix(", Computer audio unmuted, Video on")?.trim();
    if !looks_like_a_name(name) || name.contains(['(', ')', ',']) || name.eq_ignore_ascii_case("you")
        || !tile.children.iter().any(|c| c.role == "AXButton" && c.desc == name)
    { return None; }
    let mut blocked = false;
    window.walk(&mut |n| {
        for text in [&n.title, &n.desc, &n.help] {
            let label = text.to_lowercase();
            blocked |= label.contains("unpin") || label.contains("spotlight") || label.contains("pinned");
        }
    });
    (!blocked).then(|| name.to_string())
}

/// Zoom: tiles whose description ends ", active speaker" (three or more people).
pub fn zoom_speaking(window: &Node) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    window.walk(&mut |n| {
        let d = if n.desc.is_empty() { &n.title } else { &n.desc };
        if d.to_lowercase().contains("active speaker") {
            if let Some(name) = d.split(',').next().map(str::trim).filter(|s| plausible_name(s)) {
                let name = name.trim_end_matches(" (me)").trim_end_matches(" (Host)").trim().to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    });
    out
}

fn first_text(n: &Node) -> Option<String> {
    if n.role == "AXStaticText" && plausible_name(&n.value) {
        return Some(n.value.trim().to_string());
    }
    n.children.iter().find_map(first_text)
}

/// Slack duplicates tiles in its offscreen grid. Only the active overlay
/// denotes speech. An unmuted microphone alone says nothing about it.
pub fn slack_observation(window: &Node) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut speaking, mut roster, mut own) = (Vec::new(), Vec::new(), Vec::new());
    window.walk(&mut |tile| {
        if !tile.dom_classes.iter().any(|c| c == "p-huddle_peer_tile") { return; }
        let Some(name) = [&tile.desc, &tile.title].into_iter().find_map(|text| {
            let rest = text.trim().strip_prefix("View ")?;
            rest.strip_suffix("'s profile").or_else(|| rest.strip_suffix("’s profile"))
                .map(str::trim).filter(|name| plausible_name(name))
        }).map(str::to_owned) else { return };
        let mut classes = HashSet::new();
        all_classes(tile, &mut classes);
        if classes.contains("flipped") && classes.contains("p-huddle_peer_tile__video") {
            if !own.contains(&name) { own.push(name); }
            return;
        }
        if !roster.contains(&name) { roster.push(name.clone()); }
        if classes.contains("p-huddle_peer_tile__overlay--active_speaker")
            && !classes.contains("p-huddle_peer_tile__name_overlay--muted") && !speaking.contains(&name) {
            speaking.push(name);
        }
    });
    roster.retain(|n| !own.contains(n));
    speaking.retain(|n| !own.contains(n));
    (speaking, roster, own)
}

/// Teams Desktop puts the speaking border on an unlabeled child of the
/// participant menu item. Keep that association local to the tile, including
/// when two borders are visible during a handoff.
pub fn teams_observation(window: &Node) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut speaking = Vec::new();
    let mut roster = Vec::new();
    let mut own = Vec::new();
    let marked = |n: &Node| n.dom_classes.iter().any(|c| c == TEAMS_MARKER);
    window.walk(&mut |n| {
        let label = if n.desc.is_empty() { &n.title } else { &n.desc };
        let tile = n.role == "AXMenuItem" && label.contains(", ")
            && (label.contains("Context menu is available") || label.contains("Has context menu")
                || label.contains("video is on") || label.contains("video is off"));
        if !tile && !marked(n) { return; }
        let is_self = label.starts_with("Myself ");
        let raw = label.split(',').nth(usize::from(is_self)).unwrap_or("").trim();
        let Some(name) = plausible_name(raw).then(|| raw.to_owned())
            .or_else(|| first_text(n)) else { return };
        let name = name.replace("(Guest)", "").replace("(Unverified)", "").trim().to_owned();
        if !plausible_name(&name) { return; }
        if is_self {
            if !own.contains(&name) { own.push(name); }
            return;
        }
        if !roster.contains(&name) { roster.push(name.clone()); }
        if (marked(n) || n.children.iter().any(&marked))
            && !label.split(',').any(|part| part.trim().eq_ignore_ascii_case("muted"))
            && !speaking.contains(&name) {
            speaking.push(name);
        }
    });
    (speaking, roster, own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(name: &str, flags: &[&str]) -> Node {
        Node {
            title: format!("View {name}'s profile"),
            dom_classes: vec!["p-huddle_peer_tile".into()],
            children: vec![Node {
                dom_classes: flags.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    const ACTIVE: &str = "p-huddle_peer_tile__overlay--active_speaker";

    #[test]
    fn slack_one_to_one_requires_a_speaking_marker_and_skips_own_video() {
        let me = peer("Alex Lee", &["flipped", "p-huddle_peer_tile__video", ACTIVE]);
        let other = peer("Robin Fox", &["p-huddle_peer_tile__name_overlay--unmuted"]);
        let mut grid = Node { children: vec![me, other], ..Default::default() };
        let (speaking, roster, own) = slack_observation(&grid);
        assert!(speaking.is_empty());
        assert_eq!(roster, ["Robin Fox"]);
        assert_eq!(own, ["Alex Lee"]);
        grid.children[1] = peer("Robin Fox", &[ACTIVE]);
        assert_eq!(slack_observation(&grid).0, ["Robin Fox"]);
    }

    #[test]
    fn slack_group_follows_handoffs_deduplicates_grid_and_preserves_overlap() {
        let first = peer("Taylor Day", &[ACTIVE]);
        let mut grid = Node {
            children: vec![first.clone(), first, peer("Sam Rivera", &[]),
                peer("Lee Park", &[ACTIVE, "p-huddle_peer_tile__name_overlay--muted"])],
            ..Default::default()
        };
        assert_eq!(slack_observation(&grid).0, ["Taylor Day"]);
        assert_eq!(slack_observation(&grid).1.len(), 3);
        grid.children[2] = peer("Sam Rivera", &[ACTIVE]);
        assert_eq!(slack_observation(&grid).0, ["Taylor Day", "Sam Rivera"]);
        grid.children.drain(..2);
        assert_eq!(slack_observation(&grid).0, ["Sam Rivera"]);
        grid.children[0].title = "More actions".into();
        assert!(slack_observation(&grid).0.is_empty());
    }

    fn small_tile(x: f64, y: f64) -> Tile {
        Tile { name: "Alex Morgan".into(), is_self: false, classes: HashSet::new(), area: 110.0 * 75.0, rect: [x, y, 110.0, 75.0] }
    }

    #[test]
    fn a_two_column_strip_of_small_tiles_is_cut_off() {
        let stage = [0.0, 0.0, 1500.0, 800.0];
        let tiles: Vec<Tile> = (0..5)
            .flat_map(|i| [small_tile(1270.0, 10.0 + 78.0 * i as f64), small_tile(1385.0, 10.0 + 78.0 * i as f64)])
            .collect();
        let region = without_tiles(stage, &tiles);
        assert!(region[0] + region[2] <= 1270.0 && region[2] > 1200.0, "{region:?}");
        assert_eq!((region[1], region[3]), (0.0, 800.0));
    }

    #[test]
    fn tiles_under_the_share_and_a_grazing_tile_are_handled() {
        let stage = [0.0, 0.0, 1000.0, 800.0];
        let row: Vec<Tile> = (0..4).map(|i| small_tile(20.0 + 120.0 * i as f64, 700.0)).collect();
        let r = without_tiles(stage, &row);
        assert!(r[1] + r[3] <= 700.0 && r[3] > 650.0, "{r:?}");
        assert_eq!(without_tiles(stage, &[small_tile(998.0, 100.0)]), stage);
        assert_eq!(without_tiles(stage, &[]), stage);
    }

    #[test]
    fn tiles_that_would_swallow_the_stage_are_ignored_as_misread() {
        let stage = [0.0, 0.0, 400.0, 300.0];
        let huge = Tile { name: "Alex Morgan".into(), is_self: false, classes: HashSet::new(), area: 1.0, rect: [20.0, 20.0, 360.0, 260.0] };
        assert_eq!(without_tiles(stage, &[huge]), stage);
    }

    #[test]
    fn small_tiles_count_as_tiles() {
        assert!(rect_ok(&[0.0, 0.0, 110.0, 75.0]));
        assert!(!rect_ok(&[0.0, 0.0, 40.0, 30.0]));
    }
    fn tile_at(rect: [f64; 4]) -> Tile {
        Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: rect[2] * rect[3], rect }
    }

    #[test]
    fn two_faces_filling_the_stage_are_not_a_presentation() {
        let stage = [100.0, 100.0, 700.0, 560.0];
        let tiles = [tile_at([110.0, 100.0, 680.0, 270.0]), tile_at([110.0, 380.0, 680.0, 270.0])];
        assert!(tile_coverage(stage, &tiles) > 0.9);
    }

    #[test]
    fn a_small_strip_of_tiles_beside_a_share_is_fine() {
        let stage = [0.0, 0.0, 1200.0, 700.0];
        let tiles = [tile_at([1020.0, 20.0, 160.0, 100.0]), tile_at([1020.0, 130.0, 160.0, 100.0])];
        assert!(tile_coverage(stage, &tiles) < 0.1);
    }

    use super::*;

    fn n(role: &str, value: &str, frame: Option<[f64; 4]>, classes: &[&str], kids: Vec<Node>) -> Node {
        Node {
            role: role.into(),
            value: value.into(),
            frame,
            dom_classes: classes.iter().map(|s| s.to_string()).collect(),
            children: kids,
            ..Default::default()
        }
    }

    /// A tile shaped like Meet's: a 420x340 box holding a name label and a status group.
    fn tile(x: f64, y: f64, name: &str, status: &[&str]) -> Node {
        let label = n("AXStaticText", name, Some([x + 8.0, y + 300.0, 90.0, 20.0]), &[], vec![]);
        let flag = n("AXGroup", "", Some([x + 380.0, y + 300.0, 20.0, 20.0]), status, vec![]);
        n("AXGroup", "", Some([x, y, 420.0, 340.0]), &["dkjMxf"], vec![label, flag])
    }

    fn page(tiles: Vec<Node>) -> Node {
        n("AXWebArea", "", Some([0.0, 0.0, 1700.0, 1200.0]), &[], tiles)
    }

    #[test]
    fn meet_pair_detects_a_larger_call_from_the_people_button() {
        let mut p = page(vec![n("AXButton", "Show everyone (2)", None, &[], vec![])]);
        assert!(!meet_has_group_count(&p));
        p.children[0].desc = "12 participants".into();
        assert!(meet_has_group_count(&p));
        p.children[0].role = "AXStaticText".into();
        assert!(!meet_has_group_count(&p));
    }

    #[test]
    fn meet_pair_ignores_post_call_ratings() {
        let p = page(vec![tile(50.0, 80.0, "Very bad", &[]), tile(510.0, 80.0, "Very good", &[])]);
        assert!(meet_tiles(&p).is_empty());
    }

    #[test]
    fn labels_that_are_not_people_are_dropped() {
        for ok in ["Ana Park", "Usman Nasir", "Dev", "Mary-Ann O'Neil", "Alex Morgan (You)"] {
            assert!(looks_like_a_name(&plain_name(ok)), "{ok}");
        }
        for bad in ["Copper cable upgrade", "Audio settings", "Turn on microphone", "More options", "Pin", "Presentation"] {
            assert!(!looks_like_a_name(bad), "{bad}");
        }
    }

    #[test]
    fn the_strip_of_people_is_cut_off_the_shared_area() {
        let tile = |x: f64, y: f64| Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: 0.0, rect: [x, y, 200.0, 120.0] };
        let stage = [0.0, 0.0, 1600.0, 1000.0];
        // a row of four tiles along the bottom, starting at y=860
        let row: Vec<Tile> = (0..4).map(|i| tile(210.0 * i as f64, 860.0)).collect();
        assert_eq!(without_tile_strip(stage, &row), [0.0, 0.0, 1600.0, 858.0]);
        // a full-height column down the right edge cuts the width only
        let column: Vec<Tile> = (0..5).map(|i| tile(1400.0, 100.0 + 200.0 * i as f64)).collect();
        assert_eq!(without_tile_strip(stage, &column), [0.0, 0.0, 1398.0, 1000.0]);
        // no strip: unchanged
        assert_eq!(without_tile_strip(stage, &[tile(300.0, 100.0), tile(600.0, 100.0)]), stage);
    }

    #[test]
    fn a_multi_column_grid_down_the_right_is_cut_by_width_not_height() {
        // A 30-person call in a wide window (rectangles from a live call): four columns of tiles
        // down the right, seven rows. Every row is "three or more", but it is a grid, not a strip.
        let cols = [629.0, 788.0, 947.0, 1106.0];
        let rows = [-1251.0, -1117.0, -983.0, -849.0, -715.0, -581.0, -447.0];
        let tiles: Vec<Tile> = rows
            .iter()
            .flat_map(|y| cols.iter().map(move |x| Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: 0.0, rect: [*x, *y, 147.0, 122.0] }))
            .collect();
        let stage = [-1113.0, -1251.0, 2365.0, 1059.0];
        let r = without_tile_strip(stage, &tiles);
        assert_eq!(r, [-1113.0, -1251.0, 1740.0, 1059.0], "only the grid is cut off; the whole slide height stays");
        // The same call in a narrower window: tiles move to two rows along the bottom.
        let narrow = [-1113.0, -1251.0, 1440.0, 1059.0];
        let strip: Vec<Tile> = [-452.0, -316.0]
            .iter()
            .flat_map(|y| (0..7).map(move |i| Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: 0.0, rect: [-1113.0 + 162.0 * i as f64, *y, 149.0, 124.0] }))
            .collect();
        let r = without_tile_strip(narrow, &strip);
        assert_eq!(r[2], 1440.0, "full width kept");
        assert_eq!(r[3], -454.0 + 1251.0, "cut above the first row");
    }

    #[test]
    fn the_clock_is_not_a_person() {
        assert!(!looks_like_a_name("PM"));
        assert!(!looks_like_a_name("4:03 PM"));
        assert!(!looks_like_a_name("AM"));
        assert!(looks_like_a_name("Pam Moore"));
    }

    #[test]
    fn meet_pair_keeps_the_video_behind_a_floating_preview() {
        let mut remote = tile(0.0, 0.0, "Ana Park", &["v5h6Xc"]);
        remote.frame = Some([0.0, 0.0, 1500.0, 900.0]);
        remote.children[0].frame = Some([8.0, 860.0, 100.0, 20.0]);
        let preview = tile(1000.0, 500.0, "Alex Morgan (You)", &[]);
        let tiles = meet_tiles(&page(vec![remote, preview]));
        assert_eq!(tiles.len(), 2);
        assert!(tiles[0].is_self);
        assert_eq!(tiles[1].name, "Ana Park");
        assert!(tiles[1].classes.contains("v5h6Xc"));
    }

    #[test]
    fn nested_preview_does_not_hide_the_remote_or_transfer_its_speaking_marker() {
        let mut remote = tile(0.0, 0.0, "Ana Park", &[]);
        remote.frame = Some([0.0, 0.0, 1500.0, 900.0]);
        remote.children[0].frame = Some([8.0, 860.0, 100.0, 20.0]);
        remote.children.push(tile(1000.0, 500.0, "Alex Morgan", &["v5h6Xc"]));
        let mut tree = page(vec![remote]);
        let tiles = meet_tiles(&tree);
        assert!(!tiles.iter().any(|t| t.is_self));
        let hidden = Some([0.,0.,1.,1.]);
        tree.children.push(n("AXStaticText", "Ana Park joined", hidden, &[], vec![]));
        assert!(!meet_tiles(&tree).iter().any(|t| t.is_self));
        let announcement = |label| n("AXGroup", "", hidden, &[], vec![n("AXStaticText", label, hidden, &[], vec![])]);
        tree.children.push(announcement("Ana Park joined"));
        assert!(meet_tiles(&tree)[0].is_self);
        tree.children.push(announcement("Alex Morgan joined"));
        assert!(!meet_tiles(&tree).iter().any(|t| t.is_self));
        assert_eq!(tiles.len(), 2);
        assert_eq!(MarkerTracker::default().observe(&tiles), vec!["Alex Morgan"]);
    }

    #[test]
    fn a_wrapper_around_the_whole_grid_is_not_a_tile() {
        fn text(v: &str, f: [f64; 4]) -> Node {
            Node { role: "AXStaticText".into(), value: v.into(), frame: Some(f), ..Default::default() }
        }
        fn boxed(f: [f64; 4], kids: Vec<Node>, classes: &[&str]) -> Node {
            Node { role: "AXGroup".into(), frame: Some(f), dom_classes: classes.iter().map(|c| c.to_string()).collect(), children: kids, ..Default::default() }
        }
        let a = boxed([0.0, 100.0, 300.0, 200.0], vec![text("Alex Morgan", [10.0, 270.0, 100.0, 20.0])], &["v5h6Xc"]);
        let b = boxed([320.0, 100.0, 300.0, 200.0], vec![text("Sam Lee", [330.0, 270.0, 80.0, 20.0])], &[]);
        // A wide wrapper holding both tiles, with a label that passed the name filter.
        let wrapper = boxed([0.0, 0.0, 640.0, 400.0], vec![text("Zed Holder", [10.0, 20.0, 80.0, 20.0]), a, b], &["wrapper"]);
        let page = boxed([0.0, 0.0, 700.0, 500.0], vec![wrapper], &[]);
        let names: Vec<String> = meet_tiles(&page).into_iter().map(|t| t.name).collect();
        assert!(names.contains(&"Alex Morgan".to_string()) && names.contains(&"Sam Lee".to_string()), "{names:?}");
        assert!(!names.contains(&"Zed Holder".to_string()), "container tile must be dropped: {names:?}");
    }

    #[test]
    fn two_tiles_down_the_side_of_a_one_to_one_are_a_column() {
        let t = |x: f64, y: f64| Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: 0.0, rect: [x, y, 350.0, 260.0] };
        let stage = [0.0, 0.0, 1850.0, 980.0];
        let r = without_tile_strip(stage, &[t(1480.0, 10.0), t(1480.0, 280.0)]);
        assert_eq!(r, [0.0, 0.0, 1478.0, 980.0]);
    }

    #[test]
    fn two_rows_along_the_bottom_never_cut_the_width() {
        // 13 people in two rows under a wide share: tiles reach the right edge, but they are rows.
        let tile = |x: f64, y: f64| Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: 0.0, rect: [x, y, 220.0, 130.0] };
        let stage = [0.0, 0.0, 1650.0, 1000.0];
        let mut tiles: Vec<Tile> = (0..7).map(|i| tile(230.0 * i as f64, 730.0)).collect();
        tiles.extend((0..6).map(|i| tile(230.0 * i as f64, 865.0)));
        let r = without_tile_strip(stage, &tiles);
        assert_eq!(r[2], 1650.0, "full width kept");
        assert_eq!(r[3], 728.0, "cut above the first row");
    }

    #[test]
    fn real_thirteen_person_layout_keeps_the_full_width() {
        // Rectangles from a live 13-person Meet call with a share: two rows of tiles under the share.
        let t = |x: f64, y: f64| Tile { name: "x".into(), is_self: false, classes: HashSet::new(), area: 0.0, rect: [x, y, 226.0, 130.0] };
        let stage = [-1167.0, -1247.0, 1652.0, 1053.0];
        let mut tiles: Vec<Tile> = [-1167.0, -929.0, -691.0, -453.0, -216.0, 22.0, 260.0].iter().map(|x| t(*x, -463.0)).collect();
        tiles.extend([-1167.0, -929.0, -691.0, -453.0, -216.0, 260.0].iter().map(|x| t(*x, -322.0)));
        let r = without_tile_strip(stage, &tiles);
        assert_eq!(r[2], stage[2], "width kept");
        assert_eq!(r[3], -465.0 - stage[1], "cut just above the first row of people");
    }

    #[test]
    fn finds_tiles_and_names() {
        let p = page(vec![tile(0.0, 0.0, "Ana Park", &["JHK7jb"]), tile(430.0, 0.0, "Ben Cho", &["JHK7jb"]), tile(860.0, 0.0, "Dev Patel", &["JHK7jb"])]);
        let names: Vec<String> = meet_tiles(&p).into_iter().map(|t| t.name).collect();
        assert_eq!(names, vec!["Ana Park", "Ben Cho", "Dev Patel"]);
    }

    #[test]
    fn repeated_interface_labels_are_not_names() {
        let mk = |x: f64, name: &str| {
            let mut t = tile(x, 0.0, name, &[]);
            t.children.push(n("AXStaticText", "Pin", Some([x + 8.0, 10.0, 30.0, 14.0]), &[], vec![]));
            t
        };
        let p = page(vec![mk(0.0, "Ana Park"), mk(430.0, "Ben Cho"), mk(860.0, "Dev Patel"), mk(1290.0, "Eli Stone")]);
        let names: Vec<String> = meet_tiles(&p).into_iter().map(|t| t.name).collect();
        assert!(!names.contains(&"Pin".to_string()));
        assert_eq!(names.len(), 4);
    }

    #[test]
    fn the_marker_on_a_wrapper_around_the_tile_still_counts() {
        // Meet wraps each tile in boxes of the same size; the speaking class sits on the outer one.
        let wrap = |x: f64, name: &str, mark: bool| {
            let inner = tile(x, 0.0, name, &["JHK7jb"]);
            let classes: &[&str] = if mark { &["v5h6Xc"] } else { &[] };
            n("AXGroup", "", Some([x, 0.0, 420.0, 340.0]), classes, vec![inner])
        };
        let p = page(vec![wrap(0.0, "Ana Park", false), wrap(430.0, "Cara Diaz", true), wrap(860.0, "Dev Patel", false)]);
        let mut t = MarkerTracker::default();
        assert_eq!(t.observe(&meet_tiles(&p)), vec!["Cara Diaz".to_string()]);
    }

    #[test]
    fn a_presenting_box_and_the_video_tile_are_one_person() {
        // The speaker's video tile and the big "Name (Presenting)" region both carry the marker.
        let video = tile(0.0, 0.0, "Cara Diaz", &["JHK7jb", "v5h6Xc"]);
        let mut big = tile(0.0, 400.0, "Cara Diaz (Presenting, annotating)", &["JHK7jb", "v5h6Xc"]);
        big.frame = Some([0.0, 400.0, 1200.0, 700.0]);
        for c in big.children.iter_mut() {
            if let Some(f) = c.frame.as_mut() {
                f[1] += 380.0;
            }
        }
        let p = page(vec![video, big, tile(430.0, 0.0, "Ana Park", &["JHK7jb"]), tile(860.0, 0.0, "Dev Patel", &["JHK7jb"])]);
        let tiles = meet_tiles(&p);
        assert_eq!(tiles.iter().filter(|t| t.name == "Cara Diaz").count(), 1);
        let mut t = MarkerTracker::default();
        assert_eq!(t.observe(&tiles), vec!["Cara Diaz".to_string()]);
    }

    #[test]
    fn self_tile_and_conflicting_known_markers_are_preserved() {
        let p = page(vec![
            tile(0.0, 0.0, "Alex Morgan (You, presenting)", &["v5h6Xc"]),
            tile(430.0, 0.0, "Ana Park", &["Oaajhc"]),
            tile(860.0, 0.0, "Ben Cho", &[]),
        ]);
        let tiles = meet_tiles(&p);
        assert!(tiles.iter().any(|t| t.name == "Alex Morgan" && t.is_self));
        assert_eq!(MarkerTracker::default().observe(&tiles), vec!["Alex Morgan", "Ana Park"]);
    }

    #[test]
    fn known_marker_names_the_speaker_at_once() {
        let p = page(vec![tile(0.0, 0.0, "Ana Park", &["JHK7jb"]), tile(430.0, 0.0, "Cara Diaz", &["JHK7jb", "v5h6Xc"]), tile(860.0, 0.0, "Dev Patel", &["JHK7jb"])]);
        let mut t = MarkerTracker::default();
        assert_eq!(t.observe(&meet_tiles(&p)), vec!["Cara Diaz".to_string()]);
    }

    #[test]
    fn learns_a_marker_that_moves_between_tiles() {
        let frame = |who: usize| {
            let mark = |i: usize| if i == who { vec!["JHK7jb", "xQzRt"] } else { vec!["JHK7jb"] };
            meet_tiles(&page(vec![tile(0.0, 0.0, "A One", &mark(0)), tile(430.0, 0.0, "B Two", &mark(1)), tile(860.0, 0.0, "C Three", &mark(2))]))
        };
        let mut t = MarkerTracker::default();
        assert!(t.observe(&frame(0)).is_empty(), "one tile is not enough to know");
        assert_eq!(t.observe(&frame(1)), vec!["B Two".to_string()]);
        assert_eq!(t.observe(&frame(2)), vec!["C Three".to_string()]);
        assert_eq!(t.observe(&frame(0)), vec!["A One".to_string()]);
    }

    #[test]
    fn a_class_stuck_on_one_tile_is_never_a_marker() {
        // e.g. something only the self tile has
        let frame = || meet_tiles(&page(vec![tile(0.0, 0.0, "A One", &["selfOnly"]), tile(430.0, 0.0, "B Two", &[]), tile(860.0, 0.0, "C Three", &[])]));
        let mut t = MarkerTracker::default();
        for _ in 0..20 {
            assert!(t.observe(&frame()).is_empty());
        }
    }

    #[test]
    fn nobody_marked_means_nobody_speaking() {
        let p = page(vec![tile(0.0, 0.0, "A One", &[]), tile(430.0, 0.0, "B Two", &[])]);
        assert!(MarkerTracker::default().observe(&meet_tiles(&p)).is_empty());
    }

    #[test]
    fn zoom_webinar_requires_one_unambiguous_presenter_tile() {
        let mut w = Node { title: "Zoom Webinar".into(), id: "zm.meeting.window.main".into(),
            children: vec![Node {role:"AXUnknown".into(),desc:"Share content".into(),..Default::default()},
            Node {role:"AXTabGroup".into(),desc:"Dana, Computer audio unmuted, Video on".into(),
            children:vec![Node {role:"AXButton".into(),desc:"Dana".into(),..Default::default()}],..Default::default()}],
            ..Default::default() };
        assert_eq!(webinar_candidate(&w).as_deref(),Some("Dana"));
        assert!(zoom_speaking(&w).is_empty());
        w.children.push(w.children[1].clone());
        assert!(webinar_candidate(&w).is_none());
        w.children.pop();
        w.truncated = true;
        assert!(webinar_candidate(&w).is_none());
        w.truncated = false;
        w.children[1].desc = "Dana, Computer audio muted, Video on".into();
        assert!(webinar_candidate(&w).is_none());
    }

    #[test]
    fn zoom_reads_the_active_speaker_description() {
        let mk = |d: &str| Node { role: "AXTabGroup".into(), desc: d.into(), ..Default::default() };
        let w = Node {
            role: "AXWindow".into(),
            children: vec![mk("Dana Lee, Computer audio unmuted, Video off, active speaker"), mk("Sam Ito, Computer audio muted, Video off"), mk("Priya (me), Computer audio unmuted")],
            ..Default::default()
        };
        assert_eq!(zoom_speaking(&w), vec!["Dana Lee".to_string()]);
    }

    #[test]
    fn teams_matches_blank_border_to_its_own_tile_and_excludes_muted_and_self() {
        let tile = |name: &str, active: bool| Node {
            role: "AXMenuItem".into(),
            desc: format!("{name}, Context menu is available"),
            children: if active {
                vec![Node { dom_classes: vec![TEAMS_MARKER.into()], ..Default::default() }]
            } else { vec![] },
            ..Default::default()
        };
        let mut w = Node { children: vec![
            tile("Myself video, Alex Rivera, Unmuted", true),
            tile("Taylor (Guest), video is on", true),
            tile("Morgan, muted", true),
            tile("Casey", false),
        ], ..Default::default() };
        let (speaking, roster, own) = teams_observation(&w);
        assert_eq!(speaking, ["Taylor"]);
        assert_eq!(roster, ["Taylor", "Morgan", "Casey"]);
        assert_eq!(own, ["Alex Rivera"]);
        w.children[3] = tile("Casey", true);
        assert_eq!(teams_observation(&w).0, ["Taylor", "Casey"]);
        w.children[1].children.clear();
        assert_eq!(teams_observation(&w).0, ["Casey"]);
    }

    #[test]
    fn teams_reads_the_speaking_class() {
        let tile = Node {
            role: "AXGroup".into(),
            dom_classes: vec!["vdi-frame-occlusion".into()],
            desc: "Alex Rivera (Guest), Unmuted, Video off".into(),
            ..Default::default()
        };
        let w = Node { role: "AXWindow".into(), children: vec![tile], ..Default::default() };
        assert_eq!(teams_observation(&w).0, vec!["Alex Rivera".to_string()]);
    }
}
