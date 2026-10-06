//! Unified ownership for non-search GUI windows.
//!
//! The floating search viewport is intentionally kept dumb: no auxiliary
//! panel may change its geometry. Every auxiliary surface is registered here
//! so window identity, default geometry and open/close state cannot drift in
//! unrelated parts of `main.rs`. Panel business state remains owned by the
//! panel controllers; this module only owns window boundaries.

use crate::eframe::egui;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Stable identity for every auxiliary OS window.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AuxWindowId {
    Error,
    Onboarding,
    TagPrompt,
    FileBuffer,
    ActionPanel,
    QuickLook,
    MetaFilter,
    QueryBuilder,
    Sources,
    Collections,
    Schedules,
}

impl AuxWindowId {
    /// The complete registry. A new auxiliary window must be added here or it
    /// is rejected by construction.
    pub const ALL: [Self; 11] = [
        Self::Error,
        Self::Onboarding,
        Self::TagPrompt,
        Self::FileBuffer,
        Self::ActionPanel,
        Self::QuickLook,
        Self::MetaFilter,
        Self::QueryBuilder,
        Self::Sources,
        Self::Collections,
        Self::Schedules,
    ];

    /// The five user-controlled drawers that are mutually exclusive.
    pub const DRAWERS: [Self; 5] = [
        Self::MetaFilter,
        Self::QueryBuilder,
        Self::Sources,
        Self::Collections,
        Self::Schedules,
    ];

    fn metadata(self) -> (&'static str, &'static str, egui::Vec2) {
        match self {
            Self::Error => ("error-viewport", "注意", egui::vec2(360.0, 150.0)),
            Self::Onboarding => (
                "onboarding-viewport",
                "欢迎使用 OmniRepere",
                egui::vec2(460.0, 420.0),
            ),
            Self::TagPrompt => ("file-tag-viewport", "标签", egui::vec2(340.0, 220.0)),
            Self::FileBuffer => ("file-buffer-viewport", "文件缓冲", egui::vec2(520.0, 420.0)),
            Self::ActionPanel => ("action-panel-viewport", "操作", egui::vec2(380.0, 470.0)),
            Self::QuickLook => (
                "quick-look-viewport",
                "Quick Look",
                egui::vec2(620.0, 460.0),
            ),
            Self::MetaFilter => ("meta-filter-drawer", "更多筛选", egui::vec2(360.0, 520.0)),
            Self::QueryBuilder => (
                "query-builder-drawer",
                "高级查询 Builder",
                egui::vec2(430.0, 580.0),
            ),
            Self::Sources => ("sources-drawer", "来源", egui::vec2(430.0, 580.0)),
            Self::Collections => ("collections-drawer", "收藏", egui::vec2(430.0, 580.0)),
            Self::Schedules => ("schedules-drawer", "日程", egui::vec2(430.0, 580.0)),
        }
    }

    pub fn title(self) -> &'static str {
        self.metadata().1
    }

    pub fn size(self) -> egui::Vec2 {
        self.metadata().2
    }

    pub fn viewport_id(self) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(egui::Id::new(self.metadata().0))
    }
}

/// Per-window native-viewport bridge retained between frames.
///
/// `position` is a Windows virtual-desktop physical coordinate. Winit's
/// builder coordinates are logical and are interpreted against the monitor
/// where the window happens to be created, so the immediate host applies this
/// value directly after window creation and does not scale it again.
#[derive(Debug, Default)]
pub struct WindowRuntimeSlot {
    close_requested: AtomicBool,
    position: Option<egui::Vec2>,
}

/// One independent viewport created from the central registry.
#[derive(Clone)]
pub struct WindowFrame {
    id: AuxWindowId,
    runtime: Arc<WindowRuntimeSlot>,
}

impl WindowFrame {
    pub fn new(id: AuxWindowId, runtime: Arc<WindowRuntimeSlot>) -> Self {
        Self { id, runtime }
    }

    /// Shows an independent OS viewport. Returns true when the user closed it
    /// through the native title bar.
    pub fn show<F>(self, ctx: &egui::Context, mut contents: F) -> bool
    where
        F: FnMut(&mut egui::Ui),
    {
        let position = self.runtime.position;
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.id.title())
            .with_inner_size([self.id.size().x, self.id.size().y])
            .with_resizable(true)
            .with_decorations(true)
            .with_visible(
                std::env::var_os("PS_GUI_DIAGNOSTIC_HIDDEN").as_deref()
                    != Some(std::ffi::OsStr::new("1")),
            );
        if let Some(position) = position {
            builder = builder.with_position([position.x, position.y]);
        }
        let runtime = self.runtime.clone();
        ctx.show_viewport_immediate(self.id.viewport_id(), builder, |ui, _class| {
            if ui.input(|input| input.viewport().close_requested()) {
                runtime.close_requested.store(true, Ordering::Relaxed);
            }
            let visuals = ui.visuals().clone();
            let frame = egui::Frame::central_panel(&ui.style().clone())
                .inner_margin(egui::Margin::ZERO)
                .fill(visuals.panel_fill);
            egui::CentralPanel::default()
                .frame(frame)
                .show(ui, |ui| contents(ui));
        });
        self.runtime.close_requested.swap(false, Ordering::Relaxed)
    }
}

/// Bounded registry of auxiliary windows. `ALL` has 11 members, so both maps
/// can never exceed that fixed count.
#[derive(Default)]
pub struct AuxWindowManager {
    open: HashSet<AuxWindowId>,
    runtime: HashMap<AuxWindowId, Arc<WindowRuntimeSlot>>,
    positioned_viewports: HashSet<egui::ViewportId>,
}

