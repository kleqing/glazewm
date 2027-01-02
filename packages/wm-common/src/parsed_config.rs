use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wm_platform::{
  Color, CornerStyle, Key, Keybinding, LengthUnit, LengthValue,
  OpacityValue, Rect, RectDelta,
};

use crate::{app_command::InvokeCommand, TilingDirection};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct ParsedConfig {
  pub binding_modes: Vec<BindingModeConfig>,
  pub gaps: GapsConfig,
  pub general: GeneralConfig,
  /// Initial split direction for new workspaces.
  pub initial_tiling_direction: InitialTilingDirection,
  pub auto_layout: AutoLayoutConfig,
  pub smart_direction: SmartDirectionConfig,
  pub layout: BTreeMap<String, LayoutNodeConfig>,
  pub keybindings: Vec<KeybindingConfig>,
  pub window_behavior: WindowBehaviorConfig,
  pub window_effects: WindowEffectsConfig,
  pub window_rules: Vec<WindowRuleConfig>,
  pub workspaces: Vec<WorkspaceConfig>,
}

/// Initial split direction to use when a workspace is created.
#[derive(
  Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum InitialTilingDirection {
  /// Choose horizontal or vertical based on the target monitor's
  /// orientation.
  #[default]
  Default,
  /// Place the first pair of tiled windows side by side.
  Horizontal,
  /// Place the first pair of tiled windows one above the other.
  Vertical,
}

impl InitialTilingDirection {
  /// Resolves the tiling direction for a monitor with the given rect.
  ///
  /// `Default` picks `Vertical` for portrait monitors and `Horizontal` for
  /// landscape monitors. Explicit values are returned unchanged.
  #[must_use]
  pub fn resolve(self, monitor_rect: &Rect) -> TilingDirection {
    match self {
      Self::Default => {
        if monitor_rect.height() > monitor_rect.width() {
          TilingDirection::Vertical
        } else {
          TilingDirection::Horizontal
        }
      }
      Self::Horizontal => TilingDirection::Horizontal,
      Self::Vertical => TilingDirection::Vertical,
    }
  }
}

/// Runtime layout defaults and workspace-specific overrides.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct AutoLayoutConfig {
  /// Whether automatic layouts start enabled on every workspace by
  /// default.
  pub enabled: bool,

  /// Layout name used when a workspace does not specify another layout.
  pub default: String,

  /// Whether runtime layout choices are restored after restarting
  /// GlazeWM.
  pub remember_state: bool,

  /// Ordered layout names used by `cycle-auto-layout`.
  pub cycle: Vec<String>,

  /// Initial layout settings keyed by workspace name.
  pub per_workspace: BTreeMap<String, WorkspaceLayoutOverride>,
}

impl Default for AutoLayoutConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      default: "bsp".to_string(),
      remember_state: false,
      cycle: vec![
        "columns".to_string(),
        "rows".to_string(),
        "bsp".to_string(),
        "spiral".to_string(),
        "master".to_string(),
        "centered_master".to_string(),
        "right_main".to_string(),
        "bottom_stack".to_string(),
        "grid".to_string(),
      ],
      per_workspace: BTreeMap::new(),
    }
  }
}

/// Workspace-specific auto-layout override.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum WorkspaceLayoutOverride {
  /// Selects a layout while inheriting the global enabled setting.
  Layout(String),
  /// Overrides the enabled state, layout name, or both.
  Settings {
    enabled: Option<bool>,
    layout: Option<String>,
  },
}

/// Optional automatic split-axis behavior for newly inserted windows.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct SmartDirectionConfig {
  /// Whether to choose the split direction from the focused tile's
  /// aspect.
  pub enabled: bool,

  /// Workspace-specific overrides for automatic split direction.
  pub per_workspace: BTreeMap<String, bool>,
}

/// One node in a declarative custom layout tree.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct LayoutNodeConfig {
  /// Friendly name shown in the tray menu; only valid on the root node.
  pub display_name: Option<String>,

  /// Fraction of the parent allocated to this node; omitted on the root.
  pub size: Option<LengthValue>,

  /// Split axis; present only for nodes with children.
  pub direction: Option<crate::TilingDirection>,

  /// Child regions. Empty children make this node a window slot.
  pub children: Vec<LayoutNodeConfig>,
}

