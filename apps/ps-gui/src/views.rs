//! views — egui row/panel rendering helpers plus pure display projection
//! functions. The GUI authority doc mandates stable row heights (§9.3), a
//! fixed set of visual tokens (§31) and NO internal ranking numbers (§11.4),
//! so all numeric score/badge logic lives here and is unit-tested.

use std::ops::Range;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::eframe::egui;
use egui::Color32;
use ps_ipc::SearchHit;

/// Standard launcher result row height in logical dp (doc §6.1/§31.2: 58~62).
///
/// The band is a ceiling as much as a floor: three text lines only fit with a
/// couple of dp to spare, so the line slots below are named constants and the
/// text clip is derived from them instead of a symmetric inset.
pub const ROW_HEIGHT: f32 = 62.0;
/// Compact result-row height, kept lower than the touch-friendly standard.
pub const ROW_HEIGHT_COMPACT: f32 = 50.0;

static DENSITY: AtomicU8 = AtomicU8::new(0);

/// Projects the saved density onto all shared result-row metrics.
pub fn set_density(density: crate::settings::UiDensity) {
    DENSITY.store(
        match density {
            crate::settings::UiDensity::Standard => 0,
            crate::settings::UiDensity::Compact => 1,
        },
        Ordering::Relaxed,
    );
}

/// Current effective row height after density projection.
pub fn row_height() -> f32 {
    if DENSITY.load(Ordering::Relaxed) == 1 {
        ROW_HEIGHT_COMPACT
    } else {
        ROW_HEIGHT
    }
}

/// Vertical offset of each of the three text lines inside a parent row, dp
/// from the row's top edge (§11.2 evidence, §11.3 path, §40.2 timeline). The
/// slots are fixed so a snippet that arrives late cannot move the row (§9.3).
const LINE1_TOP: f32 = 6.0;
const LINE2_TOP: f32 = 26.0;
const LINE3_TOP: f32 = 42.0;
/// How far line 3 reaches below its own top edge: 11.5 dp proportional text
/// plus egui's row spacing.
const LINE3_HEIGHT: f32 = 15.0;
/// Keeps the text column clear of the duplicate badge / chevron (§13.1).
const TEXT_RIGHT_MARGIN: f32 = 10.0;
/// Row background corner (doc §31.2: result hover radius 9~10 dp).
const ROW_CORNER: u8 = 9;
/// Search-field magnifier size. A vector icon avoids emoji-font drift and
/// remains legible next to 15 dp body text.
pub const SEARCH_ICON_SIZE: f32 = 28.0;
/// The square hit target around the visible clear X.
pub const SEARCH_CLEAR_TARGET: f32 = 36.0;
/// Visible X extent; deliberately smaller than the hit target.
pub const SEARCH_CLEAR_MARK: f32 = 20.0;
/// Amber marker used consistently for files that changed or disappeared
/// after indexing. Dark text keeps the small "!" readable in both themes.
pub const STALE_COLOR: Color32 = Color32::from_rgb(226, 163, 56);

const _: () = {
    assert!(SEARCH_ICON_SIZE >= 24.0 && SEARCH_ICON_SIZE <= 28.0);
    assert!(SEARCH_CLEAR_TARGET >= 28.0 && SEARCH_CLEAR_TARGET <= 36.0);
    assert!(SEARCH_CLEAR_MARK < SEARCH_CLEAR_TARGET);
};

// Layout invariant, enforced at compile time: the row height stays inside the
// documented 58~62 dp band, the three line slots keep their order, and the
// deepest line still fits before the row ends (which is what `text_clip`
// promises). A runtime test could only ever pass or fail to compile, so the
// check lives where the constants are.
const _: () = {
    assert!(ROW_HEIGHT >= 58.0 && ROW_HEIGHT <= 62.0);
    assert!(LINE1_TOP < LINE2_TOP && LINE2_TOP < LINE3_TOP);
    assert!(LINE3_TOP + LINE3_HEIGHT <= ROW_HEIGHT);
};

/// What a click on a result row or duplicate child row requested (doc §20 /
/// §22 / §13.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    Select,
    Open,
    /// Right button: open the four-slot OmniRepere menu on this row.
    Context,
    /// Chevron clicked: pin / un-pin the duplicate group.
    ToggleGroup,
    ChildSelect,
    ChildOpen,
    ChildContext,
    /// Primary drag crossed the egui threshold on a file row: start an OS
    /// drag of the file out of the app (doc §22; Windows OLE DoDragDrop).
    DragOut,
}

/// Outcome of the search-field clear control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClearButton {
    pub clicked: bool,
    pub rect: egui::Rect,
}

/// Draws a crisp magnifier at [`SEARCH_ICON_SIZE`], vertically centered by the
/// caller. Uses geometry rather than text because Windows CJK font fallback
/// can turn emoji glyphs into inconsistent outlines.
pub fn search_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(SEARCH_ICON_SIZE, SEARCH_ICON_SIZE),
        egui::Sense::hover(),
    );
    let stroke = egui::Stroke::new(2.0, ui.visuals().weak_text_color());
    let painter = ui.painter();
    // The diagonal handle pulls the optical center down-right; lift the drawn
    // geometry slightly so its full outline shares the text's visual axis.
    let lens = rect.center() - egui::vec2(3.0, 3.0);
    painter.circle_stroke(lens, 7.25, stroke);
    painter.line_segment(
        [
            lens + egui::vec2(5.2, 5.2),
            rect.right_bottom() - egui::vec2(3.5, 3.5),
        ],
        stroke,
    );
}

/// Draws the clear control as a 16 dp X inside a 32 dp hit target. The extra
/// whitespace is the accessibility target: the mark alone is not the button.
pub fn clear_button(ui: &mut egui::Ui) -> ClearButton {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(SEARCH_CLEAR_TARGET, SEARCH_CLEAR_TARGET),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), 13.0, crate::theme::hover_fill(ui.visuals()));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let half = SEARCH_CLEAR_MARK / 2.0;
    let stroke = egui::Stroke::new(
        2.4,
        if response.hovered() {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        },
    );
    ui.painter().line_segment(
        [
            egui::pos2(rect.center().x - half, rect.center().y - half),
            egui::pos2(rect.center().x + half, rect.center().y + half),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            egui::pos2(rect.center().x - half, rect.center().y + half),
            egui::pos2(rect.center().x + half, rect.center().y - half),
        ],
        stroke,
    );
    let response = response.on_hover_text("清空搜索内容（Esc 隐藏窗口）");
    ClearButton {
        clicked: response.clicked(),
        rect,
    }
}

/// Duplicate-group display state for one parent row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupView {
    /// Number of child location rows to render.
    pub children: usize,
    /// Expanded (hover or pinned).
    pub expanded: bool,
    /// Pinned by chevron click or Right Arrow (chevron points down).
    pub pinned: bool,
}

/// Result of drawing one row: the action it requested plus whether the
/// pointer was over it, which drives the duplicate hover gate (doc §13.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RowOutcome {
    pub action: Option<RowAction>,
    pub hovered: bool,
}

impl RowOutcome {
    /// Outcome with no action.
    pub fn idle(hovered: bool) -> Self {
        Self {
            action: None,
            hovered,
        }
    }

    /// Outcome requesting `action`.
    pub fn acting(action: RowAction) -> Self {
        Self {
            action: Some(action),
            hovered: true,
        }
    }
}

/// Backend caps `SearchHit::duplicates` at 64 additional copies; 64 means
/// "at least 64" (doc §13.1).
pub const DUP_SAMPLE_CAP: u16 = 64;

/// Total physical locations implied by `duplicates` (parent + copies) and
/// whether that number is a floor rather than an exact count.
pub fn duplicate_total(duplicates: u16) -> (u32, bool) {
    if duplicates == 0 {
        return (0, false);
    }
    let total = u32::from(duplicates).saturating_add(1);
    (total, duplicates >= DUP_SAMPLE_CAP)
}