impl AuxWindowManager {
    pub fn new() -> Self {
        let mut runtime = HashMap::with_capacity(AuxWindowId::ALL.len());
        for id in AuxWindowId::ALL {
            runtime.insert(id, Arc::new(WindowRuntimeSlot::default()));
        }
        Self {
            open: HashSet::new(),
            runtime,
            positioned_viewports: HashSet::new(),
        }
    }

    pub fn is_open(&self, id: AuxWindowId) -> bool {
        self.open.contains(&id)
    }

    pub fn any_drawer_open(&self) -> bool {
        AuxWindowId::DRAWERS.iter().any(|id| self.is_open(*id))
    }

    pub fn active_drawer(&self) -> Option<AuxWindowId> {
        AuxWindowId::DRAWERS
            .into_iter()
            .find(|id| self.is_open(*id))
    }

    /// Returns windows that currently own a runtime slot. Iteration order is
    /// irrelevant: every command is id-scoped and the registry is fixed-size.
    pub fn open_ids(&self) -> impl Iterator<Item = AuxWindowId> + '_ {
        self.open.iter().copied()
    }

    pub fn open(&mut self, id: AuxWindowId, anchor: Option<egui::Pos2>) -> bool {
        if self.open.insert(id) {
            let slot = Arc::new(WindowRuntimeSlot {
                close_requested: AtomicBool::new(false),
                position: anchor.map(egui::Pos2::to_vec2),
            });
            self.runtime.insert(id, slot);
            self.positioned_viewports.remove(&id.viewport_id());
            return true;
        }
        false
    }

    pub fn close(&mut self, id: AuxWindowId) -> bool {
        if self.open.remove(&id) {
            self.positioned_viewports.remove(&id.viewport_id());
            true
        } else {
            false
        }
    }

    pub fn take_close_requested(&self, id: AuxWindowId) -> bool {
        self.runtime
            .get(&id)
            .is_some_and(|runtime| runtime.close_requested.swap(false, Ordering::Relaxed))
    }

    pub fn toggle(&mut self, id: AuxWindowId, anchor: Option<egui::Pos2>) -> bool {
        if self.is_open(id) {
            self.close(id)
        } else {
            self.open(id, anchor)
        }
    }

    /// Makes one drawer active and closes the other four.
    pub fn set_drawer(&mut self, id: AuxWindowId, anchor: Option<egui::Pos2>) -> bool {
        debug_assert!(AuxWindowId::DRAWERS.contains(&id));
        if self.is_open(id) {
            return !self.close(id);
        }
        let changed = AuxWindowId::DRAWERS
            .into_iter()
            .any(|other| other != id && self.close(other));
        changed | self.open(id, anchor)
    }

    pub fn close_all_drawers(&mut self) -> bool {
        AuxWindowId::DRAWERS.into_iter().any(|id| self.close(id))
    }

    pub fn frame(&self, id: AuxWindowId) -> WindowFrame {
        let runtime = self.runtime.get(&id).cloned().unwrap_or_else(|| {
            Arc::new(WindowRuntimeSlot {
                close_requested: AtomicBool::new(false),
                position: None,
            })
        });
        WindowFrame::new(id, runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_registry_has_unique_titles_sizes_and_viewports() {
        let titles: HashSet<_> = AuxWindowId::ALL.iter().map(|id| (*id).title()).collect();
        let viewport_ids: HashSet<_> = AuxWindowId::ALL
            .iter()
            .map(|id| (*id).viewport_id())
            .collect();
        assert_eq!(titles.len(), AuxWindowId::ALL.len());
        assert_eq!(viewport_ids.len(), AuxWindowId::ALL.len());
        for id in AuxWindowId::ALL {
            assert!(id.size().x > 0.0);
            assert!(id.size().y > 0.0);
        }
    }

    #[test]
    fn drawers_are_mutually_exclusive_and_explicitly_closable() {
        let mut windows = AuxWindowManager::default();
        let anchor = egui::pos2(100.0, 80.0);
        assert!(windows.set_drawer(AuxWindowId::Sources, Some(anchor)));
        assert!(windows.is_open(AuxWindowId::Sources));
        assert!(!windows.set_drawer(AuxWindowId::Sources, Some(anchor)));
        assert!(windows.set_drawer(AuxWindowId::QueryBuilder, Some(anchor)));
        assert!(windows.is_open(AuxWindowId::QueryBuilder));
        assert_eq!(
            windows
                .active_drawer()
                .expect("exclusive drawer should remain active"),
            AuxWindowId::QueryBuilder
        );
        assert!(windows.close(AuxWindowId::QueryBuilder));
        assert!(!windows.any_drawer_open());
    }

    #[test]
    fn runtime_is_recreated_only_on_open() {
        let mut windows = AuxWindowManager::default();
        assert!(windows.open(AuxWindowId::Error, None));
        let first = windows.frame(AuxWindowId::Error);
        assert!(windows.close(AuxWindowId::Error));
        assert!(windows.open(AuxWindowId::Error, None));
        let second = windows.frame(AuxWindowId::Error);
        assert!(!Arc::ptr_eq(&first.runtime, &second.runtime));
    }

    #[test]
    fn open_ids_exposes_only_runtime_backed_windows() {
        let mut windows = AuxWindowManager::default();
        assert_eq!(windows.open_ids().count(), 0);
        assert!(windows.open(AuxWindowId::Error, None));
        assert!(windows.open(AuxWindowId::Schedules, None));
        let ids: HashSet<_> = windows.open_ids().collect();
        assert_eq!(
            ids,
            HashSet::from([AuxWindowId::Error, AuxWindowId::Schedules])
        );
        assert!(windows.close(AuxWindowId::Error));
        assert_eq!(
            windows.open_ids().collect::<Vec<_>>(),
            vec![AuxWindowId::Schedules]
        );
    }
}