impl ParsedConfig {
  /// Validates custom layout trees and all layout names referenced by
  /// config.
  pub fn validate_layouts(&self) -> anyhow::Result<()> {
    for (name, layout) in &self.layout {
      if is_builtin_layout(name) {
        anyhow::bail!(
          "Custom layout '{name}' conflicts with a built-in layout name."
        );
      }

      validate_layout_node(layout, true, name, 0)?;
    }

    let mut names = vec![self.auto_layout.default.as_str()];
    names.extend(self.auto_layout.per_workspace.values().filter_map(
      |override_config| match override_config {
        WorkspaceLayoutOverride::Layout(name) => Some(name.as_str()),
        WorkspaceLayoutOverride::Settings { layout, .. } => {
          layout.as_deref()
        }
      },
    ));

    for name in names {
      if !self.has_layout(name) {
        anyhow::bail!("Unknown auto layout '{name}'.");
      }
    }

    for workspace in self.smart_direction.per_workspace.keys() {
      if !self.workspaces.iter().any(|item| &item.name == workspace) {
        anyhow::bail!(
          "Smart direction references undefined workspace '{workspace}'."
        );
      }
    }

    for workspace in self.auto_layout.per_workspace.keys() {
      if !self.workspaces.iter().any(|item| &item.name == workspace) {
        anyhow::bail!(
          "Auto layout references undefined workspace '{workspace}'."
        );
      }
    }

    Ok(())
  }

  /// Whether a layout name refers to a built-in or configured custom
  /// layout.
  #[must_use]
  pub fn has_layout(&self, name: &str) -> bool {
    is_builtin_layout(name) || self.layout.contains_key(name)
  }

  /// Human-readable label for a built-in or custom layout.
  #[must_use]
  pub fn layout_display_name(&self, name: &str) -> String {
    if let Some(display_name) = self
      .layout
      .get(name)
      .and_then(|layout| layout.display_name.as_deref())
      .filter(|display_name| !display_name.trim().is_empty())
    {
      return display_name.to_string();
    }

    match name {
      "columns" => "Columns".to_string(),
      "rows" => "Rows".to_string(),
      "bsp" | "dwindle" => "BSP".to_string(),
      "spiral" => "Spiral".to_string(),
      "fibonacci" => "Fibonacci".to_string(),
      "master" => "Master + Stack".to_string(),
      "centered_master" => "Centered Master".to_string(),
      "right_main" => "Right Main".to_string(),
      "bottom_stack" => "Bottom Stack".to_string(),
      "grid" => "Grid".to_string(),
      _ => name.to_string(),
    }
  }

  /// All available layouts in tray display order, paired with friendly
  /// display labels.
  #[must_use]
  pub fn available_layouts(&self) -> Vec<(String, String)> {
    let builtins = [
      "columns",
      "rows",
      "bsp",
      "spiral",
      "fibonacci",
      "master",
      "centered_master",
      "right_main",
      "bottom_stack",
      "grid",
    ];

    builtins
      .into_iter()
      .map(|name| (name.to_string(), self.layout_display_name(name)))
      .chain(
        self
          .layout
          .keys()
          .map(|name| (name.clone(), self.layout_display_name(name))),
      )
      .collect()
  }

  /// Resolves the initial enabled state and layout name for a workspace.
  #[must_use]
  pub fn auto_layout_for_workspace(
    &self,
    workspace: &str,
  ) -> (bool, String) {
    let mut enabled = self.auto_layout.enabled;
    let mut layout = self.auto_layout.default.clone();

    if let Some(override_config) =
      self.auto_layout.per_workspace.get(workspace)
    {
      match override_config {
        WorkspaceLayoutOverride::Layout(name) => layout.clone_from(name),
        WorkspaceLayoutOverride::Settings {
          enabled: workspace_enabled,
          layout: workspace_layout,
        } => {
          if let Some(value) = workspace_enabled {
            enabled = *value;
          }
          if let Some(value) = workspace_layout {
            layout.clone_from(value);
          }
        }
      }
    }

    (enabled, layout)
  }

  /// Resolves the initial smart-direction state for a workspace.
  #[must_use]
  pub fn smart_direction_for_workspace(&self, workspace: &str) -> bool {
    self
      .smart_direction
      .per_workspace
      .get(workspace)
      .copied()
      .unwrap_or(self.smart_direction.enabled)
  }
}

/// Returns whether `name` is implemented by GlazeWM itself.
#[must_use]
pub fn is_builtin_layout(name: &str) -> bool {
  matches!(
    name,
    "columns"
      | "rows"
      | "bsp"
      | "dwindle"
      | "spiral"
      | "fibonacci"
      | "master"
      | "centered_master"
      | "right_main"
      | "bottom_stack"
      | "grid"
  )
}

