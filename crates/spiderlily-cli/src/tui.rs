//! Claude Code-style interactive terminal UI (ratatui + crossterm).
//!
//! Terminal-native: no background colors are set anywhere, so the TUI
//! inherits the user's terminal theme. Accents are crimson (`#E63946`),
//! text is warm white, and chrome is dim dark-gray.

use std::io::{self, Stdout};
use std::time::Instant;

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers, MouseEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};
use spiderlily_core::{Engine, Response, SAFETY_PRIORITY_MIN, SessionMemory};

// ---------------------------------------------------------------------------
// WARL-derived palette: stark, cold, desaturated. `▌` sigil titles,
// uppercase labels, dotted-leader readouts, square frames. Semantic accents
// only: moss = hit, amber = escalate/warn, blood = err/safety.
// ---------------------------------------------------------------------------

/// Brand text — ash white.
pub const BRAND: Color = Color::Rgb(196, 196, 196);
/// Cold steel-cyan accent (primary).
pub const ACCENT: Color = Color::Rgb(111, 143, 143);
/// Readable concrete grey.
pub const MUTED: Color = Color::Rgb(133, 138, 145);
/// Separators / low-priority detail.
pub const GHOST: Color = Color::Rgb(76, 80, 86);
/// Steel structure (borders).
pub const FRAME: Color = Color::Rgb(92, 97, 104);
/// Dull moss — success / hits.
pub const OK: Color = Color::Rgb(124, 138, 102);
/// Oxidized amber — escalations / warnings / spinner.
pub const WARN: Color = Color::Rgb(168, 121, 74);
/// Muted blood — errors / safety.
pub const ERR: Color = Color::Rgb(154, 74, 74);
/// Ash — user prompt marker.
pub const USER: Color = Color::Rgb(166, 166, 166);

fn accent(s: Color) -> Style {
    Style::default().fg(s).add_modifier(Modifier::BOLD)
}
fn accent_s() -> Style {
    Style::default().fg(ACCENT)
}
fn muted_s() -> Style {
    Style::default().fg(MUTED)
}
fn ghost_s() -> Style {
    Style::default().fg(GHOST)
}
fn frame_s() -> Style {
    Style::default().fg(FRAME)
}
fn ok_s() -> Style {
    Style::default().fg(OK)
}
fn warn_s() -> Style {
    Style::default().fg(WARN)
}
fn err_s() -> Style {
    Style::default().fg(ERR)
}
fn user_s() -> Style {
    Style::default().fg(USER)
}
fn dim() -> Style {
    ghost_s()
}

/// `KEY .......... value` — dotted-leader technical readout.
fn leader(key: &str, value: &str, width: usize) -> Line<'static> {
    let k = key.to_uppercase();
    let pad = width.saturating_sub(k.chars().count() + value.chars().count() + 3).max(3);
    let dots: String = ".".repeat(pad.min(40));
    Line::from(vec![
        Span::styled(k, muted_s()),
        Span::styled(format!(" {} ", dots), ghost_s()),
        Span::styled(value.to_string(), accent_s()),
    ])
}

/// Pack the TUI session was started (or reloaded) with.
#[derive(Debug, Clone)]
pub struct PackMeta {
    pub label: String,
    /// Filesystem path the pack was loaded from, if any (`None` = built-in
    /// default pack). The live engine is the source of truth; JSON text is
    /// not retained so compiled `.lily` packs work the same as JSON.
    pub source: Option<String>,
}

/// Slash command parsed from a `/…` input line.
#[derive(Debug, Clone, PartialEq)]
pub enum Slash {
    Help,
    Reset,
    Slots,
    Rules(Option<String>),
    Threshold(String),
    Load(String),
    Exit,
    Unknown(String),
}

/// Parse a `/command [args]` line. Returns `None` for non-slash input.
pub fn parse_slash(input: &str) -> Option<Slash> {
    let rest = input.strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next().unwrap_or("").trim().to_string();
    let slash = match cmd.as_str() {
        "help" => Slash::Help,
        "reset" => Slash::Reset,
        "slots" => Slash::Slots,
        "exit" | "quit" | "bye" => Slash::Exit,
        "rules" => Slash::Rules(if arg.is_empty() { None } else { Some(arg) }),
        "threshold" => Slash::Threshold(arg),
        "load" => Slash::Load(arg),
        "" => Slash::Unknown(String::new()),
        other => Slash::Unknown(other.to_string()),
    };
    Some(slash)
}

/// Shorten a pack label to `max_chars` display cells: drops a trailing
/// ` (...)` qualifier first, then hard-truncates with `…`.
pub fn short_pack_label(label: &str, max_chars: usize) -> String {
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    if let Some((base, _)) = label.split_once(" (") {
        if base.chars().count() <= max_chars {
            return base.to_string();
        }
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut s: String = label.chars().take(max_chars.saturating_sub(1)).collect();
    s.push('\u{2026}');
    s
}

/// Compact, expressive header: a crimson lily mark beside the wordmark, a
/// single status line (pack · rules · loaded time). Replaces the old box and
/// the broken multi-line glyph.
/// WARL-styled centered welcome block: a 7-row blocky "SPIDERLILY" logo, a
/// `▌` sigil command hint, and dotted-leader readouts (pack/rules/loaded/engine).
/// `width` centers each line (0 = left-align).
pub fn welcome_lines(version: &str, pack_label: &str, rule_count: usize, load_ms: f64, width: usize) -> Vec<Line<'static>> {
    let ver = format!("v{version}");
    let logo = logo_lines(width);
    let hint = "▌ /help for commands · /rules [filter] · /threshold 0.0–1.0 · /exit";
    let pack = leader("pack", &short_pack_label(pack_label, 40), 54);
    let rules = leader("rules", &format!("{rule_count}"), 54);
    let loaded = leader("loaded", &format!("{load_ms:.1} ms"), 54);
    let engine = leader("engine", "deterministic · rule-based", 54);
    let ctx = format!("{ver} · deterministic · {rule_count} rules");

    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from("".to_string()));
    for row in &logo {
        lines.push(row.clone());
    }
    lines.push(Line::from("".to_string()));
    lines.push(centered_line(hint, ghost_s(), width));
    lines.push(Line::from("".to_string()));
    for l in [pack, rules, loaded, engine] {
        lines.push(centered_line_line(&l, width));
    }
    lines.push(Line::from("".to_string()));
    lines.push(centered_line(&ctx, dim(), width));
    lines.push(Line::from("".to_string()));
    lines
}