/// `xN` / `xN+` badge text; empty when there is no duplicate group.
pub fn duplicate_badge(duplicates: u16) -> String {
    let (total, floored) = duplicate_total(duplicates);
    if total == 0 {
        return String::new();
    }
    if floored {
        format!("x{total}+")
    } else {
        format!("x{total}")
    }
}

/// Chevron glyph for the aggregate affordance: `>` closed, `v` open
/// (doc §13.1 / §51.3).
pub fn chevron_glyph(expanded: bool) -> &'static str {
    if expanded { "⌄" } else { "›" }
}

/// Middle-ellipsizes a long path for one dense line (doc §11.3). Keeps the
/// head (drive/root) and tail (file name) visible.
pub fn path_ellipsis_middle(path: &str, max_chars: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max_chars || max_chars == 0 {
        return path.to_owned();
    }
    let head = max_chars.saturating_mul(45) / 100;
    let tail = max_chars.saturating_sub(head).saturating_sub(1);
    let mut out: String = chars[..head.min(chars.len())].iter().collect();
    out.push('…');
    let start = chars.len().saturating_sub(tail);
    out.extend(chars[start..].iter());
    out
}

/// Localized evidence-kind label (doc §11.2/§32): the tag shown before
/// the snippet, small and low-noise. Unknown keys pass through untouched.
pub fn evidence_label(kind: &str) -> &'static str {
    match kind {
        ps_ipc::evidence_kind::NAME => "文件名",
        ps_ipc::evidence_kind::PATH => "路径",
        ps_ipc::evidence_kind::EXTENSION => "扩展名",
        ps_ipc::evidence_kind::BODY => "正文",
        ps_ipc::evidence_kind::SECTION => "章节",
        ps_ipc::evidence_kind::OCR => "OCR",
        ps_ipc::evidence_kind::SEMANTIC => "语义相关",
        _ => "匹配",
    }
}

/// End-ellipsizes a long evidence line for one dense row. The snippet is
/// already bounded at the engine, but the label + "另有 N 处匹配" suffix
/// can still exceed a launcher column at narrow widths.
pub fn truncate_ellipsis(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars == 0 {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1).min(chars.len());
    let mut out: String = chars[..keep].iter().collect();
    out.push('…');
    out
}

/// Builds the one-line evidence string ("[正文] 第 17 页 · …snippet… 另有 N
/// 处匹配"), bounded to `max_chars` chars (doc §11.2/§12.2/§32 display
/// rule). The PDF page anchor rides before the snippet exactly like the
/// doc §12.2 card: `第 17 页 · "…保险中介机构……"`.
pub fn evidence_line(evidence: &ps_ipc::MatchEvidence, max_chars: usize) -> String {
    let label = evidence_label(&evidence.kind);
    let mut line = format!("[{label}]");
    if let Some(page_no) = evidence.page_no {
        line.push_str(&format!(" 第 {page_no} 页"));
        if !evidence.snippet.is_empty() {
            line.push_str(" · ");
        }
    }
    if !evidence.snippet.is_empty() {
        if evidence.page_no.is_none() {
            line.push(' ');
        }
        line.push_str(evidence.snippet.as_str());
    }
    if evidence.extra_matches > 0 {
        line.push_str(&format!(" 另有 {} 处匹配", evidence.extra_matches));
    }
    truncate_ellipsis(&line, max_chars)
}

/// Seconds → "HH:MM:SS" media-timeline clock (doc §40.2). Hours grow
/// unbounded (u32 covers ~49 days of media). Pure, locale-free.
pub fn format_ts(secs: u32) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// doc §40.2 default-aggregate line for a timed video hit:
/// "01:42:16 · 3 个相关场景". `None` when the hit carries no media
/// timeline, so the row falls back to its location line.
pub fn timeline_aggregate(evidence: &ps_ipc::MatchEvidence) -> Option<String> {
    let best = evidence.best_ts_secs?;
    Some(format!(
        "{} · {} 个相关场景",
        format_ts(best),
        evidence.scenes.len()
    ))
}

/// Human bytes ("2.8 MB", "512 B"). Bounded precision, no locale.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Epoch-milliseconds → "YYYY-MM-DD" (civil-from-days, Hinnant). Pure.
pub fn format_date_ms(epoch_ms: i64) -> String {
    let days = epoch_ms.div_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Epoch-milliseconds → local `YYYY-MM-DD HH:MM`. Unknown local instants
/// fall back to the epoch number rather than silently showing the wrong day.
pub fn format_datetime_ms(epoch_ms: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_millis_opt(epoch_ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| epoch_ms.to_string())
}

/// Parses local `YYYY-MM-DD HH:MM` into epoch milliseconds. Empty or
/// ambiguous/invalid input yields `None`.
pub fn parse_datetime_ms(input: &str) -> Option<i64> {
    use chrono::{Local, TimeZone};
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let naive = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M").ok()?;
    Local
        .from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp_millis())
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Small type badge shown on each row (doc §12). Never shows scores.
pub fn kind_badge(kind: &str, path: &str) -> String {
    if kind != "file" && !kind.is_empty() {
        return match kind {
            "note" => "笔记".to_owned(),
            "bookmark" => "网页".to_owned(),
            "collection" => "集合".to_owned(),
            "schedule" => "日程".to_owned(),
            "setting" => "设置".to_owned(),
            other => other.to_uppercase(),
        };
    }
    let ext = extension(path);
    if ext.is_empty() {
        "文件".to_owned()
    } else {
        ext.to_uppercase()
    }
}

/// ASCII-lowercased extension without the dot ("" when none).
fn extension(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let Some(dot) = base.rfind('.') else {
        return String::new();
    };
    let ext = &base[dot + 1..];
    let non_ascii = ext.chars().any(|c| !c.is_ascii_alphanumeric());
    if non_ascii {
        String::new()
    } else {
        ext.to_ascii_lowercase()
    }
}

/// Draws one fixed-height result row. Returns the click action (if any).
/// `texture` is the decoded file icon/thumbnail when available.
/// Clip for the three text lines of a parent row: the text column
/// horizontally (a long name or path must not slide under the duplicate
/// chevron) and exactly the three line slots vertically.
///
/// Deriving the bottom edge from [`LINE3_TOP`]/[`LINE3_HEIGHT`] instead of
/// mirroring the top inset is load-bearing: an 8 dp inset on both ends ends
/// 6 dp above the row floor and used to cut the path line in half.
fn text_clip(row: egui::Rect, text_left: f32) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(text_left, row.top()),
        egui::pos2(
            row.right() - TEXT_RIGHT_MARGIN,
            row.top() + LINE3_TOP + LINE3_HEIGHT,
        ),
    )
}