fn validate_layout_node(
  node: &LayoutNodeConfig,
  is_root: bool,
  layout_name: &str,
  depth: usize,
) -> anyhow::Result<()> {
  const MAX_LAYOUT_DEPTH: usize = 64;
  if depth > MAX_LAYOUT_DEPTH {
    anyhow::bail!(
      "Custom layout '{layout_name}' exceeds the maximum depth of {MAX_LAYOUT_DEPTH}."
    );
  }

  if is_root && node.size.is_some() {
    anyhow::bail!("Custom layout '{layout_name}' root cannot set size.");
  }

  if !is_root && node.display_name.is_some() {
    anyhow::bail!(
      "Custom layout '{layout_name}' display_name can only be set on the root node."
    );
  }

  if node
    .display_name
    .as_deref()
    .is_some_and(|display_name| display_name.trim().is_empty())
  {
    anyhow::bail!(
      "Custom layout '{layout_name}' display_name cannot be empty."
    );
  }

  if !is_root {
    let Some(size) = &node.size else {
      anyhow::bail!(
        "Every child in custom layout '{layout_name}' needs a size."
      );
    };

    if size.unit != LengthUnit::Percentage
      || !size.amount.is_finite()
      || size.amount <= 0.0
    {
      anyhow::bail!(
        "Custom layout '{layout_name}' sizes must be positive percentages."
      );
    }
  }

  if node.children.is_empty() {
    if node.direction.is_some() {
      anyhow::bail!(
        "Leaf nodes in custom layout '{layout_name}' cannot set direction."
      );
    }
    return Ok(());
  }

  if node.direction.is_none() {
    anyhow::bail!(
      "Split nodes in custom layout '{layout_name}' need direction."
    );
  }

  if node.children.len() < 2 {
    anyhow::bail!(
      "Split nodes in custom layout '{layout_name}' need at least two children."
    );
  }

  let total_size = node
    .children
    .iter()
    .filter_map(|child| child.size.as_ref())
    .map(|size| size.amount)
    .sum::<f32>();

  if !total_size.is_finite() || (total_size - 1.0).abs() > 0.001 {
    anyhow::bail!(
      "Child sizes in custom layout '{layout_name}' must total 100%."
    );
  }

  for child in &node.children {
    validate_layout_node(child, false, layout_name, depth + 1)?;
  }

  Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct BindingModeConfig {
  /// Name of the binding mode.
  pub name: String,

  /// Display name of the binding mode.
  #[serde(default)]
  pub display_name: Option<String>,

  /// Keybindings that will be active when the binding mode is active.
  #[serde(default)]
  pub keybindings: Vec<KeybindingConfig>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct GapsConfig {
  /// Whether to scale the gaps with the DPI of the monitor.
  pub scale_with_dpi: bool,

  /// Gap between adjacent windows.
  pub inner_gap: LengthValue,

  /// Gap between windows and the screen edge.
  pub outer_gap: RectDelta,

  /// Gap between window and the screen edge if there is only one window
  /// in the workspace
  pub single_window_outer_gap: Option<RectDelta>,
}

impl Default for GapsConfig {
  fn default() -> Self {
    GapsConfig {
      scale_with_dpi: true,
      inner_gap: LengthValue::from_px(0),
      outer_gap: RectDelta::new(
        LengthValue::from_px(0),
        LengthValue::from_px(0),
        LengthValue::from_px(0),
        LengthValue::from_px(0),
      ),
      single_window_outer_gap: None,
    }
  }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct GeneralConfig {
  /// Config for automatically moving the cursor.
  pub cursor_jump: CursorJumpConfig,

  /// Whether to automatically focus windows underneath the cursor.
  pub focus_follows_cursor: bool,

  /// Whether to switch back and forth between the previously focused
  /// workspace when focusing the current workspace.
  pub toggle_workspace_on_refocus: bool,

  /// Commands to run when the WM has started (e.g. to run a script or
  /// launch another application).
  pub startup_commands: Vec<InvokeCommand>,

  /// Commands to run just before the WM is shutdown.
  pub shutdown_commands: Vec<InvokeCommand>,

  /// Commands to run after the WM config has reloaded.
  pub config_reload_commands: Vec<InvokeCommand>,

  /// How windows should be hidden when switching workspaces.
  #[serde(deserialize_with = "deserialize_hide_method")]
  pub hide_method: HideMethod,

  /// Affects which windows get shown in the native Windows taskbar.
  pub show_all_in_taskbar: bool,

  /// Controls which applications receive system-wide keybindings.
  pub exclusive_apps: ExclusiveAppsConfig,
}

impl Default for GeneralConfig {
  fn default() -> Self {
    GeneralConfig {
      cursor_jump: CursorJumpConfig::default(),
      focus_follows_cursor: false,
      toggle_workspace_on_refocus: true,
      startup_commands: vec![],
      shutdown_commands: vec![],
      config_reload_commands: vec![],
      hide_method: {
        #[cfg(target_os = "macos")]
        {
          HideMethod::PlaceInCorner
        }
        #[cfg(not(target_os = "macos"))]
        {
          HideMethod::Cloak
        }
      },
      show_all_in_taskbar: false,
      exclusive_apps: ExclusiveAppsConfig::default(),
    }
  }
}

/// Configures application-specific keybinding exclusions.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct ExclusiveAppsConfig {
  /// Whether application keybinding exclusions start enabled.
  pub enabled: bool,

  /// Keybindings for toggling application keybinding exclusions.
  #[serde(
    default = "default_exclusive_apps_bindings",
    deserialize_with = "deserialize_bindings",
    serialize_with = "serialize_bindings"
  )]
  pub bindings: Vec<Keybinding>,

  /// Window match rules for applications that receive keybindings
  /// directly.
  pub apps: Vec<ExclusiveAppConfig>,
}