/// A 7-row x 5-col blocky "SPIDERLILY" logo, centered to `width`.
pub fn logo_lines(width: usize) -> Vec<Line<'static>> {
    fn glyph(ch: char) -> [u8; 7] {
        match ch {
            'S' => [0b01110, 0b11000, 0b10000, 0b01110, 0b00001, 0b00011, 0b11110],
            'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
            'I' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111],
            'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
            'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
            'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b10000],
            'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
            'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
            _ => [0; 7],
        }
    }
    let word = "SPIDERLILY";
    let cols = word.len() * 5 + (word.len() - 1);
    let mut out: Vec<Line<'static>> = Vec::new();
    for row in 0..7 {
        let mut line: Vec<char> = Vec::with_capacity(cols);
        for (i, ch) in word.chars().enumerate() {
            let g = glyph(ch);
            for bit in 0..5 {
                line.push(if (g[row] >> (4 - bit)) & 1 == 1 { '█' } else { ' ' });
            }
            if i < word.len() - 1 {
                line.push(' ');
            }
        }
        let row_s: String = line.iter().collect();
        out.push(centered_line(&row_s, accent(ACCENT), width));
    }
    out
}

/// Center a plain-text line within `width` cells.
fn centered_line(text: &str, style: Style, width: usize) -> Line<'static> {
    let tw = text.chars().count();
    let pad = if tw < width { width - tw } else { 0 };
    let left = pad / 2;
    Line::from(vec![
        Span::raw(" ".repeat(left)),
        Span::styled(text.to_string(), style),
    ])
}

/// Center a pre-styled [`Line`] within `width` cells (padding the left only).
fn centered_line_line(line: &Line<'static>, width: usize) -> Line<'static> {
    let w = line.width();
    let pad = if w < width { width - w } else { 0 };
    let left = pad / 2;
    let mut spans = line.spans.clone();
    spans.insert(0, Span::raw(" ".repeat(left)));
    Line::from(spans)
}

/// Human latency: `2µs`, `34µs`, `1.2ms`.
pub fn fmt_latency(us: u128) -> String {
    if us >= 1000 {
        format!("{:.1}ms", us as f64 / 1000.0)
    } else {
        format!("{us}µs")
    }
}

/// Metadata pill under each bot reply: a color-coded status badge + rule +
/// latency + confidence. Safety = crimson, escalated = amber, normal = teal.
pub fn pill_line(resp: &Response, priority: Option<i32>) -> Line<'static> {
    let lat = fmt_latency(resp.latency_us);
    if resp.escalate {
        return Line::from(vec![
            Span::styled("▌ ", warn_s()),
            Span::styled("escalated ", warn_s()),
            Span::styled(format!("· {lat} · below threshold"), dim()),
        ]);
    }
    let rule = resp.rule_id.as_deref().unwrap_or("-");
    if priority.is_some_and(|p| p >= SAFETY_PRIORITY_MIN) {
        Line::from(vec![
            Span::styled("▌ SAFETY ", err_s()),
            Span::styled(format!("{rule} · {lat}"), dim()),
        ])
    } else {
        Line::from(vec![
            Span::styled("▌ ", ok_s()),
            Span::styled(format!("{rule}"), ok_s()),
            Span::styled(format!(" · {lat} · conf {:.2}", resp.confidence), dim()),
        ])
    }
}

/// Word-wrap a [`Line`] to `width` display cells, preserving span styles.
/// Overlong words are hard-split. Never returns an empty vec.
pub fn wrap_line(line: &Line, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![Line::from("")];
    }
    // Flatten into (char, style) runs.
    let mut chars: Vec<(char, Style)> = Vec::new();
    for span in &line.spans {
        for ch in span.content.chars() {
            chars.push((ch, span.style));
        }
    }
    if chars.is_empty() {
        return vec![Line::from("")];
    }
    let cell_width = |ch: char| {
        if ch == '\u{276F}' || ch == '\u{25CF}' || ch == '\u{25CB}' || ch == '\u{25B2}' || ch == '\u{25CB}' {
            1
        } else {
            unicode_width(ch)
        }
    };
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<(char, Style)> = Vec::new();
    let mut cur_w = 0usize;
    let mut idx = 0;
    while idx < chars.len() {
        // Find next word (or whitespace run) starting at idx.
        let mut end = idx;
        if chars[idx].0 == ' ' {
            while end < chars.len() && chars[end].0 == ' ' {
                end += 1;
            }
        } else {
            while end < chars.len() && chars[end].0 != ' ' {
                end += 1;
            }
        }
        let word = &chars[idx..end];
        let word_w: usize = word.iter().map(|(c, _)| cell_width(*c)).sum();
        if cur_w + word_w <= width || cur.is_empty() {
            // Fits (or line is empty: take at least a slice of the word).
            if cur_w + word_w <= width {
                cur.extend_from_slice(word);
                cur_w += word_w;
                idx = end;
            } else {
                // Single overlong word: hard-split to fill the line.
                let mut take = 0;
                let mut w = 0;
                while take < word.len() && w + cell_width(word[take].0) <= width {
                    w += cell_width(word[take].0);
                    take += 1;
                }
                let take = take.max(1);
                cur.extend_from_slice(&word[..take]);
                cur_w += word.iter().take(take).map(|(c, _)| cell_width(*c)).sum::<usize>();
                idx += take;
            }
        } else {
            out.push(runs_to_line(&cur));
            cur = Vec::new();
            cur_w = 0;
            // Skip leading spaces on continuation lines.
            if chars[idx].0 == ' ' {
                idx = end;
            }
        }
    }
    out.push(runs_to_line(&cur));
    out
}

fn runs_to_line(runs: &[(char, Style)]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (ch, style) in runs {
        let s = ch.to_string();
        match spans.last_mut() {
            Some(last) if last.style == *style => {
                let mut content = std::mem::take(&mut last.content).into_owned();
                content.push_str(&s);
                last.content = content.into();
            }
            _ => spans.push(Span::styled(s, *style)),
        }
    }
    Line::from(spans)
}

