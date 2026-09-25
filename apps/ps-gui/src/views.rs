//! views — egui row/panel rendering helpers plus pure display projection
//! functions. The GUI authority doc mandates stable row heights (§9.3), a
//! fixed set of visual tokens (§31) and NO internal ranking numbers (§11.4),
//! so all numeric score/badge logic lives here and is unit-tested.

use eframe::egui;
use ps_ipc::SearchHit;

/// Standard launcher result row height in logical dp (doc §31.2: 60–72).
pub const ROW_HEIGHT: f32 = 64.0;

/// What a click on a result row requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    Select,
    Open,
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
pub fn result_row(
    ui: &mut egui::Ui,
    hit: &SearchHit,
    texture: Option<&egui::TextureHandle>,
    selected: bool,
) -> Option<RowAction> {
    let height = ROW_HEIGHT;
    let width = ui.available_width();
    let (rect, _response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let painter = ui.painter();

    // Selection + hover background (accent-tinted, calm – doc §31).
    let fill = if selected {
        ui.visuals().selection.bg_fill
    } else if ui.rect_contains_pointer(rect) {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else if ui.visuals().dark_mode {
        egui::Color32::from_rgb(32, 34, 38)
    } else {
        egui::Color32::WHITE
    };
    painter.rect_filled(rect, egui::CornerRadius::same(6), fill);
    if selected {
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(6),
            egui::Stroke::new(1.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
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

    // Text block: title line + path line, clipped to the row.
    let text_left = icon_rect.right() + 8.0;
    let text_right = rect.right() - 10.0;
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(text_left, rect.top() + 8.0),
        egui::pos2(text_right, rect.bottom() - 8.0),
    );
    let clipped = painter.with_clip_rect(text_rect);
    clipped.text(
        egui::pos2(text_left, rect.top() + 9.0),
        egui::Align2::LEFT_TOP,
        hit.name.as_str(),
        egui::FontId::proportional(14.0),
        ui.visuals().strong_text_color(),
    );
    let line2 = path_ellipsis_middle(&hit.path, 90);
    clipped.text(
        egui::pos2(text_left, rect.top() + 33.0),
        egui::Align2::LEFT_TOP,
        line2,
        egui::FontId::proportional(11.5),
        ui.visuals().weak_text_color(),
    );

    // Right-side badges (duplicate count – doc §13.1; never a score).
    if hit.duplicates > 0 {
        let badge = if hit.duplicates >= 64 {
            "重复 64+".to_owned()
        } else {
            format!("重复 {}", hit.duplicates)
        };
        let badge_rect = egui::Rect::from_min_size(
            egui::pos2(text_right - 10.0 - 56.0, rect.top() + 25.0),
            egui::vec2(56.0, 16.0),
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

    let response = ui.interact(
        rect,
        ui.id().with(("row", hit.object_id)),
        egui::Sense::click(),
    );
    if response.double_clicked() {
        Some(RowAction::Open)
    } else if response.clicked() {
        Some(RowAction::Select)
    } else {
        None
    }
}

fn kind_glyph(kind: &str, path: &str) -> &'static str {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn kind_badge_uses_extension_for_files() {
        assert_eq!(kind_badge("file", "path/x.PDF"), "PDF");
        assert_eq!(kind_badge("file", "path/a.mp4"), "MP4");
        assert_eq!(kind_badge("file", "path/noext"), "文件");
        assert!(!kind_badge("file", "x.txt").is_empty());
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
    fn extension_handles_windows_and_dotless() {
        assert_eq!(extension("C:/d/a.TXT"), "txt");
        assert_eq!(extension(r"E:\Pictures\a.JPG"), "jpg");
        assert_eq!(extension("archive.tar.gz"), "gz");
        assert_eq!(extension("folder/file"), "");
        assert_eq!(extension("x.带中文"), "");
    }
}