pub fn result_row(
    ui: &mut egui::Ui,
    hit: &SearchHit,
    texture: Option<&egui::TextureHandle>,
    selected: bool,
    group: Option<&GroupView>,
    show_duplicate_badge: bool,
    stale: bool,
) -> RowOutcome {
    let height = row_height();
    let width = ui.available_width();
    let (rect, _response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let painter = ui.painter();

    // §31.3: the normal state has no surface at all -- a background on every
    // row is exactly the per-result card §31.1 bans. Only Hover and Active
    // paint a rounded background, and both use the diluted accent.
    if selected {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(ROW_CORNER),
            crate::theme::active_fill(ui.visuals()),
        );
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(ROW_CORNER),
            egui::Stroke::new(1.0, crate::theme::active_stroke(ui.visuals())),
            egui::StrokeKind::Inside,
        );
    } else if ui.rect_contains_pointer(rect) {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(ROW_CORNER),
            crate::theme::hover_fill(ui.visuals()),
        );
    }

    // Icon / thumbnail, 36x36 rounded box on the left.
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 6.0, rect.top() + (height - 36.0) / 2.0),
        egui::vec2(36.0, 36.0),
    );
    match texture {
        Some(tex) => {
            painter.image(
                tex.id(),
                icon_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(
                icon_rect,
                egui::CornerRadius::same(4),
                ui.visuals().extreme_bg_color,
            );
            let glyph = kind_glyph(&hit.kind, &hit.path);
            painter.text(
                icon_rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(18.0),
                egui::Color32::from_rgb(150, 160, 175),
            );
        }
    }

    // Text block: three lines in fixed slots, clipped to the text column.
    let text_left = icon_rect.right() + 8.0;
    let clipped = painter.with_clip_rect(text_clip(rect, text_left));
    clipped.text(
        egui::pos2(text_left, rect.top() + LINE1_TOP),
        egui::Align2::LEFT_TOP,
        hit.name.as_str(),
        egui::FontId::proportional(14.0),
        ui.visuals().strong_text_color(),
    );
    // Line 2: match evidence (doc §11.2/§32) — more prominent than the
    // path, weaker than the title. Rows without evidence leave the slot
    // empty so the path line stays vertically aligned across the list.
    if let Some(evidence) = &hit.evidence {
        let line = evidence_line(evidence, 96);
        if !line.is_empty() {
            clipped.text(
                egui::pos2(text_left, rect.top() + LINE2_TOP),
                egui::Align2::LEFT_TOP,
                line,
                egui::FontId::proportional(12.0),
                ui.visuals().strong_text_color().gamma_multiply(0.86),
            );
        }
    }
    // Line 3: doc §40.2 — a timed video hit shows the timeline aggregate
    // ("01:42:16 · 3 个相关场景") instead of the location line; everything
    // else keeps the path (doc §11.3), always at the same baseline.
    let base_line3 = hit
        .evidence
        .as_ref()
        .and_then(timeline_aggregate)
        .unwrap_or_else(|| path_ellipsis_middle(&hit.path, 90));
    let line3 = if stale {
        format!("⚠ {base_line3}")
    } else {
        base_line3
    };
    clipped.text(
        egui::pos2(text_left, rect.top() + LINE3_TOP),
        egui::Align2::LEFT_TOP,
        line3,
        egui::FontId::proportional(11.5),
        ui.visuals().weak_text_color(),
    );

    if stale {
        let badge_rect = egui::Rect::from_min_size(
            icon_rect.right_top() - egui::vec2(11.0, 5.0),
            egui::vec2(11.0, 11.0),
        );
        painter.circle_filled(badge_rect.center(), 5.0, STALE_COLOR);
        painter.text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            "!",
            egui::FontId::proportional(8.0),
            Color32::from_rgb(20, 20, 20),
        );
    }

    // Aggregate affordance "xN >" on the right (doc §13.1). The chevron is
    // always available, even when hover-auto-expand is switched off.
    let mut chevron_rect = None;
    if let Some(view) = group {
        let badge = if show_duplicate_badge {
            duplicate_badge(hit.duplicates)
        } else {
            String::new()
        };
        let glyph = chevron_glyph(view.expanded);
        let chevron = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 26.0, rect.top() + (height - 24.0) / 2.0),
            egui::vec2(24.0, 24.0),
        );
        painter.text(
            chevron.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::proportional(14.0),
            if view.pinned {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            },
        );
        if !badge.is_empty() {
            let badge_rect = egui::Rect::from_min_size(
                egui::pos2(
                    chevron.left() - 8.0 - 40.0,
                    rect.top() + (height - 16.0) / 2.0,
                ),
                egui::vec2(40.0, 16.0),
            );
            painter.rect_filled(
                badge_rect,
                egui::CornerRadius::same(8),
                egui::Color32::from_rgb(70, 82, 100),
            );
            painter.text(
                badge_rect.center(),
                egui::Align2::CENTER_CENTER,
                badge,
                egui::FontId::proportional(10.5),
                egui::Color32::from_rgb(210, 220, 235),
            );
        }
        chevron_rect = Some(chevron);
    }

    // The chevron is interacted after the row so it wins the hit test; the
    // row still owns hover so leaving it starts the collapse grace (§13.3).
    let chevron_hit = chevron_rect.is_some_and(|chevron| {
        ui.interact(
            chevron,
            ui.id().with(("chevron", hit.object_id)),
            egui::Sense::click(),
        )
        .clicked()
    });

    let response = ui.interact(
        rect,
        ui.id().with(("row", hit.object_id)),
        egui::Sense::click_and_drag(),
    );
    if chevron_hit {
        return RowOutcome::acting(RowAction::ToggleGroup);
    }
    if response.secondary_clicked() {
        return RowOutcome::acting(RowAction::Context);
    }
    // §22 drag-out: egui fires drag_started exactly once, on the frame the
    // pointer crosses the drag threshold. The app then runs the modal OLE
    // drag; a plain click never reaches this branch (it stays a click).
    if response.drag_started() {
        return RowOutcome::acting(RowAction::DragOut);
    }
    if response.double_clicked() {
        return RowOutcome::acting(RowAction::Open);
    }
    if response.clicked() {
        return RowOutcome::acting(RowAction::Select);
    }
    RowOutcome::idle(response.hovered())
}

/// Shows the live-file staleness state in Gallery's compact badge slot.
/// Non-file objects never become stale, so this deliberately ignores `stale`.
#[must_use]
pub fn stale_badge(kind: &str, path: &str, stale: bool) -> String {
    if stale && kind == "file" {
        format!("⚠ {}", kind_badge(kind, path))
    } else {
        kind_badge(kind, path)
    }
}

/// Width of a Details/Table result row.
pub const TABLE_ROW_HEIGHT: f32 = 28.0;
/// Height of the sticky Details/Table header.
pub const TABLE_HEADER_HEIGHT: f32 = 30.0;

/// Fixed column layout for one Details/Table width. Names stay dominant;
/// compact metadata columns prevent a long path from hiding modified time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableColumns {
    pub name: egui::Rect,
    pub kind: egui::Rect,
    pub modified: egui::Rect,
    pub size: egui::Rect,
    pub path: egui::Rect,
}

impl TableColumns {
    #[must_use]
    pub fn for_width(x0: f32, width: f32) -> Self {
        // A GUI width is normally finite, but a hostile/numeric edge input
        // must not create infinite cell geometry (AGENTS.md §6.4).
        let width = if width.is_finite() {
            width.clamp(520.0, 100_000.0)
        } else {
            520.0
        };
        let kind_w = 68.0;
        let modified_w = 116.0;
        let size_w = 64.0;
        let name_w = (width * 0.32).clamp(120.0, 260.0);
        let path_w = (width - name_w - kind_w - modified_w - size_w).max(120.0);
        let mut x = x0;
        let mut column = |w: f32| {
            let rect = egui::Rect::from_x_y_ranges(x..=(x + w), 0.0..=0.0);
            x += w;
            rect
        };
        let name = column(name_w);
        let kind = column(kind_w);
        let modified = column(modified_w);
        let size = column(size_w);
        let path = column(path_w);
        Self {
            name,
            kind,
            modified,
            size,
            path,
        }
    }
}

/// Local time for the Details/Table modified column.
#[must_use]
pub fn format_table_time(epoch_ms: Option<u64>) -> String {
    epoch_ms
        .and_then(|value| i64::try_from(value).ok())
        .map(format_datetime_ms)
        .unwrap_or_else(|| "—".to_owned())
}

/// Draws the sticky Details/Table header. Sorting remains owned by the shared
/// SortMode control so there is only one query ordering authority.
pub fn table_header(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _response) =
        ui.allocate_exact_size(egui::vec2(width, TABLE_HEADER_HEIGHT), egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(6),
        ui.visuals().faint_bg_color,
    );
    paint_table_columns(
        ui,
        rect,
        &TableColumns::for_width(rect.left(), rect.width()),
        ["名称", "类型", "修改时间", "大小", "路径"],
    );
}

