use std::{
  cell::{Ref, RefCell, RefMut},
  collections::VecDeque,
  rc::Rc,
};

use anyhow::Context;
use uuid::Uuid;
use wm_common::{
  ContainerDto, GapsConfig, TilingDirection, WorkspaceConfig, WorkspaceDto,
};
use wm_platform::{Rect, RectDelta};

use crate::{
  impl_common_getters, impl_container_debug,
  impl_tiling_direction_getters,
  models::{
    Container, DirectionContainer, TilingContainer, WindowContainer,
  },
  traits::{CommonGetters, PositionGetters, TilingDirectionGetters},
};

#[derive(Clone)]
pub struct Workspace(Rc<RefCell<WorkspaceInner>>);

#[derive(Debug)]
struct WorkspaceInner {
  id: Uuid,
  parent: Option<Container>,
  children: VecDeque<Container>,
  child_focus_order: VecDeque<Uuid>,
  config: WorkspaceConfig,
  gaps_config: GapsConfig,
  tiling_direction: TilingDirection,
  auto_layout_enabled: bool,
  auto_layout_name: String,
  smart_direction_enabled: bool,
  has_runtime_layout_override: bool,
  has_runtime_direction_override: bool,
}

impl Workspace {
  pub fn new(
    config: WorkspaceConfig,
    gaps_config: GapsConfig,
    tiling_direction: TilingDirection,
  ) -> Self {
    let workspace = WorkspaceInner {
      id: Uuid::new_v4(),
      parent: None,
      children: VecDeque::new(),
      child_focus_order: VecDeque::new(),
      config,
      gaps_config,
      tiling_direction,
      auto_layout_enabled: false,
      auto_layout_name: "bsp".to_string(),
      smart_direction_enabled: false,
      has_runtime_layout_override: false,
      has_runtime_direction_override: false,
    };

    Self(Rc::new(RefCell::new(workspace)))
  }

  /// Underlying config for the workspace.
  pub fn config(&self) -> WorkspaceConfig {
    self.0.borrow().config.clone()
  }

  /// Update the underlying config for the workspace.
  pub fn set_config(&self, config: WorkspaceConfig) {
    self.0.borrow_mut().config = config;
  }

  /// Whether this workspace is currently controlled by a live auto layout.
  pub fn auto_layout_enabled(&self) -> bool {
    self.0.borrow().auto_layout_enabled
  }

  /// Name of the selected layout for this workspace.
  pub fn auto_layout_name(&self) -> String {
    self.0.borrow().auto_layout_name.clone()
  }

  /// Whether new manual insertions choose their split direction by aspect.
  pub fn smart_direction_enabled(&self) -> bool {
    self.0.borrow().smart_direction_enabled
  }

  /// Whether runtime layout controls have overridden config for this
  /// workspace.
  pub fn has_runtime_layout_override(&self) -> bool {
    self.0.borrow().has_runtime_layout_override
  }

  /// Whether runtime split-direction controls have overridden config.
  pub fn has_runtime_direction_override(&self) -> bool {
    self.0.borrow().has_runtime_direction_override
  }

  /// Updates live layout state and records it as a runtime override.
  pub fn set_auto_layout_state(&self, enabled: bool, name: String) {
    let mut inner = self.0.borrow_mut();
    inner.auto_layout_enabled = enabled;
    inner.auto_layout_name = name;
    inner.has_runtime_layout_override = true;
  }

  /// Updates smart-direction state and records it as a runtime override.
  pub fn set_smart_direction_state(&self, enabled: bool) {
    let mut inner = self.0.borrow_mut();
    inner.smart_direction_enabled = enabled;
    inner.has_runtime_direction_override = true;
  }

  /// Initializes layout state from the current config without marking it
  /// as runtime state.
  pub fn initialize_layout_state(
    &self,
    auto_layout_enabled: bool,
    auto_layout_name: String,
    smart_direction_enabled: bool,
  ) {
    let mut inner = self.0.borrow_mut();
    inner.auto_layout_enabled = auto_layout_enabled;
    inner.auto_layout_name = auto_layout_name;
    inner.smart_direction_enabled = smart_direction_enabled;
    inner.has_runtime_layout_override = false;
    inner.has_runtime_direction_override = false;
  }

  /// Updates auto-layout defaults without changing runtime override
  /// markers.
  pub fn set_layout_config_state(&self, enabled: bool, name: String) {
    let mut inner = self.0.borrow_mut();
    inner.auto_layout_enabled = enabled;
    inner.auto_layout_name = name;
  }

