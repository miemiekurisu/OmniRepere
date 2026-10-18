//! One DPI coordinate boundary for ps-gui.
//!
//! egui is logical points, winit/Win32 are physical pixels, and each monitor or
//! HWND can use a different scale. UI code never multiplies by DPI; it deals
//! only in points. Conversion happens once, at an OS boundary, using the scale
//! and origin of the same window/monitor that owns the point.

/// Lowest scale accepted from OS or UI measurements.
pub const MIN_SCALE: f32 = 0.25;
/// Highest scale accepted from OS or UI measurements.
pub const MAX_SCALE: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinateError {
    /// Non-finite coordinates cannot be safely converted to pixels.
    NonFinite,
    /// The OS/UI scale is outside the supported range.
    InvalidScale,
    /// The point or resulting size exceeds an OS signed range.
    OutOfRange,
}

/// Clamps a logical point to an OS signed physical coordinate.
pub fn logical_point_to_physical(
    point: egui::Pos2,
    ui_origin: egui::Pos2,
    scale: f32,
) -> Result<(i32, i32), CoordinateError> {
    let scale = validate_scale(scale)?;
    let x = logical_component_to_physical(f64::from(point.x + ui_origin.x), scale)?;
    let y = logical_component_to_physical(f64::from(point.y + ui_origin.y), scale)?;
    Ok((x, y))
}

fn validate_scale(scale: f32) -> Result<f32, CoordinateError> {
    if !scale.is_finite() {
        return Err(CoordinateError::InvalidScale);
    }
    if scale < MIN_SCALE || scale > MAX_SCALE {
        return Err(CoordinateError::InvalidScale);
    }
    Ok(scale)
}

fn logical_component_to_physical(value: f64, scale: f32) -> Result<i32, CoordinateError> {
    if !value.is_finite() {
        return Err(CoordinateError::NonFinite);
    }
    let scaled = value * f64::from(scale);
    let bound = f64::from(i32::MAX) - 1.0;
    if !scaled.is_finite() || scaled < -bound || scaled > bound {
        return Err(CoordinateError::OutOfRange);
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(scaled.round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_logical_window_points_using_one_window_scale() {
        let point = egui::Pos2::new(10.0, 20.0);
        let origin = egui::Pos2::new(5.0, -3.0);
        assert_eq!(
            logical_point_to_physical(point, origin, 1.25).expect("valid scale"),
            (19, 21)
        );
    }

    #[test]
    fn rejects_non_finite_or_out_of_range_points() {
        let bad = egui::Pos2::new(f32::INFINITY, 0.0);
        assert_eq!(
            logical_point_to_physical(bad, egui::Pos2::ZERO, 1.0),
            Err(CoordinateError::NonFinite)
        );
        let far = egui::Pos2::new(9.0e18, 0.0);
        assert_eq!(
            logical_point_to_physical(far, egui::Pos2::ZERO, 1.0),
            Err(CoordinateError::OutOfRange)
        );
    }

    #[test]
    fn rejects_invalid_scale() {
        assert_eq!(
            logical_point_to_physical(egui::Pos2::ZERO, egui::Pos2::ZERO, 0.0),
            Err(CoordinateError::InvalidScale)
        );
        assert_eq!(
            logical_point_to_physical(egui::Pos2::ZERO, egui::Pos2::ZERO, 9.0),
            Err(CoordinateError::InvalidScale)
        );
    }
}