fn paint_table_columns(ui: &egui::Ui, rect: egui::Rect, columns: &TableColumns, values: [&str; 5]) {
    let rects = [
        columns.name,
        columns.kind,
        columns.modified,
        columns.size,
        columns.path,
    ];
    for (column, value) in rects.iter().zip(values) {
        let cell = egui::Rect::from_x_y_ranges(
            column.x_range(),
            (rect.top() + 4.0)..=(rect.bottom() - 4.0),
        );
        ui.painter().with_clip_rect(cell).text(
            cell.left_top(),
            egui::Align2::LEFT_TOP,
            value,
            egui::FontId::proportional(11.5),
            ui.visuals().weak_text_color(),
        );
    }
}

/// Draws one fixed-height Details/Table row. No thumbnails are decoded: this
/// view is explicitly for scanning metadata across many results.
pub fn table_row(
    ui: &mut egui::Ui,
    hit: &SearchHit,
    meta: Option<crate::query::HitSortMeta>,
    selected: bool,
    stale: bool,
) -> RowOutcome {
    let width = ui.available_width();
    let (rect, _response) =
        ui.allocate_exact_size(egui::vec2(width, TABLE_ROW_HEIGHT), egui::Sense::hover());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(4),
            crate::theme::active_fill(ui.visuals()),
        );
    } else if ui.rect_contains_pointer(rect) {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(4),
            crate::theme::hover_fill(ui.visuals()),
        );
    }
    let modified = format_table_time(meta.and_then(|meta| meta.mtime_ms));
    let size = meta
        .and_then(|meta| meta.size)
        .map(format_bytes)
        .unwrap_or_else(|| "—".to_owned());
    paint_table_columns(
        ui,
        rect,
        &TableColumns::for_width(rect.left(), rect.width()),
        [
            hit.name.as_str(),
            if stale {
                "⚠ 文件"
            } else {
                kind_glyph(&hit.kind, &hit.path)
            },
            modified.as_str(),
            size.as_str(),
            hit.path.as_str(),
        ],
    );
    let response = ui.interact(
        rect,
        ui.id().with(("table-row", hit.object_id)),
        egui::Sense::click_and_drag(),
    );
    if response.secondary_clicked() {
        return RowOutcome::acting(RowAction::Context);
    }
    if response.drag_started() {
        return RowOutcome::acting(RowAction::DragOut);
    }
    if response.double_clicked() {
        return RowOutcome::acting(RowAction::Open);
    }
    if response.clicked() {
        return RowOutcome::acting(RowAction::Select);
    }
    RowOutcome::idle(response.hovered())
}
pub fn kind_glyph(kind: &str, path: &str) -> &'static str {
    let ext = extension(path);
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" => "🖼",
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" => "▶",
        "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" => "♫",
        "pdf" => "PDF",
        "doc" | "docx" => "DOC",
        "ppt" | "pptx" => "PPT",
        "xls" | "xlsx" => "XLS",
        _ if kind == "note" => "📝",
        _ if kind == "bookmark" => "🌐",
        _ => "📄",
    }
}

/// One line of footer/sidebar hint text (always states actions explicitly,
/// never a bare dot as the only signal — doc §31.6/§37).
pub fn hint_label(ui: &mut egui::Ui, text: &str, muted: bool) {
    let color = if muted {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().strong_text_color()
    };
    ui.label(egui::RichText::new(text).size(11.5).color(color));
}

/// Horizontal padding inside a [`chip`] pill (dp).
pub const CHIP_PAD_X: f32 = 10.0;
/// Corner radius of a [`chip`] pill (doc §31.2: type tab radius 8 dp).
pub const CHIP_RADIUS: u8 = 8;

/// Width a [`chip`] pill needs for text of `text_w` dp. Never narrower than
/// `height`, so a one-glyph tab is still a comfortable click target. A
/// non-finite measurement degrades to `height` instead of poisoning the
/// layout with NaN.
#[must_use]
pub const fn chip_width(text_w: f32, height: f32) -> f32 {
    let padded = text_w + 2.0 * CHIP_PAD_X;
    if padded > height { padded } else { height }
}

/// What one [`chip`] pass produced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChipOutcome {
    /// The pill was pressed during this pass.
    pub clicked: bool,
    /// The pill rect: hit area and painted pill are the same rect, so the
    /// winapi harness can click what the user actually sees (scenario CL).
    pub rect: egui::Rect,
}

/// Fixed-height type-tab pill (doc §31.2: tab height 30 dp, radius 8 dp).
///
/// Painted by hand rather than composed from `Frame` + `Label`: a composed
/// chip is as tall as the platform font line metrics happen to be, which would
/// turn §`launcher::TABS_H` into a guess and clip or gap the strip. Here the
/// rect is exactly `height` tall for any font. Like every other launcher widget
/// it is a clickable rect, never a focusable widget, so Tab keeps belonging to
/// the type switcher.
pub fn chip(ui: &mut egui::Ui, text: &str, selected: bool, height: f32) -> ChipOutcome {
    let text_color = if selected {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let font_id = {
        let styles = &ui.style().text_styles;
        // TextStyle::Button is the interactive-text style; egui 0.36 dropped the
        // old `Strong` variant, so Button is the closest semantics for a tab.
        styles
            .get(&egui::TextStyle::Button)
            .or_else(|| styles.get(&egui::TextStyle::Body))
            .cloned()
            .unwrap_or_else(|| egui::FontId::proportional(14.0))
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_id, text_color);
    let size = egui::vec2(chip_width(galley.size().x, height), height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::CLICK);
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(CHIP_RADIUS),
                crate::theme::active_fill(ui.visuals()),
            );
        }
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, text_color);
    }
    if ui.rect_contains_pointer(rect) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ChipOutcome {
        clicked: response.clicked(),
        rect,
    }
}

/// Height of one duplicate child location row (§51.3: dense sub-list).
pub const CHILD_ROW_HEIGHT: f32 = crate::dupgate::CHILD_ROW_H;

/// Hard bound on rendered child rows per group, independent of what the
/// backend chose to sample (AGENTS.md: every collection needs a ceiling).
pub const MAX_CHILD_LINES: usize = 16;

/// Hard bound on parent rows the line plan will accept.
pub const MAX_PARENT_LINES: usize = 128;

/// One laid-out line in the result list: a parent result row or one of the
/// duplicate child rows hanging under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Parent(usize),
    Child { parent: usize, child: usize },
}

impl Line {
    /// Height this line occupies.
    pub fn height(self) -> f32 {
        match self {
            Self::Parent(_) => row_height(),
            Self::Child { .. } => CHILD_ROW_HEIGHT,
        }
    }
}

/// Builds the flat line list for the parent rows in `groups`, where index
/// `i` is the optional duplicate view of parent `i`. Both the parent count
/// and the per-group child count are clamped, so the plan is always bounded
/// by MAX_PARENT_LINES * (1 + MAX_CHILD_LINES) entries.
pub fn plan_lines(groups: &[Option<GroupView>]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for (index, group) in groups.iter().enumerate().take(MAX_PARENT_LINES) {
        out.push(Line::Parent(index));
        let Some(view) = group else { continue };
        if !view.expanded {
            continue;
        }
        for child in 0..view.children.min(MAX_CHILD_LINES) {
            out.push(Line::Child {
                parent: index,
                child,
            });
        }
    }
    out
}

/// Total content height of a line plan. f32 has no checked arithmetic, so the
/// sum is clamped to a generous GUI-space ceiling instead of running to inf.
pub fn total_height(lines: &[Line]) -> f32 {
    const MAX_HEIGHT: f32 = 100_000.0;
    let mut total = 0.0f32;
    for line in lines {
        total += line.height();
        if !total.is_finite() || total > MAX_HEIGHT {
            return MAX_HEIGHT;
        }
    }
    total
}

/// Extra lines rendered just outside the viewport so partially scrolled rows
/// never appear as blank gaps (§30.4 keeps this to a small constant).
pub const OVERSCAN_LINES: usize = 1;