/// Display-cell width of one char (CJK wide chars count 2).
fn unicode_width(ch: char) -> usize {
    let cp = ch as u32;
    if (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0x303E).contains(&cp)
        || (0x3041..=0x33FF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE30..=0xFE4F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
        || (0x20000..=0x3FFFD).contains(&cp)
    {
        2
    } else {
        1
    }
}

/// Right half of the footer status bar (`p50_us=None` before the first turn).
pub fn status_right(turns: usize, escalated: usize, slots: usize, p50_us: Option<u128>) -> String {
    let p50 = match p50_us {
        Some(us) => fmt_latency(us),
        None => "—".to_string(),
    };
    format!("turns: {turns} │ escalated: {escalated} │ slots: {slots} │ p50: {p50}")
}

/// Display width in terminal cells (our chrome is all width-1 glyphs).
fn dw(s: &str) -> usize {
    s.chars().map(unicode_width).sum()
}

fn truncate_end(s: &str, max_w: usize) -> String {
    if dw(s) <= max_w {
        return s.to_string();
    }
    if max_w == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max_w.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// Full footer line, right-aligned within `width` cells. Degrades in tiers
/// on narrow terminals (label qualifier, then threshold segment, then the
/// label itself) so the stats half is never clipped.
#[allow(clippy::too_many_arguments)]
pub fn footer_line(
    pack_label: &str,
    rule_count: usize,
    threshold: f32,
    turns: usize,
    escalated: usize,
    slots: usize,
    p50_us: Option<u128>,
    width: usize,
) -> Line<'static> {
    let mut right = status_right(turns, escalated, slots, p50_us);
    if dw(&right) > width {
        right = truncate_end(&right, width);
    }
    let right_w = dw(&right);
    let avail = width.saturating_sub(right_w + 1);
    let thr = format!("{threshold:.2}");
    let base = pack_label.split_once(" (").map(|(b, _)| b).unwrap_or(pack_label);
    let tiers = [
        format!("pack: {pack_label} ({rule_count} rules) \u{2502} threshold: {thr}"),
        format!("pack: {base} ({rule_count} rules) \u{2502} threshold: {thr}"),
        format!("pack: {base} ({rule_count} rules)"),
    ];
    let mut left = String::new();
    for cand in tiers {
        if dw(&cand) <= avail {
            left = cand;
            break;
        }
    }
    if left.is_empty() {
        let fixed = format!("pack:  ({rule_count} rules)").len();
        let lbl = short_pack_label(pack_label, avail.saturating_sub(fixed).clamp(1, 64));
        left = truncate_end(&format!("pack: {lbl} ({rule_count} rules)"), avail);
    }
    let left_w = dw(&left);
    let gap = width.saturating_sub(left_w + right_w);
    Line::from(vec![
        Span::styled(left, dim()),
        Span::raw(" ".repeat(gap)),
        Span::styled(right, dim()),
    ])
}

const KNOWN_COMMANDS: &[&str] = &["help", "reset", "slots", "rules", "threshold", "load", "exit"];

/// Slash-command completions for the hint line.
#[allow(dead_code)]
pub fn slash_hints(input: &str) -> Vec<&'static str> {
    let prefix = input.strip_prefix('/').unwrap_or(input);
    KNOWN_COMMANDS.iter().filter(|c| c.starts_with(prefix)).copied().collect()
}

pub struct App {
    engine: Engine,
    seed: Option<u64>,
    pack_label: String,
    pack_source: Option<String>,
    upstream_url: Option<String>,
    upstream_key: Option<String>,
    rule_index: Vec<(String, String)>,
    session: SessionMemory,
    history: Vec<Line<'static>>,
    scroll: usize,
    input: String,
    cursor: usize, // char index into `input`
    cmd_history: Vec<String>,
    hist_idx: Option<usize>,
    draft: String,
    latencies: Vec<u128>,
    turns: usize,
    escalated: usize,
    exit_requested: bool,
    version: &'static str,
    load_ms: f64,
    last_wrapped_len: usize,
    last_view_h: usize,
    /// Spinner state for the (synchronous) upstream-forwarding step.
    spinner_frame: u8,
    upstream_busy: bool,
}

impl App {
    pub fn new(
        engine: Engine,
        seed: Option<u64>,
        pack_label: String,
        pack_source: Option<String>,
        version: &'static str,
        load_ms: f64,
    ) -> Self {
        let rule_index = engine.rules_summary();
        Self {
            engine,
            seed,
            pack_label,
            pack_source,
            upstream_url: None,
            upstream_key: None,
            rule_index,
            session: SessionMemory::new(),
            history: Vec::new(),
            scroll: 0,
            input: String::new(),
            cursor: 0,
            cmd_history: Vec::new(),
            hist_idx: None,
            draft: String::new(),
            latencies: Vec::new(),
            turns: 0,
            escalated: 0,
            exit_requested: false,
            version,
            load_ms,
            last_wrapped_len: 0,
            last_view_h: 0,
            spinner_frame: 0,
            upstream_busy: false,
        }
    }

    /// Upstream server for escalated turns (`--upstream-url` / env).
    pub fn set_upstream(&mut self, url: Option<String>, key: Option<String>) {
        self.upstream_url = url.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
        self.upstream_key = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    }

    fn push(&mut self, line: Line<'static>) {
        self.push_all(vec![line]);
    }

    fn push_all(&mut self, lines: Vec<Line<'static>>) {
        let n = lines.len();
        self.history.extend(lines);
        if self.history.len() > 5000 {
            let drop = self.history.len() - 5000;
            self.history.drain(..drop);
            self.scroll = self.scroll.saturating_sub(drop);
        }
        if self.scroll > 0 {
            self.scroll += n; // hold reading position
        }
    }

    fn push_dim(&mut self, text: &str) {
        self.push(Line::from(vec![Span::styled(text.to_string(), dim())]));
    }

    pub(crate) fn insert_char(&mut self, ch: char) {
        let byte: usize = self.input.chars().take(self.cursor).map(|c| c.len_utf8()).sum();
        self.input.insert(byte, ch);
        self.cursor += 1;
    }

    pub(crate) fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let byte: usize = self.input.chars().take(self.cursor - 1).map(|c| c.len_utf8()).sum();
        let len = self.input[byte..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
        self.input.drain(byte..byte + len);
        self.cursor -= 1;
    }