impl Default for ExclusiveAppsConfig {
  fn default() -> Self {
    ExclusiveAppsConfig {
      enabled: false,
      bindings: default_exclusive_apps_bindings(),
      apps: Vec::new(),
    }
  }
}

/// Returns the default toggle binding (`alt+e`).
fn default_exclusive_apps_bindings() -> Vec<Keybinding> {
  Keybinding::new(vec![Key::Alt, Key::E])
    .ok()
    .into_iter()
    .collect()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct CursorJumpConfig {
  /// Whether to automatically move the cursor on the specified trigger.
  pub enabled: bool,

  /// Trigger for cursor jump.
  pub trigger: CursorJumpTrigger,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorJumpTrigger {
  #[default]
  MonitorFocus,
  WindowFocus,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HideMethod {
  Hide,
  #[default]
  Cloak,
  PlaceInCorner,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct KeybindingConfig {
  /// Keyboard shortcut to trigger the keybinding.
  #[serde(
    deserialize_with = "deserialize_bindings",
    serialize_with = "serialize_bindings"
  )]
  pub bindings: Vec<Keybinding>,

  /// WM commands to run when the keybinding is triggered.
  pub commands: Vec<InvokeCommand>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct WindowBehaviorConfig {
  /// New windows are created in this state whenever possible.
  pub initial_state: InitialWindowState,

  /// Whether new tiling windows are inserted beside the tiling window
  /// under the cursor when the target workspace is not using a live auto
  /// layout.
  pub cursor_based_insertion: bool,

  /// Whether tiled windows that declare a maximum size too small for
  /// their tiling rect should be moved to floating.
  pub respect_max_size_constraints: bool,

  /// When auto-floated windows follow workspace switches on their
  /// monitor.
  pub max_size_floating_follow_workspace: MaxSizeFloatingFollowWorkspace,

  /// Sets the default options for when a new window is created. This also
  /// changes the defaults for when the state change commands, like
  /// `set_floating`, are used without any flags.
  pub state_defaults: WindowStateDefaultsConfig,
}

#[derive(
  Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum MaxSizeFloatingFollowWorkspace {
  Never,
  Always,
  #[default]
  WhenOnTop,
}

impl MaxSizeFloatingFollowWorkspace {
  /// Gets whether a compact player should follow a workspace switch.
  #[must_use]
  pub fn should_follow(self, shown_on_top: bool) -> bool {
    match self {
      Self::Never => false,
      Self::Always => true,
      Self::WhenOnTop => shown_on_top,
    }
  }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InitialWindowState {
  #[default]
  Tiling,
  Floating,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct WindowStateDefaultsConfig {
  pub floating: FloatingStateConfig,
  pub fullscreen: FullscreenStateConfig,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct FloatingStateConfig {
  /// Whether to center new floating windows.
  pub centered: bool,

  /// Whether to show floating windows as always on top.
  pub shown_on_top: bool,
}

impl Default for FloatingStateConfig {
  fn default() -> Self {
    FloatingStateConfig {
      centered: true,
      shown_on_top: false,
    }
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct FullscreenStateConfig {
  /// Whether to prefer fullscreen windows to be maximized.
  pub maximized: bool,

  /// Whether to show fullscreen windows as always on top.
  pub shown_on_top: bool,
}

impl Default for FullscreenStateConfig {
  fn default() -> Self {
    FullscreenStateConfig {
      maximized: true,
      shown_on_top: false,
    }
  }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct WindowEffectsConfig {
  /// Visual effects to apply to the focused window.
  pub focused_window: WindowEffectConfig,

  /// Visual effects to apply to non-focused windows.
  pub other_windows: WindowEffectConfig,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct WindowEffectConfig {
  /// Config for optionally applying a colored border.
  pub border: BorderEffectConfig,

  /// Config for optionally hiding the title bar.
  pub hide_title_bar: HideTitleBarEffectConfig,

  /// Config for optionally changing the corner style.
  pub corner_style: CornerEffectConfig,

  /// Config for optionally applying transparency.
  pub transparency: TransparencyEffectConfig,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct BorderEffectConfig {
  /// Whether to enable the effect.
  pub enabled: bool,

  /// Color of the window border.
  pub color: Color,
}

impl Default for BorderEffectConfig {
  fn default() -> Self {
    BorderEffectConfig {
      enabled: false,
      color: Color {
        r: 140,
        g: 190,
        b: 255,
        a: 255,
      },
    }
  }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct HideTitleBarEffectConfig {
  /// Whether to enable the effect.
  pub enabled: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct CornerEffectConfig {
  /// Whether to enable the effect.
  pub enabled: bool,

  /// Style of the window corners.
  pub style: CornerStyle,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct TransparencyEffectConfig {
  /// Whether to enable the effect.
  pub enabled: bool,

  /// The opacity to apply.
  pub opacity: OpacityValue,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct WindowRuleConfig {
  pub commands: Vec<InvokeCommand>,

  #[serde(rename = "match")]
  pub match_window: Vec<WindowMatchConfig>,

  #[serde(default = "default_window_rule_on")]
  pub on: Vec<WindowRuleEvent>,

  #[serde(default = "default_bool::<true>")]
  pub run_once: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct WindowMatchConfig {
  pub window_process: Option<MatchType>,
  pub window_class: Option<MatchType>,
  pub window_title: Option<MatchType>,
}

/// Configures a keybinding exclusion rule and its optional tray label.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct ExclusiveAppConfig {
  /// Friendly name shown in the system tray instead of selector values.
  pub display_name: Option<String>,
  pub window_process: Option<MatchType>,
  pub window_class: Option<MatchType>,
  pub window_title: Option<MatchType>,
}

/// Due to limitations in `serde_yaml`, we need to use an untagged enum
/// instead of a regular enum for serialization. Using a regular enum
/// causes issues with flow-style objects in YAML.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum MatchType {
  Equals { equals: String },
  Includes { includes: String },
  Regex { regex: String },
  NotEquals { not_equals: String },
  NotRegex { not_regex: String },
}

impl MatchType {
  /// Whether the given value is a match for the match type.
  #[must_use]
  pub fn is_match(&self, value: &str) -> bool {
    match self {
      MatchType::Equals { equals } => value == equals,
      MatchType::Includes { includes } => value.contains(includes),
      MatchType::Regex { regex } => {
        regex::Regex::new(regex).is_ok_and(|re| re.is_match(value))
      }
      MatchType::NotEquals { not_equals } => value != not_equals,
      MatchType::NotRegex { not_regex } => {
        regex::Regex::new(not_regex).is_ok_and(|re| !re.is_match(value))
      }
    }
  }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowRuleEvent {
  /// When a window receives native focus.
  Focus,

  /// When a window is initially managed.
  Manage,

  /// When the title of a window changes.
  TitleChange,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct WorkspaceConfig {
  pub name: String,

  #[serde(default)]
  pub display_name: Option<String>,

  #[serde(default)]
  pub bind_to_monitor: Option<u32>,

  #[serde(default = "default_bool::<false>")]
  pub keep_alive: bool,
}

/// Helper function for setting a default value for a boolean field.
const fn default_bool<const V: bool>() -> bool {
  V
}

/// Helper function for setting a default value for window rule events.
fn default_window_rule_on() -> Vec<WindowRuleEvent> {
  vec![WindowRuleEvent::Manage, WindowRuleEvent::TitleChange]
}

/// Helper function for serializing a vector of keybindings.
///
/// Returns a vector of strings (e.g. `["cmd+shift+a", "ctrl+shift+b"]`).
fn serialize_bindings<S>(
  bindings: &[Keybinding],
  serializer: S,
) -> Result<S::Ok, S::Error>
where
  S: serde::Serializer,
{
  let binding_strings: Vec<String> = bindings
    .iter()
    .map(|binding| {
      binding
        .keys()
        .iter()
        .map(|key| key.to_string().to_lowercase())
        .collect::<Vec<_>>()
        .join("+")
    })
    .collect();

  binding_strings.serialize(serializer)
}

/// Helper function for deserializing a vector of strings into keybindings.
///
/// Returns a vector of [`Keybinding`].
fn deserialize_bindings<'de, D>(
  deserializer: D,
) -> Result<Vec<Keybinding>, D::Error>
where
  D: serde::de::Deserializer<'de>,
{
  let s: Vec<&str> = serde::de::Deserialize::deserialize(deserializer)?;
  s.iter()
    .map(|keybinding_str| {
      let keys: Vec<Key> = keybinding_str
        .split('+')
        .map(|key| {
          key.trim().parse().or_else(|_| Key::try_from_literal(key))
        })
        .collect::<Result<Vec<Key>, _>>()
        .map_err(serde::de::Error::custom)?;

      Keybinding::new(keys).map_err(serde::de::Error::custom)
    })
    .collect()
}

/// Helper function for deserializing [`HideMethod`].
///
/// On macOS, [`HideMethod::Hide`] and [`HideMethod::Cloak`] are not valid
/// and are automatically converted to [`HideMethod::PlaceInCorner`].
fn deserialize_hide_method<'de, D>(
  deserializer: D,
) -> Result<HideMethod, D::Error>
where
  D: serde::de::Deserializer<'de>,
{
  // LINT: The deserialized value is ignored on macOS, but we still want
  // to produce an error for invalid values.
  #[allow(unused_variables)]
  let method = HideMethod::deserialize(deserializer)?;

  #[cfg(target_os = "macos")]
  {
    Ok(HideMethod::PlaceInCorner)
  }

  #[cfg(not(target_os = "macos"))]
  {
    Ok(method)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn resolves_explicit_tiling_directions() {
    let landscape = Rect::from_xy(0, 0, 1920, 1080);

    assert_eq!(
      InitialTilingDirection::Horizontal.resolve(&landscape),
      TilingDirection::Horizontal
    );
    assert_eq!(
      InitialTilingDirection::Vertical.resolve(&landscape),
      TilingDirection::Vertical
    );
  }

  #[test]
  fn max_size_constraint_setting_is_off_by_default() {
    assert!(!WindowBehaviorConfig::default().respect_max_size_constraints);
  }

  #[test]
  fn max_size_floating_workspace_policy_parses_and_defaults() {
    let defaults: WindowBehaviorConfig =
      serde_yaml::from_str("{}").unwrap();
    assert_eq!(
      defaults.max_size_floating_follow_workspace,
      MaxSizeFloatingFollowWorkspace::WhenOnTop
    );
    for (name, on_top, expected) in [
      ("never", false, false),
      ("never", true, false),
      ("always", false, true),
      ("always", true, true),
      ("when_on_top", false, false),
      ("when_on_top", true, true),
    ] {
      let config: WindowBehaviorConfig = serde_yaml::from_str(&format!(
        "respect_max_size_constraints: true\nmax_size_floating_follow_workspace: {name}"
      )).unwrap();
      assert!(config.respect_max_size_constraints);
      assert_eq!(
        config
          .max_size_floating_follow_workspace
          .should_follow(on_top),
        expected
      );
    }
    assert!(serde_yaml::from_str::<WindowBehaviorConfig>(
      "max_size_floating_follow_workspace: invalid"
    )
    .is_err());
  }

  #[test]
  fn resolves_default_tiling_direction_from_monitor_shape() {
    let landscape = Rect::from_xy(0, 0, 1920, 1080);
    let portrait = Rect::from_xy(0, 0, 1080, 1920);
    let square = Rect::from_xy(0, 0, 1080, 1080);

    assert_eq!(
      InitialTilingDirection::Default.resolve(&landscape),
      TilingDirection::Horizontal
    );
    assert_eq!(
      InitialTilingDirection::Default.resolve(&portrait),
      TilingDirection::Vertical
    );
    assert_eq!(
      InitialTilingDirection::Default.resolve(&square),
      TilingDirection::Horizontal
    );
  }
}