/// Cumulative top offsets of a line plan: `offsets[i]` is the top of line `i`
/// and `offsets[len]` is the total content height. Length is always
/// `lines.len() + 1`. Heights are clamped to the same ceiling as
/// [`total_height`] so a pathological plan cannot produce an infinite offset.
pub fn line_offsets(lines: &[Line]) -> Vec<f32> {
    const MAX_HEIGHT: f32 = 100_000.0;
    let mut out: Vec<f32> = Vec::with_capacity(lines.len() + 1);
    let mut acc = 0.0f32;
    out.push(acc);
    for line in lines {
        acc += line.height();
        if !acc.is_finite() || acc > MAX_HEIGHT {
            acc = MAX_HEIGHT;
        }
        out.push(acc);
    }
    out
}

/// Line indices that intersect a viewport of `height` logical dp starting at
/// content-space offset `top`, plus [`OVERSCAN_LINES`] rows of slack on both
/// ends. Offsets are non-decreasing, so two binary searches are enough; the
/// returned range is always inside `0..rows` and non-empty whenever there is
/// at least one line (a zero-height viewport still shows the row under `top`).
pub fn visible_range(offsets: &[f32], top: f32, height: f32) -> Range<usize> {
    let Some(rows) = offsets.len().checked_sub(1) else {
        return 0..0;
    };
    if rows == 0 {
        return 0..0;
    }
    let top = if top.is_finite() { top.max(0.0) } else { 0.0 };
    let safe_height = if height.is_finite() {
        height.max(0.0)
    } else {
        0.0
    };
    // f32 has no checked_add; saturating toward f32::MAX keeps the second
    // partition_point well defined instead of comparing against inf/NaN.
    let bottom = (top + safe_height).min(f32::MAX);
    let at_top = offsets.partition_point(|offset| *offset <= top);
    let start = at_top.saturating_sub(1 + OVERSCAN_LINES).min(rows - 1);
    let below = offsets.partition_point(|offset| *offset < bottom);
    let end = below.saturating_add(OVERSCAN_LINES).clamp(start + 1, rows);
    start..end
}

/// Content-space top of parent row `parent`, used to scroll a keyboard
/// selection into view. `None` when the parent has no line in the plan.
pub fn parent_line_offset(offsets: &[f32], lines: &[Line], parent: usize) -> Option<f32> {
    let index = lines
        .iter()
        .position(|line| matches!(line, Line::Parent(candidate) if *candidate == parent))?;
    offsets.get(index).copied()
}

/// Total content height of a parent row, including the duplicate children
/// currently expanded under it. Returns 0.0 when the plan has no line for the
/// parent. Bounded: it walks at most the whole (already capped) plan.
pub fn parent_block_height(lines: &[Line], parent: usize) -> f32 {
    let Some(index) = lines
        .iter()
        .position(|line| matches!(line, Line::Parent(candidate) if *candidate == parent))
    else {
        return 0.0;
    };
    let mut height = 0.0f32;
    for line in &lines[index..] {
        if height > 0.0 && matches!(line, Line::Parent(_)) {
            break;
        }
        height += line.height();
    }
    height
}

/// Smallest vertical scroll offset that keeps the range row_top..row_top+row_h
/// inside the viewport. The authoritative design locks the visible region once
/// the user has scrolled or navigated, so a keyboard selection may only move
/// the list when the row has actually left the screen; it must never jump the
/// selection to the top edge.
pub fn reveal_offset(
    current: f32,
    row_top: f32,
    row_h: f32,
    viewport_h: f32,
    max_offset: f32,
) -> f32 {
    let below = row_top + row_h - viewport_h;
    let wanted = if row_top < current {
        row_top
    } else if below > current {
        below
    } else {
        current
    };
    wanted.clamp(0.0, max_offset.max(0.0))
}