    pub(crate) fn delete_char(&mut self) {
        let byte: usize = self.input.chars().take(self.cursor).map(|c| c.len_utf8()).sum();
        let len = self.input[byte..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
        if len > 0 {
            self.input.drain(byte..byte + len);
        }
    }

    pub(crate) fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub(crate) fn move_right(&mut self) {
        let n = self.input.chars().count();
        if self.cursor < n {
            self.cursor += 1;
        }
    }

    pub(crate) fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    pub(crate) fn history_prev(&mut self) {
        if self.cmd_history.is_empty() {
            return;
        }
        match self.hist_idx {
            None => {
                self.draft = self.input.clone();
                self.hist_idx = Some(self.cmd_history.len() - 1);
            }
            Some(0) => {}
            Some(i) => self.hist_idx = Some(i - 1),
        }
        if let Some(i) = self.hist_idx {
            self.input = self.cmd_history[i].clone();
            self.move_end();
        }
    }

    pub(crate) fn history_next(&mut self) {
        match self.hist_idx {
            None => {}
            Some(i) if i + 1 >= self.cmd_history.len() => {
                self.hist_idx = None;
                self.input = std::mem::take(&mut self.draft);
                self.move_end();
            }
            Some(i) => {
                self.hist_idx = Some(i + 1);
                self.input = self.cmd_history[i + 1].clone();
                self.move_end();
            }
        }
    }

    fn submit(&mut self) {
        let text = std::mem::take(&mut self.input).trim().to_string();
        self.cursor = 0;
        self.hist_idx = None;
        self.draft.clear();
        if text.is_empty() {
            return;
        }
        self.cmd_history.push(text.clone());
        if let Some(cmd) = parse_slash(&text) {
            self.push(Line::from(vec![
                Span::styled("▌ ".to_string(), user_s()),
                Span::styled(text, accent(ACCENT)),
            ]));
            self.handle_slash(cmd);
            return;
        }
        // User turn: teal marker + warm-white text.
        self.push(Line::from(vec![
            Span::styled("▌ you  ", user_s()),
            Span::styled(text.clone(), Style::default().fg(BRAND)),
        ]));
        let resp = self.engine.respond(&mut self.session, &text);
        self.turns += 1;
        self.latencies.push(resp.latency_us);
        if resp.escalate {
            self.escalated += 1;
        }
        let priority = resp.rule_id.as_deref().and_then(|id| self.engine.rule_priority(id));
        match &resp.reply {
            Some(reply) => {
                self.push(Line::from(vec![
                    Span::styled("▌ lily  ", accent_s()),
                    Span::styled(format!("{reply}"), Style::default().fg(BRAND)),
                ]));
                self.push(pill_line(&resp, priority));
            }
            None => {
                self.upstream_busy = true;
                let forwarded = self.forward_turn(&text);
                self.upstream_busy = false;
                match forwarded {
                    Some(Ok((reply, fwd_us))) => {
                        self.push(Line::from(vec![
                            Span::styled("▌ lily  ", accent_s()),
                            Span::styled(format!("{reply}"), Style::default().fg(BRAND)),
                        ]));
                        self.push(Line::from(vec![
                            Span::styled("  ↑ ".to_string(), warn_s()),
                            Span::styled(
                                format!("forwarded via upstream · {}", fmt_latency(fwd_us)),
                                dim(),
                            ),
                        ]));
                    }
                    Some(Err(err)) => {
                        self.push(Line::from(vec![Span::styled(
                            "  (escalated: no confident rule matched)",
                            warn_s(),
                        )]));
                        self.push(pill_line(&resp, priority));
                        self.push(Line::from(vec![Span::styled(
                            format!("  upstream forward failed: {err}"),
                            err_s(),
                        )]));
                    }
                    None => {
                        self.push(Line::from(vec![Span::styled(
                            "  (escalated: no confident rule matched)",
                            warn_s(),
                        )]));
                        self.push(pill_line(&resp, priority));
                    }
                }
            }
        }
        self.push(Line::from(""));
    }

    /// Forward one escalated turn to the configured upstream, if any.
    /// Returns `None` when no upstream URL is set. Latency covers the HTTP
    /// round-trip only (local scoring latency is in the pill already).
    fn forward_turn(&self, text: &str) -> Option<Result<(String, u128), String>> {
        let url = self.upstream_url.as_deref().filter(|u| !u.trim().is_empty())?;
        let started = Instant::now();
        let reply = crate::cloud::forward_chat_blocking(url, self.upstream_key.as_deref(), text);
        let us = started.elapsed().as_micros();
        Some(reply.map(|r| (r, us)))
    }

    /// Hot-load a pack from `path` (JSON or compiled `.lily`, sniffed via
    /// [`Engine::from_file`]), keeping the current threshold/seed.
    fn load_from_file(&mut self, path: &str) -> Result<usize, String> {
        let started = Instant::now();
        let engine = Engine::from_file(std::path::Path::new(path))
            .map_err(|e| format!("cannot load pack: {e}"))?
            .with_threshold(self.engine.threshold())
            .with_seed(self.seed);
        let ms = (started.elapsed().as_secs_f64() * 1000.0).round() as usize;
        self.rule_index = engine.rules_summary();
        let count = engine.rule_count();
        self.engine = engine;
        self.pack_source = Some(path.to_string());
        self.session = SessionMemory::new();
        let _ = count;
        Ok(ms)
    }

    fn handle_slash(&mut self, cmd: Slash) {
        match cmd {
            Slash::Help => {
                self.push_dim("  commands:");
                for (name, desc) in [
                    ("/help", "show this help"),
                    ("/reset", "clear chat history & session memory"),
                    ("/slots", "show session slots & active topic"),
                    ("/rules [filter]", "list rule ids & domains"),
                    ("/threshold <0.0-1.0>", "adjust escalation threshold live"),
                    ("/load <path.json|.lily>", "hot-load a different rule pack"),
                    ("/exit", "quit (Ctrl+C / Ctrl+D work too)"),
                ] {
                    self.push(Line::from(vec![
                        Span::styled(format!("  {name:<22}"), accent_s()),
                        Span::styled(desc.to_string(), dim()),
                    ]));
                }
                self.push_dim("  keys: ←/→/Home/End edit · ↑/↓ history · PgUp/PgDn scroll · mouse wheel scrolls");
            }
            Slash::Reset => {
                self.session = SessionMemory::new();
                self.history.clear();
                self.scroll = 0;
                self.push_welcome();
                self.push_dim("  (session cleared)");
            }
            Slash::Slots => {
                let mut slots: Vec<(String, String)> = self
                    .session
                    .slots
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                slots.sort_by(|a, b| a.0.cmp(&b.0));
                let topic = self.session.active_topic.clone();
                if slots.is_empty() {
                    self.push_dim("  (no slots set)");
                } else {
                    for (k, v) in &slots {
                        self.push(Line::from(vec![
                            Span::styled(format!("  {k} = "), dim()),
                            Span::styled(v.clone(), Style::default().fg(BRAND)),
                        ]));
                    }
                }
                self.push(Line::from(vec![
                    Span::styled("  topic: ".to_string(), dim()),
                    Span::styled(
                        topic.unwrap_or_else(|| "(none)".to_string()),
                        Style::default().fg(BRAND),
                    ),
                ]));
            }
            Slash::Rules(filter) => {
                let needle = filter.as_deref().unwrap_or("").to_ascii_lowercase();
                let shown: Vec<(String, String)> = self
                    .rule_index
                    .iter()
                    .filter(|(id, domain)| {
                        needle.is_empty()
                            || id.to_ascii_lowercase().contains(&needle)
                            || domain.to_ascii_lowercase().contains(&needle)
                    })
                    .take(30)
                    .cloned()
                    .collect();
                let n_shown = shown.len();
                let total = self.rule_index.len();
                if shown.is_empty() {
                    self.push_dim("  (no rules match that filter)");
                } else {
                    for (id, domain) in shown {
                        self.push(Line::from(vec![
                            Span::styled(format!("  {id}"), Style::default().fg(BRAND)),
                            Span::styled(format!("  ({domain})"), dim()),
                        ]));
                    }
                }
                self.push_dim(&format!("  {n_shown}/{total} rules"));
            }
            Slash::Threshold(arg) => match arg.parse::<f32>() {
                Ok(t) if t.is_finite() && (0.0..=1.0).contains(&t) => {
                    // Threshold is engine state, not pack data: apply it to a
                    // clone directly (no reload, works for `.lily` packs too).
                    self.engine = self.engine.clone().with_threshold(t).with_seed(self.seed);
                    self.rule_index = self.engine.rules_summary();
                    self.push_dim(&format!("  threshold → {t:.2}"));
                }
                _ => self.push(Line::from(vec![Span::styled(
                    "  usage: /threshold <0.0-1.0>".to_string(),
                    err_s(),
                )])),
            },
            Slash::Load(path) => {
                if path.is_empty() {
                    self.push(Line::from(vec![Span::styled(
                        "  usage: /load <path.json|.lily>".to_string(),
                        err_s(),
                    )]));
                    return;
                }
                let label = std::path::Path::new(&path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or(path.clone());
                match self.load_from_file(&path) {
                    Ok(ms) => {
                        self.pack_label = label.clone();
                        self.push(Line::from(vec![Span::styled(
                            format!("  loaded {label} ({} rules) in {ms} ms — session reset", self.engine.rule_count()),
                            ok_s(),
                        )]))
                    }
                    Err(msg) => self.push(Line::from(vec![Span::styled(
                        format!("  {msg}"),
                        err_s(),
                    )])),
                }
            }
            Slash::Exit => {
                self.exit_requested = true;
            }
            Slash::Unknown(other) => {
                if other.is_empty() {
                    self.push_dim("  (type /help for commands)");
                } else {
                    self.push(Line::from(vec![Span::styled(
                        format!("  unknown command: /{other} (try /help)"),
                        err_s(),
                    )]));
                }
            }
        }
    }

    fn push_welcome(&mut self) {
        // The centered welcome screen is rendered live in `draw_welcome`; keep
        // the history empty until the first user turn so it isn't duplicated.
        self.history.clear();
        self.scroll = 0;
    }

    fn wrapped_history(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        for line in &self.history {
            out.extend(wrap_line(line, width.max(1)));
        }
        out
    }

    fn p50(&self) -> Option<u128> {
        if self.latencies.is_empty() {
            return None;
        }
        let mut sorted = self.latencies.clone();
        sorted.sort_unstable();
        Some(sorted[(sorted.len() - 1) / 2])
    }
}

#[derive(Clone, Copy)]
enum Action {
    Continue,
    Quit,
}

fn restore_terminal() -> io::Result<()> {
    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture)?;
    Ok(())
}

struct TuiGuard;

impl Drop for TuiGuard {
    fn drop(&mut self) {
        let _ = restore_terminal();
    }
}

fn on_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Action {
    match (code, mods) {
        (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => return Action::Quit,
        (KeyCode::Char('d'), m) if m.contains(KeyModifiers::CONTROL) => {
            if app.input.is_empty() {
                return Action::Quit;
            }
            return Action::Continue;
        }
        _ => {}
    }
    match code {
        KeyCode::Enter => app.submit(),
        KeyCode::Backspace => app.backspace(),
        KeyCode::Delete => app.delete_char(),
        KeyCode::Left => app.move_left(),
        KeyCode::Right => app.move_right(),
        KeyCode::Home => app.move_home(),
        KeyCode::End => app.move_end(),
        KeyCode::Up => app.history_prev(),
        KeyCode::Down => app.history_next(),
        KeyCode::PageUp => {
            app.scroll = (app.scroll + app.last_view_h.max(1) / 2).min(app.last_wrapped_len);
        }
        KeyCode::PageDown => {
            app.scroll = app.scroll.saturating_sub(app.last_view_h.max(1) / 2);
        }
        KeyCode::Esc => {
            app.input.clear();
            app.cursor = 0;
        }
        KeyCode::Char(ch) => app.insert_char(ch),
        _ => {}
    }
    Action::Continue
}

fn draw(frame: &mut ratatui::Frame, app: &mut App) {
    let area = frame.area();
    if app.turns > 0 {
        draw_chat(frame, app, area);
    } else {
        draw_welcome(frame, app, area);
    }
}

/// WARL-centered welcome: top status line, centered 7-row logo + hint +
/// dotted-leader readouts, a centered SQUARE `▌` input frame, and footer.
fn draw_welcome(frame: &mut ratatui::Frame, app: &mut App, area: ratatui::layout::Rect) {
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .split(area);

    let ver = format!("v{}", app.version);
    let top = Line::from(vec![
        Span::styled("▌ SPIDERLILY", accent(ACCENT)),
        Span::styled(format!(" {ver}"), dim()),
        Span::raw("  ·  "),
        Span::styled("deterministic rule engine", muted_s()),
    ]);
    frame.render_widget(
        Paragraph::new(top).block(Block::default().padding(Padding::new(0, 2, 0, 0))),
        chunks[0],
    );

    // Centered block: logo + hint + leaders + input frame.
    let content_w = chunks[1].width as usize;
    let content_h = chunks[1].height as usize;
    let block_w = 120.min(content_w.max(1));
    let welcome = welcome_lines(
        &ver,
        &app.pack_label,
        app.engine.rule_count(),
        app.load_ms,
        block_w,
    );
    // Insert the input frame after the last logo/hint/leader lines, before ctx.
    let mut block = welcome.clone();
    // Replace the final ctx line region with: input frame + ctx.
    // (welcome already ends with ctx + blank; we rebuild to place the box mid-block.)
    let input = if app.input.is_empty() {
        "ask anything…".to_string()
    } else {
        app.input.clone()
    };
    let box_w = 64.min(block_w.saturating_sub(4));
    let box_x = (content_w.saturating_sub(box_w)).min(block_w.saturating_sub(2)).max(0);
    let pad = " ".repeat(box_x);
    let box_top = Line::from(vec![
        Span::styled(pad.clone(), ghost_s()),
        Span::styled("┌", frame_s()),
        Span::styled(" ", accent(ACCENT)),
        Span::styled(" ", frame_s()),
        Span::styled("▌ ", accent(ACCENT)),
        Span::styled(format!(" {input}"), Style::default().fg(BRAND)),
        Span::styled("┐", frame_s()),
    ]);
    let box_bot = Line::from(vec![
        Span::styled(pad, ghost_s()),
        Span::styled("└", frame_s()),
        Span::styled(" ", accent(ACCENT)),
        Span::styled(format!(" {}", " ".repeat(box_w.saturating_sub(2))), frame_s()),
        Span::styled("┘", frame_s()),
    ]);
    // Rebuild block: drop welcome's trailing ctx+blank, then add box + ctx.
    let ctx_line = format!("{ver} · deterministic · {} rules", app.engine.rule_count());
    block.truncate(block.len().saturating_sub(2));
    block.push(box_top);
    block.push(box_bot);
    block.push(Line::from("".to_string()));
    block.push(centered_line(&ctx_line, dim(), block_w));

    let start = if block.len() < content_h {
        (content_h - block.len()) / 2
    } else {
        0
    };
    let content_block = Block::default().padding(Padding::new(start as u16, 0, 0, 0));
    let inner = content_block.inner(chunks[1]);
    let visible: Vec<Line<'static>> =
        block.into_iter().take(content_h.saturating_sub(start)).collect();
    frame.render_widget(Paragraph::new(visible), inner);

    // Bottom status bar.
    let status = footer_line(
        &app.pack_label,
        app.engine.rule_count(),
        app.engine.threshold(),
        app.turns,
        app.escalated,
        app.session.slots.len(),
        app.p50(),
        chunks[2].width as usize,
    );
    frame.render_widget(
        Paragraph::new(status).block(Block::default().padding(Padding::new(0, 2, 0, 0))),
        chunks[2],
    );
}

/// Normal chat layout: `▌` header, full-width chat, SQUARE `▌` input frame, footer.
fn draw_chat(frame: &mut ratatui::Frame, app: &mut App, area: ratatui::layout::Rect) {
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    let ver = format!("v{}", app.version);
    let spin = if app.upstream_busy {
        let frames = ["⠋", "⠙", "⠸", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let idx = (app.spinner_frame % frames.len() as u8) as usize;
        app.spinner_frame += 1;
        Some(frames[idx].to_string())
    } else {
        None
    };
    let header = match spin {
        Some(sp) => {
            Line::from(vec![
                Span::styled("▌ SPIDERLILY", accent(ACCENT)),
                Span::styled(format!(" {ver}"), dim()),
                Span::raw("   "),
                Span::styled(sp, accent(WARN)),
                Span::styled(" forwarding…", accent(WARN)),
            ])
        }
        None => Line::from(vec![
            Span::styled("▌ SPIDERLILY", accent(ACCENT)),
            Span::styled(format!(" {ver}"), dim()),
            Span::raw("  ·  "),
            Span::styled("deterministic rule engine", muted_s()),
        ]),
    };
    frame.render_widget(
        Paragraph::new(header).block(Block::default().padding(Padding::new(0, 2, 0, 0))),
        chunks[0],
    );

    let view_w = chunks[1].width as usize;
    let view_h = chunks[1].height as usize;
    let wrapped = app.wrapped_history(view_w.max(1));
    app.last_wrapped_len = wrapped.len();
    app.last_view_h = view_h;
    let start = wrapped.len().saturating_sub(view_h + app.scroll);
    let end = (start + view_h).min(wrapped.len());
    let visible = if start < end {
        wrapped[start..end].to_vec()
    } else {
        Vec::new()
    };
    let chat_block = Block::default().padding(Padding::new(0, 2, 0, 0));
    frame.render_widget(Paragraph::new(visible).block(chat_block), chunks[1]);

    // SQUARE `▌` input frame.
    let box_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(frame_s())
        .padding(Padding::horizontal(1));
    let inner = box_block.inner(chunks[2]);
    frame.render_widget(box_block, chunks[2]);
    let prompt = "▌ ";
    let prompt_w = 2usize;
    let inner_w = inner.width as usize;
    let chars: Vec<char> = app.input.chars().collect();
    let mut win_start = 0usize;
    if app.cursor > 0 {
        let mut w = 0usize;
        let mut s = app.cursor;
        while s > 0 && w < inner_w.saturating_sub(prompt_w + 1) {
            s -= 1;
            w += unicode_width(chars[s]);
        }
        win_start = s;
    }
    let visible_input: String = chars[win_start..].iter().collect();
    let cursor_cells: usize = chars[win_start..app.cursor].iter().map(|c| unicode_width(*c)).sum();
    let input_line = Line::from(vec![
        Span::styled(prompt.to_string(), accent(ACCENT)),
        Span::styled(visible_input, Style::default().fg(BRAND)),
    ]);
    frame.render_widget(
        Paragraph::new(input_line).block(Block::default().padding(Padding::new(0, 1, 0, 0))),
        inner,
    );
    frame.set_cursor_position((inner.x + (1 + prompt_w + cursor_cells) as u16, inner.y));

    let status = footer_line(
        &app.pack_label,
        app.engine.rule_count(),
        app.engine.threshold(),
        app.turns,
        app.escalated,
        app.session.slots.len(),
        app.p50(),
        chunks[3].width as usize,
    );
    frame.render_widget(
        Paragraph::new(status).block(Block::default().padding(Padding::new(0, 2, 0, 0))),
        chunks[3],
    );
}

/// Launch the interactive TUI. Returns the process exit code.
pub fn run(
    engine: Engine,
    seed: Option<u64>,
    meta: PackMeta,
    load_ms: f64,
    upstream_url: Option<String>,
    upstream_key: Option<String>,
) -> i32 {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal();
        prev_hook(info);
    }));