  /// Updates split-direction defaults without changing runtime override
  /// markers.
  pub fn set_direction_config_state(&self, enabled: bool) {
    self.0.borrow_mut().smart_direction_enabled = enabled;
  }

  /// Clears runtime override markers after reapplying config.
  pub fn clear_layout_overrides(&self) {
    let mut inner = self.0.borrow_mut();
    inner.has_runtime_layout_override = false;
    inner.has_runtime_direction_override = false;
  }

  /// Whether the workspace is currently displayed by the parent monitor.
  pub fn is_displayed(&self) -> bool {
    self
      .monitor()
      .and_then(|monitor| monitor.displayed_workspace())
      .is_some_and(|workspace| workspace.id() == self.id())
  }

  pub fn set_gaps_config(&self, gaps_config: GapsConfig) {
    self.0.borrow_mut().gaps_config = gaps_config;
  }

  /// Effective outer gaps for this workspace.
  ///
  /// Uses `single_window_outer_gap` when the workspace has a single tiling
  /// window, otherwise falls back to `outer_gap`.
  pub fn outer_gaps(&self) -> RectDelta {
    let is_single_window = self.tiling_children().nth(1).is_none();

    let gaps_config = &self.0.borrow().gaps_config;
    let gaps = if is_single_window {
      gaps_config
        .single_window_outer_gap
        .as_ref()
        .unwrap_or(&gaps_config.outer_gap)
    } else {
      &gaps_config.outer_gap
    };

    // TODO: Should this be scaled by the monitor's DPI?
    gaps.clone()
  }

  /// Gets the bounds of a workspace with the given outer gap config.
  fn workspace_rect_with_gap_config(
    &self,
    outer_gaps: &RectDelta,
  ) -> anyhow::Result<Rect> {
    let monitor =
      self.monitor().context("Workspace has no parent monitor.")?;

    let gaps_config = &self.0.borrow().gaps_config;
    let scale_factor = if gaps_config.scale_with_dpi {
      monitor.native_properties().scale_factor
    } else {
      1.
    };

    // Get the delta between the monitor's bounds and its working area.
    let monitor_bounds = monitor.native_properties().bounds;
    let working_area_delta = monitor
      .native_properties()
      .working_area
      .delta(&monitor_bounds);

    Ok(
      monitor_bounds
        // Scale the gaps if `scale_with_dpi` is enabled. Outer gap config
        // values can be a percentage (relative to the monitor bounds), so
        // the outer gap delta needs to be applied prior to the working
        // area delta.
        .apply_delta(&outer_gaps.inverse(), Some(scale_factor))
        .apply_delta(&working_area_delta, None),
    )
  }

  /// Gets the maximum bounds of a workspace considering both `outer_gap`
  /// and `single_window_outer_gap` config values.
  pub fn max_workspace_rect(&self) -> anyhow::Result<Rect> {
    let gaps_config = &self.0.borrow().gaps_config;

    // Get the workspace rect using `outer_gap`.
    let multi_window_rect =
      self.workspace_rect_with_gap_config(&gaps_config.outer_gap)?;

    let Some(single_gap) = &gaps_config.single_window_outer_gap else {
      return Ok(multi_window_rect);
    };

    // Get the workspace rect using `single_window_outer_gap`.
    let single_window_rect =
      self.workspace_rect_with_gap_config(single_gap)?;

    Ok(multi_window_rect.union(&single_window_rect))
  }

  pub fn to_dto(&self) -> anyhow::Result<ContainerDto> {
    let rect = self.to_rect()?;
    let config = self.config();

    let children = self
      .children()
      .iter()
      .map(CommonGetters::to_dto)
      .try_collect()?;

    Ok(ContainerDto::Workspace(WorkspaceDto {
      id: self.id(),
      name: config.name,
      display_name: config.display_name,
      parent_id: self.parent().map(|parent| parent.id()),
      children,
      child_focus_order: self.0.borrow().child_focus_order.clone().into(),
      has_focus: self.has_focus(None),
      is_displayed: self.is_displayed(),
      width: rect.width(),
      height: rect.height(),
      x: rect.x(),
      y: rect.y(),
      tiling_direction: self.tiling_direction(),
    }))
  }
}

impl_container_debug!(Workspace);
impl_common_getters!(Workspace);
impl_tiling_direction_getters!(Workspace);

impl PositionGetters for Workspace {
  fn to_rect(&self) -> anyhow::Result<Rect> {
    self.workspace_rect_with_gap_config(&self.outer_gaps())
  }
}

impl std::fmt::Display for Workspace {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(
      f,
      "Workspace(name={}, tiling_direction={:?})",
      self.config().name,
      self.tiling_direction(),
    )
  }
}