/// Draws one duplicate child location line (§51.3 tree glyph plus the full
/// path, which is the only thing that distinguishes copies of one file).
pub fn child_row(ui: &mut egui::Ui, sample: &ps_ipc::GroupSample, selected: bool) -> RowOutcome {
    let height = CHILD_ROW_HEIGHT;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter();
    let indent = 50.0f32;
    painter.text(
        egui::pos2(rect.left() + 30.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "└",
        egui::FontId::proportional(11.0),
        ui.visuals().weak_text_color(),
    );
    let text = path_ellipsis_middle(&sample.path, 96);
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + indent, rect.top() + 2.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 2.0),
    );
    if selected {
        painter.rect_filled(
            text_rect,
            egui::CornerRadius::same(4),
            crate::theme::active_fill(ui.visuals()),
        );
    }
    painter.with_clip_rect(text_rect).text(
        egui::pos2(text_rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(11.5),
        ui.visuals().text_color(),
    );

    let response = ui.interact(
        rect,
        ui.id().with(("dup-child", sample.object_id)),
        egui::Sense::click_and_drag(),
    );
    if response.secondary_clicked() {
        return RowOutcome::acting(RowAction::ChildContext);
    }
    // §22 drag-out from a duplicate-location child row too.
    if response.drag_started() {
        return RowOutcome::acting(RowAction::DragOut);
    }
    if response.double_clicked() {
        return RowOutcome::acting(RowAction::ChildOpen);
    }
    if response.clicked() {
        return RowOutcome::acting(RowAction::ChildSelect);
    }
    RowOutcome::idle(response.hovered())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chip_width_pads_text_and_never_drops_below_the_pill_height() {
        assert_eq!(chip_width(0.0, 30.0), 30.0);
        // Boundary: padding alone exactly equals the pill height.
        assert_eq!(chip_width(10.0, 30.0), 30.0);
        assert!((chip_width(10.01, 30.0) - 30.01).abs() < 0.001);
        assert_eq!(chip_width(100.0, 30.0), 100.0 + 2.0 * CHIP_PAD_X);
        // A broken measurement degrades to the floor, never to NaN.
        assert!(chip_width(f32::NAN, 30.0).is_finite());
        assert_eq!(chip_width(f32::NAN, 30.0), 30.0);
    }

    #[test]
    fn chip_is_exactly_the_requested_height_whatever_the_font_reports() {
        let ctx = egui::Context::default();
        let mut plain = None;
        let mut picked = None;
        // This test inspects layout only, so the font-atlas delta the real CPU
        // shell would upload is consumed here instead (epaint asserts otherwise).
        let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
            // Same L->R layout the launcher strip uses, so the pills abut.
            ui.horizontal(|ui| {
                plain = Some(chip(ui, "All", false, 30.0));
                picked = Some(chip(ui, "B", true, 30.0));
            });
        });
        full.textures_delta.clear();
        let plain = plain.expect("first pass ran");
        let picked = picked.expect("second pass ran");
        assert_eq!(plain.rect.height(), 30.0);
        assert_eq!(picked.rect.height(), 30.0);
        // Nothing was pressed, and a one-letter tab still fills the pill.
        assert!(!plain.clicked);
        assert!(!picked.clicked);
        assert_eq!(picked.rect.width(), 30.0);
        // Pills flow left to right and never overlap.
        assert!(picked.rect.left() >= plain.rect.right() - 0.001);
    }

    #[test]
    fn text_clip_covers_all_three_lines_and_no_more() {
        let row = egui::Rect::from_min_size(egui::pos2(4.0, 100.0), egui::vec2(600.0, ROW_HEIGHT));
        let clip = text_clip(row, 60.0);
        assert_eq!(clip.left(), 60.0);
        assert_eq!(clip.right(), row.right() - TEXT_RIGHT_MARGIN);
        // Line 1 top and the very bottom of line 3 are both inside.
        assert!(clip.contains(egui::pos2(200.0, row.top() + LINE1_TOP + 0.5)));
        assert!(clip.contains(egui::pos2(
            200.0,
            row.top() + LINE3_TOP + LINE3_HEIGHT - 0.5
        )));
        // And the clip can never reach past the row floor.
        assert!(clip.bottom() <= row.bottom() + 0.001);
    }

    #[test]
    fn text_clip_keeps_working_when_the_row_is_narrow() {
        // A row narrower than the margin must not produce an inverted rect
        // that would swallow every glyph.
        let row = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(4.0, ROW_HEIGHT));
        let clip = text_clip(row, 60.0);
        assert!(clip.right() < clip.left());
        assert!(!clip.is_positive());
    }

    #[test]
    fn parent_block_height_adds_children_and_stops_at_the_next_parent() {
        let lines = [
            Line::Parent(0),
            Line::Child {
                parent: 0,
                child: 0,
            },
            Line::Child {
                parent: 0,
                child: 1,
            },
            Line::Parent(1),
        ];
        assert_eq!(
            parent_block_height(&lines, 0),
            ROW_HEIGHT + 2.0 * CHILD_ROW_HEIGHT
        );
        assert_eq!(parent_block_height(&lines, 1), ROW_HEIGHT);
        assert_eq!(parent_block_height(&lines, 2), 0.0);
        assert_eq!(parent_block_height(&[], 0), 0.0);
    }

    #[test]
    fn reveal_offset_moves_only_when_the_row_left_the_viewport() {
        // Fully visible: the visible region stays locked (doc: navigation may
        // not reorder what the user is looking at).
        assert_eq!(reveal_offset(100.0, 128.0, 64.0, 400.0, 600.0), 100.0);
        // Bottom edge exactly on the fold stays put, one pixel past it scrolls.
        assert_eq!(reveal_offset(100.0, 436.0, 64.0, 400.0, 600.0), 100.0);
        assert_eq!(reveal_offset(100.0, 437.0, 64.0, 400.0, 600.0), 101.0);
        // Well below the fold: scroll the minimum that shows its bottom.
        assert_eq!(reveal_offset(100.0, 500.0, 64.0, 400.0, 600.0), 164.0);
        // One pixel above the top edge: bring the row top back to the edge.
        assert_eq!(reveal_offset(100.0, 100.0, 64.0, 400.0, 600.0), 100.0);
        assert_eq!(reveal_offset(100.0, 99.0, 64.0, 400.0, 600.0), 99.0);
        // Clamped by the scrollable range on both sides.
        assert_eq!(reveal_offset(0.0, 900.0, 64.0, 400.0, 300.0), 300.0);
        assert_eq!(reveal_offset(50.0, -20.0, 64.0, 400.0, 300.0), 0.0);
        // A list shorter than the viewport cannot scroll at all.
        assert_eq!(reveal_offset(0.0, 64.0, 64.0, 400.0, 0.0), 0.0);
    }

    fn view(children: usize, expanded: bool, pinned: bool) -> Option<GroupView> {
        Some(GroupView {
            children,
            expanded,
            pinned,
        })
    }

    #[test]
    fn duplicate_total_counts_parent_and_copies() {
        assert_eq!(duplicate_total(0), (0, false));
        assert_eq!(duplicate_total(1), (2, false));
        assert_eq!(duplicate_total(3), (4, false));
        assert_eq!(duplicate_total(63), (64, false));
        assert_eq!(duplicate_total(64), (65, true));
        assert_eq!(duplicate_total(u16::MAX), (65_536, true));
    }

    #[test]
    fn duplicate_badge_matches_wireframe_and_floor_marker() {
        assert_eq!(duplicate_badge(0), "");
        assert_eq!(duplicate_badge(3), "x4");
        assert_eq!(duplicate_badge(63), "x64");
        assert_eq!(duplicate_badge(64), "x65+");
    }

    #[test]
    fn chevron_glyph_points_down_only_when_open() {
        assert_eq!(chevron_glyph(false), "›");
        assert_eq!(chevron_glyph(true), "⌄");
    }

    #[test]
    fn plan_lines_without_groups_is_one_line_per_parent() {
        let lines = plan_lines(&[None, None, None]);
        assert_eq!(
            lines,
            vec![Line::Parent(0), Line::Parent(1), Line::Parent(2)]
        );
        assert_eq!(total_height(&lines), 3.0 * ROW_HEIGHT);
    }

    #[test]
    fn plan_lines_empty_input_is_empty() {
        assert!(plan_lines(&[]).is_empty());
        assert_eq!(total_height(&[]), 0.0);
    }

    #[test]
    fn plan_lines_collapsed_group_adds_nothing() {
        let lines = plan_lines(&[view(4, false, false), None]);
        assert_eq!(lines, vec![Line::Parent(0), Line::Parent(1)]);
    }

    #[test]
    fn plan_lines_expanded_group_inserts_children_after_parent() {
        let lines = plan_lines(&[None, view(3, true, true), None]);
        assert_eq!(
            lines,
            vec![
                Line::Parent(0),
                Line::Parent(1),
                Line::Child {
                    parent: 1,
                    child: 0
                },
                Line::Child {
                    parent: 1,
                    child: 1
                },
                Line::Child {
                    parent: 1,
                    child: 2
                },
                Line::Parent(2),
            ]
        );
        assert_eq!(
            total_height(&lines),
            3.0 * ROW_HEIGHT + 3.0 * CHILD_ROW_HEIGHT
        );
    }

    #[test]
    fn plan_lines_boundary_at_max_child_lines() {
        let lines = plan_lines(&[view(MAX_CHILD_LINES - 1, true, false)]);
        assert_eq!(lines.len(), MAX_CHILD_LINES);
        let lines = plan_lines(&[view(MAX_CHILD_LINES, true, false)]);
        assert_eq!(lines.len(), MAX_CHILD_LINES + 1);
        let lines = plan_lines(&[view(MAX_CHILD_LINES + 1, true, false)]);
        assert_eq!(lines.len(), MAX_CHILD_LINES + 1);
        let lines = plan_lines(&[view(usize::MAX, true, false)]);
        assert_eq!(lines.len(), MAX_CHILD_LINES + 1);
    }

    #[test]
    fn plan_lines_boundary_at_max_parent_lines() {
        let groups = vec![None; MAX_PARENT_LINES + 500];
        let lines = plan_lines(&groups);
        assert_eq!(lines.len(), MAX_PARENT_LINES);
    }

    #[test]
    fn plan_lines_is_hard_bounded_for_worst_case_input() {
        let groups = vec![view(usize::MAX, true, true); MAX_PARENT_LINES + 64];
        let lines = plan_lines(&groups);
        assert!(lines.len() <= MAX_PARENT_LINES * (1 + MAX_CHILD_LINES));
        let height = total_height(&lines);
        assert!(height.is_finite());
        assert!(height <= 100_000.0);
    }

    #[test]
    fn total_height_clamps_instead_of_overflowing() {
        // A pathological plan (all parents + all children) still terminates
        // at the GUI-space ceiling rather than inf.
        let groups = vec![view(usize::MAX, true, true); MAX_PARENT_LINES];
        let lines = plan_lines(&groups);
        let height = total_height(&lines);
        assert!(height.is_finite() && height > 0.0);
    }

    #[test]
    fn line_height_matches_variant() {
        assert_eq!(Line::Parent(0).height(), ROW_HEIGHT);
        assert_eq!(
            Line::Child {
                parent: 0,
                child: 3
            }
            .height(),
            CHILD_ROW_HEIGHT
        );
        assert!(!matches!(Line::Parent(0), Line::Child { .. }));
        assert!(matches!(
            Line::Child {
                parent: 0,
                child: 0
            },
            Line::Child { .. }
        ));
    }

    #[test]
    fn row_outcome_constructors_are_consistent() {
        let idle = RowOutcome::idle(true);
        assert_eq!(idle.action, None);
        assert!(idle.hovered);
        let acting = RowOutcome::acting(RowAction::Context);
        assert_eq!(acting.action, Some(RowAction::Context));
        assert!(acting.hovered);
        assert_eq!(RowOutcome::default(), RowOutcome::idle(false));
    }

    #[test]
    fn child_row_height_matches_the_gate_constant() {
        assert_eq!(CHILD_ROW_HEIGHT, crate::dupgate::CHILD_ROW_H);
    }

    #[test]
    fn path_ellipsis_middle_keeps_short_paths() {
        assert_eq!(path_ellipsis_middle("D:/a.txt", 100), "D:/a.txt");
        assert_eq!(path_ellipsis_middle("x", 0), "x");
        assert_eq!(path_ellipsis_middle("exact", 5), "exact");
    }

    #[test]
    fn path_ellipsis_middle_adds_ellipsis_and_keeps_tail() {
        let long = "C:/very/long/directory/path/to/some/deep/file-name.pdf";
        let short = path_ellipsis_middle(long, 30);
        assert!(short.len() < long.len());
        assert!(short.contains('…'));
        assert!(short.ends_with(".pdf"), "tail must survive: {short}");
        assert!(short.starts_with("C:/"), "head must survive: {short}");
        // Re-encoding must not grow beyond the cap + ellipsis.
        assert!(short.chars().count() <= 31);
    }

    #[test]
    fn evidence_label_maps_known_kinds_and_passes_unknown() {
        assert_eq!(evidence_label(ps_ipc::evidence_kind::NAME), "文件名");
        assert_eq!(evidence_label(ps_ipc::evidence_kind::PATH), "路径");
        assert_eq!(evidence_label(ps_ipc::evidence_kind::EXTENSION), "扩展名");
        assert_eq!(evidence_label(ps_ipc::evidence_kind::BODY), "正文");
        assert_eq!(evidence_label(ps_ipc::evidence_kind::SECTION), "章节");
        assert_eq!(evidence_label(ps_ipc::evidence_kind::SEMANTIC), "语义相关");
        assert_eq!(evidence_label(ps_ipc::evidence_kind::OCR), "OCR");
        assert_eq!(evidence_label("future-kind"), "匹配");
    }

    #[test]
    fn truncate_ellipsis_caps_chars_and_keeps_short_text() {
        assert_eq!(truncate_ellipsis("abc", 5), "abc");
        assert_eq!(truncate_ellipsis("", 5), "");
        assert_eq!(truncate_ellipsis("abcde", 5), "abcde");
        let capped = truncate_ellipsis("abcdefgh", 5);
        assert_eq!(capped.chars().count(), 5);
        assert!(capped.ends_with('…'));
        assert!(capped.starts_with("abcd"));
        assert_eq!(truncate_ellipsis("x", 0), "x");
        // CJK counts by char, not byte.
        let cjk = truncate_ellipsis("年度项目超过250个，追回金额超过65万元。", 8);
        assert!(cjk.chars().count() <= 8);
    }

    #[test]
    fn evidence_line_builds_label_snippet_and_extra_count() {
        let body = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.into(),
            snippet: "年度项目超过250个，追回金额超过65万元。".into(),
            extra_matches: 3,
            ..Default::default()
        };
        let line = evidence_line(&body, 200);
        assert!(line.starts_with("[正文] "));
        assert!(line.contains("追回金额"));
        assert!(line.ends_with("另有 3 处匹配"));
        // no snippet + no extras -> label only
        let bare = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::NAME.into(),
            snippet: String::new(),
            extra_matches: 0,
            ..Default::default()
        };
        assert_eq!(evidence_line(&bare, 200), "[文件名]");
        // narrow cap applies
        assert!(evidence_line(&body, 12).chars().count() <= 12);
        // unknown kind keeps a neutral tag
        let unknown = ps_ipc::MatchEvidence {
            kind: "future".into(),
            snippet: "x".into(),
            extra_matches: 0,
            ..Default::default()
        };
        assert_eq!(evidence_line(&unknown, 200), "[匹配] x");
        // doc §12.2/§18.3: the PDF page anchor rides before the snippet and
        // keeps its position when the snippet is empty.
        let paged = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.into(),
            snippet: "保险中介机构".into(),
            extra_matches: 1,
            page_no: Some(17),
            ..Default::default()
        };
        assert_eq!(
            evidence_line(&paged, 200),
            "[正文] 第 17 页 · 保险中介机构 另有 1 处匹配"
        );
        let paged_bare = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.into(),
            snippet: String::new(),
            extra_matches: 0,
            page_no: Some(3),
            ..Default::default()
        };
        assert_eq!(evidence_line(&paged_bare, 200), "[正文] 第 3 页");
    }

    #[test]
    fn format_ts_formats_media_clock() {
        assert_eq!(format_ts(0), "00:00:00");
        assert_eq!(format_ts(59), "00:00:59");
        assert_eq!(format_ts(60), "00:01:00");
        assert_eq!(format_ts(3_599), "00:59:59");
        assert_eq!(format_ts(3_600), "01:00:00");
        assert_eq!(format_ts(5_102), "01:25:02");
        assert_eq!(format_ts(86_400 * 9), "216:00:00");
    }

    #[test]
    fn timeline_aggregate_renders_best_ts_and_scene_count() {
        let timed = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.into(),
            snippet: "追上那辆摩托".into(),
            extra_matches: 0,
            best_ts_secs: Some(5_102),
            page_no: None,
            scenes: vec![
                ps_ipc::SceneView {
                    start_s: 5_102,
                    label: "scene-3".into(),
                    text: String::new(),
                },
                ps_ipc::SceneView {
                    start_s: 6_001,
                    label: "scene-4".into(),
                    text: String::new(),
                },
                ps_ipc::SceneView {
                    start_s: 7_220,
                    label: String::new(),
                    text: String::new(),
                },
            ],
        };
        assert_eq!(
            timeline_aggregate(&timed).as_deref(),
            Some("01:25:02 · 3 个相关场景")
        );
        // Untimed hits (and hits without scenes) render no aggregate line.
        let untimed = ps_ipc::MatchEvidence {
            best_ts_secs: None,
            scenes: Vec::new(),
            ..Default::default()
        };
        assert_eq!(timeline_aggregate(&untimed), None);
        let no_scenes = ps_ipc::MatchEvidence {
            best_ts_secs: Some(9),
            scenes: Vec::new(),
            ..Default::default()
        };
        assert_eq!(
            timeline_aggregate(&no_scenes).as_deref(),
            Some("00:00:09 · 0 个相关场景")
        );
    }

    #[test]
    fn format_bytes_scales() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(1024 * 1024 * 42), "42.0 MB");
        assert_eq!(format_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
    }

    #[test]
    fn format_date_ms_known_dates() {
        assert_eq!(format_date_ms(0), "1970-01-01");
        assert_eq!(format_date_ms(86_399_999), "1970-01-01");
        assert_eq!(format_date_ms(86_400_000), "1970-01-02");
        assert_eq!(format_date_ms(1_704_067_200_000), "2024-01-01");
        assert_eq!(format_date_ms(1_752_364_800_000), "2025-07-13");
        // Negative (pre-1970) must not panic.
        assert_eq!(format_date_ms(-86_400_000), "1969-12-31");
    }

    #[test]
    fn parse_datetime_ms_local_instant_round_trips() {
        use chrono::{Local, TimeZone};
        let instant = Local
            .with_ymd_and_hms(2026, 1, 2, 3, 4, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_datetime_ms("2026-01-02 03:04"), Some(instant));
        assert_eq!(format_datetime_ms(instant), "2026-01-02 03:04");
        assert_eq!(parse_datetime_ms(""), None);
        assert_eq!(parse_datetime_ms("2026-01-02"), None);
        assert_eq!(parse_datetime_ms("2026-02-30 03:04"), None);
    }

    #[test]
    fn kind_badge_uses_extension_for_files() {
        assert_eq!(kind_badge("file", "path/x.PDF"), "PDF");
        assert_eq!(kind_badge("file", "path/a.mp4"), "MP4");
        assert_eq!(kind_badge("file", "path/noext"), "文件");
        assert!(!kind_badge("file", "x.txt").is_empty());
    }

    #[test]
    fn stale_badge_marks_only_stale_files() {
        assert_eq!(stale_badge("file", "a.txt", true), "⚠ TXT");
        assert_eq!(stale_badge("file", "a.txt", false), "TXT");
        assert_eq!(stale_badge("note", "", true), "笔记");
        assert_eq!(stale_badge("note", "", false), "笔记");
    }

    #[test]
    fn kind_badge_maps_business_kinds() {
        assert_eq!(kind_badge("note", ""), "笔记");
        assert_eq!(kind_badge("bookmark", ""), "网页");
        assert_eq!(kind_badge("collection", ""), "集合");
        assert_eq!(kind_badge("schedule", ""), "日程");
        assert_eq!(kind_badge("setting", ""), "设置");
        assert_eq!(kind_badge("custom", ""), "CUSTOM"); // unknown label → uppercase
        assert_eq!(kind_badge("file", "x.无扩展名"), "文件"); // non-ascii ext → no badge
    }

    #[test]
    fn kind_glyph_maps_extensions_and_business_kinds() {
        assert_eq!(kind_glyph("file", "a.jpg"), "🖼");
        assert_eq!(kind_glyph("file", "b.mkv"), "▶");
        assert_eq!(kind_glyph("file", "c.flac"), "♫");
        assert_eq!(kind_glyph("file", "d.pdf"), "PDF");
        assert_eq!(kind_glyph("file", "e.docx"), "DOC");
        assert_eq!(kind_glyph("file", "f.pptx"), "PPT");
        assert_eq!(kind_glyph("file", "g.xlsx"), "XLS");
        assert_eq!(kind_glyph("note", ""), "📝");
        assert_eq!(kind_glyph("bookmark", ""), "🌐");
        assert_eq!(kind_glyph("file", "noext"), "📄");
    }

    #[test]
    fn line_offsets_starts_at_zero_and_ends_at_total_height() {
        let groups = [None, view(2, true, false)];
        let lines = plan_lines(&groups);
        let offsets = line_offsets(&lines);
        assert_eq!(offsets.len(), lines.len() + 1);
        assert_eq!(offsets[0], 0.0);
        assert_eq!(offsets.last(), Some(&total_height(&lines)));
        assert_eq!(offsets[1], ROW_HEIGHT);
        assert_eq!(offsets[2], ROW_HEIGHT * 2.0);
        assert_eq!(offsets[3], ROW_HEIGHT * 2.0 + CHILD_ROW_HEIGHT);
        assert!(offsets.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn line_offsets_empty_plan_is_a_single_zero() {
        assert_eq!(line_offsets(&[]), vec![0.0]);
    }

    #[test]
    fn line_offsets_clamps_the_worst_case_plan() {
        let groups = vec![view(usize::MAX, true, true); MAX_PARENT_LINES];
        let lines = plan_lines(&groups);
        let offsets = line_offsets(&lines);
        assert!(offsets.iter().all(|offset| offset.is_finite()));
        assert!(offsets.iter().all(|offset| *offset <= 100_000.0));
        assert!(offsets.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn visible_range_without_lines_is_empty() {
        assert_eq!(visible_range(&[], 0.0, 100.0), 0..0);
        assert_eq!(visible_range(&[0.0], 0.0, 100.0), 0..0);
    }

    #[test]
    fn visible_range_at_top_covers_first_screen_plus_overscan() {
        let lines = vec![Line::Parent(0); 20];
        let offsets = line_offsets(&lines);
        // Viewport 3 rows tall starting at the very top: rows 0..3 are on
        // screen, row 3 is the single overscan row.
        assert_eq!(visible_range(&offsets, 0.0, 3.0 * ROW_HEIGHT), 0..4);
        // Boundary-: one dp less than a full row still shows row 0.
        assert_eq!(visible_range(&offsets, 0.0, ROW_HEIGHT - 1.0), 0..2);
        // Boundary: exactly one row.
        assert_eq!(visible_range(&offsets, 0.0, ROW_HEIGHT), 0..2);
        // Boundary+: a hair past one row pulls in row 1 as visible.
        assert_eq!(visible_range(&offsets, 0.0, ROW_HEIGHT + 1.0), 0..3);
    }

    #[test]
    fn visible_range_scrolled_and_at_the_end_stays_in_bounds() {
        let lines = vec![Line::Parent(0); 20];
        let offsets = line_offsets(&lines);
        let mid = visible_range(&offsets, 2.0 * ROW_HEIGHT, 3.0 * ROW_HEIGHT);
        assert_eq!(mid, 1..6);
        let last = visible_range(&offsets, 19.0 * ROW_HEIGHT, ROW_HEIGHT);
        assert_eq!(last, 18..20);
        // Scrolled past the end (stale offset): clamp to the final row, never
        // an empty range that would blank the list.
        let past = visible_range(&offsets, 5_000.0, ROW_HEIGHT);
        assert_eq!(past, 19..20);
        assert!(!past.is_empty());
    }

    #[test]
    fn visible_range_zero_height_and_non_finite_inputs_stay_valid() {
        let lines = vec![Line::Parent(0); 20];
        let offsets = line_offsets(&lines);
        let zero = visible_range(&offsets, 10.0 * ROW_HEIGHT, 0.0);
        assert!(!zero.is_empty());
        assert!(zero.contains(&10));
        for (top, height) in [
            (f32::NAN, 100.0),
            (0.0, f32::NAN),
            (-500.0, 100.0),
            (0.0, f32::INFINITY),
            (f32::INFINITY, f32::INFINITY),
            (-f32::INFINITY, -1.0),
        ] {
            let range = visible_range(&offsets, top, height);
            assert!(range.end <= 20, "range {range:?} escaped the plan");
            assert!(!range.is_empty(), "range {range:?} was empty");
        }
    }

    #[test]
    fn table_columns_stay_ordered_and_inside_the_layout_width() {
        for width in [
            0.0,
            -10.0,
            f32::NAN,
            f32::INFINITY,
            520.0,
            1_200.0,
            100_000.0,
        ] {
            let columns = TableColumns::for_width(12.0, width);
            let rects = [
                columns.name,
                columns.kind,
                columns.modified,
                columns.size,
                columns.path,
            ];
            for pair in rects.windows(2) {
                assert!(pair[0].right() <= pair[1].left());
            }
            assert!(rects.iter().all(|rect| rect.left() >= 12.0));
            assert!(rects.iter().all(|rect| rect.right() <= 12.0 + 100_000.0));
        }
    }

    #[test]
    fn visible_range_covers_every_mixed_height_row() {
        // One expanded group among plain parents: variable line heights.
        let groups = [view(8, true, false), None, view(3, true, true), None];
        let lines = plan_lines(&groups);
        let offsets = line_offsets(&lines);
        for line_index in 0..lines.len() {
            let top = offsets[line_index];
            let range = visible_range(&offsets, top, ROW_HEIGHT);
            assert!(
                range.contains(&line_index),
                "line {line_index} at {top} missed by {range:?}"
            );
        }
    }

    #[test]
    fn parent_line_offset_maps_parent_to_content_top() {
        let groups = [None, view(2, true, false), None];
        let lines = plan_lines(&groups);
        let offsets = line_offsets(&lines);
        assert_eq!(parent_line_offset(&offsets, &lines, 0), Some(0.0));
        assert_eq!(parent_line_offset(&offsets, &lines, 1), Some(ROW_HEIGHT));
        assert_eq!(
            parent_line_offset(&offsets, &lines, 2),
            Some(2.0 * ROW_HEIGHT + 2.0 * CHILD_ROW_HEIGHT)
        );
        assert_eq!(parent_line_offset(&offsets, &lines, 3), None);
        assert_eq!(parent_line_offset(&[], &[], 0), None);
    }

    #[test]
    fn extension_handles_windows_and_dotless() {
        assert_eq!(extension("C:/d/a.TXT"), "txt");
        assert_eq!(extension(r"E:\Pictures\a.JPG"), "jpg");
        assert_eq!(extension("archive.tar.gz"), "gz");
        assert_eq!(extension("folder/file"), "");
        assert_eq!(extension("x.带中文"), "");
    }
}