    if let Err(e) = enable_raw_mode() {
        eprintln!("error: cannot enter raw mode: {e}");
        return 1;
    }
    if let Err(e) = execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture) {
        let _ = disable_raw_mode();
        eprintln!("error: cannot enter alternate screen: {e}");
        return 1;
    }
    let _guard = TuiGuard;

    let mut terminal: Terminal<CrosstermBackend<Stdout>> = match Terminal::new(CrosstermBackend::new(io::stdout())) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: cannot start terminal: {e}");
            return 1;
        }
    };

    let version = env!("CARGO_PKG_VERSION");
    let mut app = App::new(engine, seed, meta.label, meta.source, version, load_ms);
    app.set_upstream(upstream_url, upstream_key);
    app.push_welcome();

    loop {
        if terminal.draw(|f| draw(f, &mut app)).is_err() {
            return 1;
        }
        let action = match event::read() {
            Ok(Event::Key(key)) => on_key(&mut app, key.code, key.modifiers),
            Ok(Event::Mouse(mouse)) => match mouse.kind {
                MouseEventKind::ScrollUp => {
                    app.scroll = (app.scroll + 3).min(app.last_wrapped_len);
                    Action::Continue
                }
                MouseEventKind::ScrollDown => {
                    app.scroll = app.scroll.saturating_sub(3);
                    Action::Continue
                }
                _ => Action::Continue,
            },
            Ok(_) => Action::Continue,
            Err(_) => Action::Quit,
        };
        // `/exit` submitted via the input line quits the loop.
        if matches!(action, Action::Quit) || app.exit_requested {
            break;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_engine() -> Engine {
        Engine::from_pack_json(
            r#"{"rules":[
              {"id":"greeting.hello","domain":"greeting","triggers":{"keywords":["hello"]},"responses":["hi"]},
              {"id":"safety.fraud","domain":"safety","priority":9600,"responses":["stop"]}
            ]}"#,
        )
        .expect("test pack")
    }

    fn test_app() -> App {
        let engine = test_engine();
        App::new(engine, None, "test-pack".to_string(), None, "0.1.0", 2.0)
    }

    #[test]
    fn welcome_lines_render_header_and_status() {
        let rows = welcome_lines("0.1.0", "domain-support-50 (built-in)", 50, 2.0, 120);
        // blank + 7 logo rows + blank + hint + blank + 4 leader rows + blank + ctx + blank
        assert!(rows.len() >= 14, "welcome block length ({})", rows.len());
        let joined: String = rows.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref())).collect();
        assert!(joined.contains("v0.1.0"), "version present");
        assert!(joined.contains("domain-support-50"), "pack label present");
        assert!(joined.contains("50"), "rule count present");
        assert!(joined.contains("/help for commands"), "command hint present");
        assert!(rows.last().map(|l| l.spans.is_empty()).unwrap_or(false), "trailing blank line");
        // The logo rows are filled with block chars.
        let logo_block: String = rows[1..8].iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref())).collect();
        assert!(logo_block.contains('\u{2588}'), "logo uses block chars");
    }

    #[test]
    fn short_pack_label_abbreviates_gracefully() {
        assert_eq!(short_pack_label("domain-support-50 (built-in)", 40), "domain-support-50 (built-in)");
        assert_eq!(short_pack_label("domain-support-50 (built-in)", 24), "domain-support-50");
        assert_eq!(short_pack_label("domain-support-50 (built-in)", 10), "domain-su…");
        assert_eq!(short_pack_label("abc", 0), "");
    }

    #[test]
    fn footer_line_never_clips() {
        for width in [20usize, 40, 45, 60, 80, 100, 120, 200] {
            let line = footer_line("domain-support-50 (built-in)", 50, 0.5, 4, 1, 2, Some(3), width);
            assert!(line.width() <= width, "width {width}: {}", line.width());
        }
        for width in [45usize, 60, 80, 100, 120, 200] {
            let line = footer_line("domain-support-50 (built-in)", 50, 0.5, 4, 1, 2, Some(3), width);
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(text.contains("turns: 4"), "stats intact at {width}: {text}");
            assert!(text.contains("p50: 3µs"), "p50 intact at {width}: {text}");
        }
        let wide = footer_line("domain-support-50 (built-in)", 50, 0.5, 4, 1, 2, Some(3), 200);
        let text: String = wide.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("pack: domain-support-50 (built-in) (50 rules) │ threshold: 0.50"), "{text}");
        let mid = footer_line("domain-support-50 (built-in)", 50, 0.5, 4, 1, 2, Some(3), 80);
        let text: String = mid.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("domain-support"), "label recognizable at 80: {text}");
        assert!(text.contains("(50 rules)"), "rule count kept at 80: {text}");
        assert!(!text.contains("(built-in)"), "qualifier dropped at 80: {text}");
    }

    #[test]
    fn slash_parsing() {
        assert_eq!(parse_slash("/help"), Some(Slash::Help));
        assert_eq!(parse_slash("/RESET"), Some(Slash::Reset));
        assert_eq!(parse_slash("/slots"), Some(Slash::Slots));
        assert_eq!(parse_slash("/rules bill"), Some(Slash::Rules(Some("bill".into()))));
        assert_eq!(parse_slash("/rules"), Some(Slash::Rules(None)));
        assert_eq!(parse_slash("/threshold 0.7"), Some(Slash::Threshold("0.7".into())));
        assert_eq!(parse_slash("/load pack.json"), Some(Slash::Load("pack.json".into())));
        assert_eq!(parse_slash("/exit"), Some(Slash::Exit));
        assert_eq!(parse_slash("/nope"), Some(Slash::Unknown("nope".into())));
        assert_eq!(parse_slash("hello"), None);
    }

    #[test]
    fn slash_hints_filter() {
        assert_eq!(slash_hints("/").len(), 7);
        assert_eq!(slash_hints("/r"), vec!["reset", "rules"]);
        assert_eq!(slash_hints("/xyz"), Vec::<&str>::new());
    }

    #[test]
    fn pills_match_spec_text() {
        let joined = |line: Line<'_>| line.spans.iter().map(|s| s.content.as_ref().to_string()).collect::<String>();
        let esc = Response { reply: None, confidence: 0.0, rule_id: None, escalate: true, latency_us: 18 };
        assert_eq!(joined(pill_line(&esc, None)), "▌ escalated · 18µs · below threshold");
        let matched = Response { reply: Some("hi".into()), confidence: 0.94, rule_id: Some("greeting.hello".into()), escalate: false, latency_us: 2 };
        assert_eq!(joined(pill_line(&matched, Some(300))), "▌ greeting.hello · 2µs · conf 0.94");
        let safety = Response { reply: Some("stop".into()), confidence: 1.0, rule_id: Some("safety.fraud".into()), escalate: false, latency_us: 3 };
        assert_eq!(joined(pill_line(&safety, Some(9600))), "▌ SAFETY safety.fraud · 3µs");
    }

    #[test]
    fn pills_use_warl_semantic_colors() {
        let matched = Response { reply: Some("hi".into()), confidence: 0.94, rule_id: Some("greeting.hello".into()), escalate: false, latency_us: 2 };
        let line = pill_line(&matched, Some(300));
        assert_eq!(line.spans.len(), 3);
        assert_eq!(line.spans[0].content.as_ref(), "▌ ");
        assert_eq!(line.spans[0].style.fg, Some(OK));
        assert_eq!(line.spans[1].content.as_ref(), "greeting.hello");
        assert_eq!(line.spans[1].style.fg, Some(OK));
        assert_eq!(line.spans[2].style.fg, Some(GHOST));

        let safety = Response { reply: Some("stop".into()), confidence: 1.0, rule_id: Some("safety.fraud".into()), escalate: false, latency_us: 3 };
        let line = pill_line(&safety, Some(9600));
        assert_eq!(line.spans[0].content.as_ref(), "▌ SAFETY ");
        assert_eq!(line.spans[0].style.fg, Some(ERR));

        let esc = Response { reply: None, confidence: 0.0, rule_id: None, escalate: true, latency_us: 18 };
        let line = pill_line(&esc, None);
        assert_eq!(line.spans[0].content.as_ref(), "▌ ");
        assert_eq!(line.spans[0].style.fg, Some(WARN));
    }

    /// Render the whole TUI off-screen and assert every row fits the width.
    fn render_rows(width: u16, height: u16) -> Vec<String> {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = test_app();
        app.push_welcome();
        app.input = "hello".into();
        app.cursor = 5;
        app.submit();
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect()
    }

    fn row_width(row: &str) -> usize {
        Line::from(row).width()
    }

    #[test]
    fn layout_fits_80_col() {
        let rows = render_rows(80, 24);
        assert_eq!(rows.len(), 24);
        for (i, row) in rows.iter().enumerate() {
            assert!(row_width(row) <= 80, "row {i} overflows: {row:?}");
        }
        let screen = rows.join("\n");
        assert!(screen.contains("SPIDERLILY"), "header wordmark rendered");
        assert!(screen.contains("▌"), "panel sigil / pill rendered");
        assert!(screen.contains("turns: 1"), "status bar rendered");
    }

    #[test]
    fn layout_fits_120_col() {
        let rows = render_rows(120, 30);
        assert_eq!(rows.len(), 30);
        for (i, row) in rows.iter().enumerate() {
            assert!(row_width(row) <= 120, "row {i} overflows");
        }
        let screen = rows.join("\n");
        assert!(screen.contains("pack: test-pack"), "full pack label at 120 cols");
    }

    #[test]
    fn latency_formatting() {
        assert_eq!(fmt_latency(2), "2µs");
        assert_eq!(fmt_latency(999), "999µs");
        assert_eq!(fmt_latency(1500), "1.5ms");
    }

    #[test]
    fn status_halves_format() {
        assert_eq!(status_right(4, 1, 2, Some(3)), "turns: 4 │ escalated: 1 │ slots: 2 │ p50: 3µs");
        assert!(status_right(0, 0, 0, None).ends_with("p50: —"));
    }

    #[test]
    fn wrap_keeps_words_and_never_empties() {
        let line = Line::from("hello world foo");
        let wrapped = wrap_line(&line, 5);
        assert_eq!(wrapped.len(), 3);
        let hard = Line::from("abcdefghij");
        assert_eq!(wrap_line(&hard, 4).len(), 3);
        assert_eq!(wrap_line(&Line::from(""), 10).len(), 1);
        assert_eq!(wrap_line(&line, 0).len(), 1);
    }

    #[test]
    fn wrap_preserves_styles() {
        let line = Line::from(vec![
            Span::styled("aa ".to_string(), ok_s()),
            Span::styled("bb cc".to_string(), accent_s()),
        ]);
        let wrapped = wrap_line(&line, 5);
        assert_eq!(wrapped.len(), 2);
        assert_eq!(wrapped[0].spans[0].style.fg, Some(OK));
        assert!(wrapped[1].spans.iter().any(|s| s.style.fg == Some(ACCENT)));
    }

    #[test]
    fn input_editing_ops() {
        let mut app = test_app();
        for ch in "sam".chars() {
            app.insert_char(ch);
        }
        assert_eq!((app.input.as_str(), app.cursor), ("sam", 3));
        app.move_left();
        app.move_left();
        app.insert_char('X');
        assert_eq!(app.input.as_str(), "sXam");
        app.backspace();
        assert_eq!(app.input.as_str(), "sam");
        app.move_end();
        app.delete_char();
        assert_eq!(app.input.as_str(), "sam");
        app.move_home();
        app.delete_char();
        assert_eq!(app.input.as_str(), "am");
    }

    #[test]
    fn history_navigation_restores_draft() {
        let mut app = test_app();
        app.cmd_history = vec!["one".into(), "two".into()];
        app.input = "draft".into();
        app.cursor = 5;
        app.history_prev();
        assert_eq!(app.input.as_str(), "two");
        app.history_prev();
        assert_eq!(app.input.as_str(), "one");
        app.history_prev();
        assert_eq!(app.input.as_str(), "one", "stays at oldest");
        app.history_next();
        assert_eq!(app.input.as_str(), "two");
        app.history_next();
        assert_eq!(app.input.as_str(), "draft", "draft restored past newest");
    }

    #[test]
    fn slash_rules_filters_and_threshold_validates() {
        let mut app = test_app();
        app.rule_index = vec![
            ("billing.invoice".into(), "billing".into()),
            ("safety.fraud".into(), "safety".into()),
        ];
        app.handle_slash(Slash::Rules(Some("bill".into())));
        let shown: String = app.history.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref().to_string())).collect::<Vec<_>>().join("\n");
        assert!(shown.contains("billing.invoice"), "{shown}");
        assert!(!shown.contains("safety.fraud"), "{shown}");

        let before = app.engine.threshold();
        app.handle_slash(Slash::Threshold("not-a-number".into()));
        assert_eq!(app.engine.threshold(), before, "invalid threshold rejected");
    }

    #[test]
    fn threshold_applies_without_pack_source() {
        // No pack JSON is retained for `.lily` packs: threshold changes must
        // work on the live engine alone.
        let mut app = test_app();
        assert!(app.pack_source.is_none());
        app.handle_slash(Slash::Threshold("0.7".into()));
        assert!((app.engine.threshold() - 0.7).abs() < 1e-6, "threshold applied");
        assert!(!app.rule_index.is_empty(), "rule index rebuilt");
        let shown: String = app.history.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref().to_string())).collect::<Vec<_>>().join("\n");
        assert!(shown.contains("threshold → 0.70"), "{shown}");
    }

    #[test]
    fn load_accepts_lily_and_json_packs() {
        let dir = std::env::temp_dir().join(format!("spiderlily-tui-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // test_app's engine (2 rules) compiled to `.lily`.
        let lily_path = dir.join("two.lily");
        let bytes = test_engine().to_lily_bytes().expect("compile .lily");
        assert!(spiderlily_core::is_lily_bytes(&bytes));
        std::fs::write(&lily_path, &bytes).expect("write .lily");
        let json_path = dir.join("one.json");
        std::fs::write(&json_path, r#"{"rules":[{"id":"solo.rule","domain":"solo","responses":["yo"]}]}"#)
            .expect("write json");

        let mut app = test_app();
        app.handle_slash(Slash::Load(lily_path.to_str().unwrap().to_string()));
        assert_eq!(app.engine.rule_count(), 2, "compiled pack hot-loads");
        assert_eq!(app.pack_label, "two.lily");
        assert_eq!(app.pack_source.as_deref(), lily_path.to_str());
        assert_eq!(app.rule_index.len(), 2, "index comes from the engine, not JSON");

        app.handle_slash(Slash::Load(json_path.to_str().unwrap().to_string()));
        assert_eq!(app.engine.rule_count(), 1, "JSON still hot-loads");
        assert_eq!(app.pack_label, "one.json");

        let count = app.engine.rule_count();
        app.handle_slash(Slash::Load(dir.join("missing.lily").to_str().unwrap().to_string()));
        assert_eq!(app.engine.rule_count(), count, "failed load keeps the live pack");
        let shown: String = app.history.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref().to_string())).collect::<Vec<_>>().join("\n");
        assert!(shown.contains("cannot load pack"), "{shown}");

        app.handle_slash(Slash::Load(String::new()));
        let shown: String = app.history.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref().to_string())).collect::<Vec<_>>().join("\n");
        assert!(shown.contains("usage: /load <path.json|.lily>"), "{shown}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn submit_routes_slash_without_engine_call() {
        let mut app = test_app();
        app.input = "/slots".into();
        app.cursor = 6;
        app.submit();
        assert_eq!(app.turns, 0, "slash must not count as a turn");
        assert!(app.cmd_history.contains(&"/slots".to_string()));
    }
}
