#[cfg(target_os = "windows")]
use std::path::Path;
use std::{
  collections::{BTreeMap, HashMap},
  env, fs,
  path::PathBuf,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use wm_common::{
  ExclusiveAppConfig, InvokeCommand, KeybindingConfig, MatchType,
  ParsedConfig, WindowMatchConfig, WindowRuleConfig, WindowRuleEvent,
  WorkspaceConfig,
};

use crate::{
  models::{Monitor, WindowContainer, Workspace},
  traits::{CommonGetters, WindowGetters},
};

/// Resource string for the sample config file.
const SAMPLE_CONFIG: &str =
  include_str!("../../../resources/assets/sample-config.yaml");

#[derive(Debug)]
pub struct UserConfig {
  /// Path to the user config file.
  pub path: PathBuf,

  /// Parsed user config value.
  pub value: ParsedConfig,

  /// Unparsed user config string.
  pub value_str: String,

  /// Runtime layout state restored when `remember_state` is enabled.
  runtime_layout_state: BTreeMap<String, SavedWorkspaceLayoutState>,

  /// Separate file used for runtime layout state persistence.
  runtime_layout_state_path: PathBuf,

  /// Hashmap of window rule event types (e.g. `WindowRuleEvent::Manage`)
  /// and the corresponding window rules of that type.
  window_rules_by_event: HashMap<WindowRuleEvent, Vec<WindowRuleConfig>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "snake_case")]
struct SavedWorkspaceLayoutState {
  enabled: bool,
  layout: String,
  smart_direction: bool,
}

/// Returns the platform-specific directory used for `GlazeWM` user files.
///
/// Windows uses `%USERPROFILE%/.config/glazewm`. macOS keeps the legacy
/// `~/.glzr/glazewm` directory.
pub fn default_config_dir() -> anyhow::Result<PathBuf> {
  let home_dir =
    home::home_dir().context("Unable to get home directory.")?;

  #[cfg(target_os = "windows")]
  {
    Ok(home_dir.join(".config").join("glazewm"))
  }

  #[cfg(not(target_os = "windows"))]
  {
    Ok(home_dir.join(".glzr").join("glazewm"))
  }
}

/// Returns the legacy Windows config path used before the default
/// directory moved to `%USERPROFILE%/.config/glazewm`.
#[cfg(target_os = "windows")]
fn legacy_config_path() -> anyhow::Result<PathBuf> {
  Ok(
    home::home_dir()
      .context("Unable to get home directory.")?
      .join(".glzr")
      .join("glazewm")
      .join("config.yaml"),
  )
}

/// Resolves the default config path and migrates a legacy Windows config
/// when needed.
///
/// If the new config does not exist but the legacy config does, the legacy
/// config and its runtime layout state are copied to the new location. The
/// legacy files are kept so that an older `GlazeWM` installation can still
/// use them. If the copy fails, the legacy path is returned so the
/// existing config is not lost.
fn resolve_default_config_path() -> anyhow::Result<PathBuf> {
  let config_path = default_config_dir()?.join("config.yaml");

  #[cfg(target_os = "windows")]
  {
    let legacy_config_path = legacy_config_path()?;

    if !config_path.exists() && legacy_config_path.exists() {
      match migrate_legacy_config(&legacy_config_path, &config_path) {
        Ok(()) => {
          tracing::info!(
            from = %legacy_config_path.display(),
            to = %config_path.display(),
            "Copied legacy config to the new default location."
          );
        }
        Err(error) => {
          tracing::warn!(
            from = %legacy_config_path.display(),
            to = %config_path.display(),
            "Unable to copy legacy config: {error}. Using legacy config."
          );
          return Ok(legacy_config_path);
        }
      }
    }
  }

  Ok(config_path)
}

/// Copies a legacy Windows config and its runtime layout state to the new
/// default directory.
#[cfg(target_os = "windows")]
fn migrate_legacy_config(
  legacy_config_path: &Path,
  config_path: &Path,
) -> anyhow::Result<()> {
  let legacy_dir = legacy_config_path
    .parent()
    .context("Invalid legacy config path.")?;
  let config_dir = config_path.parent().context("Invalid config path.")?;

  fs::create_dir_all(config_dir).with_context(|| {
    format!("Unable to create directory {}.", config_dir.display())
  })?;

  copy_file_atomically(legacy_config_path, config_path)?;

  let legacy_state_path = legacy_dir.join("auto-layout-state.yaml");
  let state_path = config_dir.join("auto-layout-state.yaml");

  if legacy_state_path.exists() && !state_path.exists() {
    if let Err(error) =
      copy_file_atomically(&legacy_state_path, &state_path)
    {
      tracing::warn!(
        path = %legacy_state_path.display(),
        "Unable to copy auto layout state: {error}"
      );
    }
  }

  Ok(())
}

/// Copies a file via a temporary file so a failed copy does not leave a
/// partially written destination file.
#[cfg(target_os = "windows")]
fn copy_file_atomically(
  source: &Path,
  destination: &Path,
) -> anyhow::Result<()> {
  let temp_path = destination.with_extension("yaml.tmp");

  fs::copy(source, &temp_path).with_context(|| {
    format!(
      "Unable to copy {} to {}.",
      source.display(),
      temp_path.display()
    )
  })?;

  if let Err(error) = fs::rename(&temp_path, destination) {
    let _ = fs::remove_file(&temp_path);
    return Err(error).with_context(|| {
      format!(
        "Unable to move {} to {}.",
        temp_path.display(),
        destination.display()
      )
    });
  }

  Ok(())
}

impl UserConfig {
  /// Creates an instance of `UserConfig`. Reads and validates the user
  /// config from the given path.
  ///
  /// Creates a new config file from sample if it doesn't exist.
  pub fn new(config_path: Option<PathBuf>) -> anyhow::Result<Self> {
    let config_path = match config_path
      .or_else(|| env::var("GLAZEWM_CONFIG_PATH").ok().map(PathBuf::from))
    {
      Some(config_path) => config_path,
      None => resolve_default_config_path()?,
    };

    let (config_value, config_str) = Self::read(&config_path)?;

    let runtime_layout_state_path = config_path
      .parent()
      .context("Invalid config path.")?
      .join("auto-layout-state.yaml");
    let runtime_layout_state = if config_value.auto_layout.remember_state {
      match fs::read_to_string(&runtime_layout_state_path) {
        Ok(state) => serde_yaml::from_str(&state)
          .context("Unable to read auto layout runtime state.")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
          BTreeMap::new()
        }
        Err(error) => {
          return Err(error)
            .context("Unable to read auto layout runtime state.")
        }
      }
    } else {
      BTreeMap::new()
    };

    let window_rules_by_event = Self::window_rules_by_event(&config_value);

    Ok(Self {
      path: config_path,
      value: config_value,
      value_str: config_str,
      runtime_layout_state,
      runtime_layout_state_path,
      window_rules_by_event,
    })
  }

  /// Reads and validates the user config from the given path.
  ///
  /// Creates a new config file from sample if it doesn't exist.
  fn read(
    config_path: &PathBuf,
  ) -> anyhow::Result<(ParsedConfig, String)> {
    if !config_path.exists() {
      Self::create_sample(config_path)?;
    }

    let config_str = fs::read_to_string(config_path)
      .context("Unable to read config file.")?;

    // TODO: Improve error formatting of serde_yaml errors. Something
    // similar to https://github.com/AlexanderThaller/format_serde_error
    let config_value: ParsedConfig = serde_yaml::from_str(&config_str)?;
    config_value.validate_layouts()?;
    Self::validate_exclusive_apps(&config_value)?;

    Ok((config_value, config_str))
  }

  /// Validates application exclusion rules and their toggle bindings.
  fn validate_exclusive_apps(config: &ParsedConfig) -> anyhow::Result<()> {
    let exclusive_apps = &config.general.exclusive_apps;

    for (index, app) in exclusive_apps.apps.iter().enumerate() {
      if app.window_process.is_none()
        && app.window_class.is_none()
        && app.window_title.is_none()
      {
        anyhow::bail!(
          "Application match rule {} must define at least one of `window_process`, `window_class`, or `window_title`.",
          index + 1
        );
      }
    }

    Ok(())
  }

  /// Initializes a new config file from the sample config resource.
  fn create_sample(config_path: &PathBuf) -> Result<()> {
    let parent_dir =
      config_path.parent().context("Invalid config path.")?;

    fs::create_dir_all(parent_dir).with_context(|| {
      format!("Unable to create directory {}.", config_path.display())
    })?;

    fs::write(config_path, SAMPLE_CONFIG).with_context(|| {
      format!("Unable to write to {}.", config_path.display())
    })?;

    Ok(())
  }

  pub fn reload(&mut self) -> anyhow::Result<()> {
    let (config_value, config_str) = Self::read(&self.path)?;

    self.window_rules_by_event =
      Self::window_rules_by_event(&config_value);
    self.value = config_value;
    self.value_str = config_str;

    if !self.value.auto_layout.remember_state {
      self.runtime_layout_state.clear();
    }

    Ok(())
  }

  /// Resolves initial runtime layout state, including an optional saved
  /// state.
  pub fn auto_layout_for_workspace(
    &self,
    workspace: &str,
  ) -> (bool, String, bool) {
    if self.value.auto_layout.remember_state {
      if let Some(saved) = self.runtime_layout_state.get(workspace) {
        if self.value.has_layout(&saved.layout) {
          return (
            saved.enabled,
            saved.layout.clone(),
            saved.smart_direction,
          );
        }
      }
    }

    let (enabled, layout) =
      self.value.auto_layout_for_workspace(workspace);
    (
      enabled,
      layout,
      self.value.smart_direction_for_workspace(workspace),
    )
  }

  /// Whether a workspace has a valid saved runtime state to restore.
  pub fn has_saved_auto_layout_state(&self, workspace: &str) -> bool {
    self.value.auto_layout.remember_state
      && self
        .runtime_layout_state
        .get(workspace)
        .is_some_and(|saved| self.value.has_layout(&saved.layout))
  }

  /// Writes runtime layout choices to a separate file when persistence is
  /// enabled.
  pub fn save_runtime_layouts(
    &mut self,
    workspaces: &[Workspace],
  ) -> anyhow::Result<()> {
    if !self.value.auto_layout.remember_state {
      return Ok(());
    }

    self.runtime_layout_state = workspaces
      .iter()
      .filter(|workspace| {
        workspace.has_runtime_layout_override()
          || workspace.has_runtime_direction_override()
      })
      .map(|workspace| {
        (
          workspace.config().name,
          SavedWorkspaceLayoutState {
            enabled: workspace.auto_layout_enabled(),
            layout: workspace.auto_layout_name(),
            smart_direction: workspace.smart_direction_enabled(),
          },
        )
      })
      .collect();

    let contents = serde_yaml::to_string(&self.runtime_layout_state)?;
    fs::write(&self.runtime_layout_state_path, contents).with_context(
      || {
        format!(
          "Unable to save auto layout state to {}.",
          self.runtime_layout_state_path.display()
        )
      },
    )
  }

  fn default_window_rules(
    config_value: &ParsedConfig,
  ) -> Vec<WindowRuleConfig> {
    let mut window_rules = Vec::new();

    let floating_defaults =
      &config_value.window_behavior.state_defaults.floating;

    // Default float rules.
    window_rules.push(WindowRuleConfig {
      commands: vec![InvokeCommand::SetFloating {
        centered: Some(floating_defaults.centered),
        shown_on_top: Some(floating_defaults.shown_on_top),
        x_pos: None,
        y_pos: None,
        width: None,
        height: None,
      }],
      match_window: vec![
        WindowMatchConfig {
          window_class: Some(MatchType::Equals { equals:
          // W10/W11 system dialog shown when moving and deleting files.
          "OperationStatusWindow".to_string(),
        }),
          ..WindowMatchConfig::default()
        },
        WindowMatchConfig {
          window_class: Some(MatchType::Equals { equals:
          // W10/W11 system dialogs (e.g. File Explorer save/open dialog).
          "#32770".to_string(),
        }),
          ..WindowMatchConfig::default()
        },
      ],
      on: vec![WindowRuleEvent::Manage],
      run_once: true,
    });

    // Default ignore rules.
    window_rules.push(WindowRuleConfig {
      commands: vec![InvokeCommand::Ignore],
      match_window: vec![
        WindowMatchConfig {
          window_process: Some(MatchType::Equals {
            equals: "SearchApp".to_string(),
          }),
          ..WindowMatchConfig::default()
        },
        WindowMatchConfig {
          window_process: Some(MatchType::Equals {
            equals: "SearchHost".to_string(),
          }),
          ..WindowMatchConfig::default()
        },
        WindowMatchConfig {
          window_process: Some(MatchType::Equals {
            equals: "ShellExperienceHost".to_string(),
          }),
          ..WindowMatchConfig::default()
        },
        WindowMatchConfig {
          window_process: Some(MatchType::Equals {
            // W10/11 start menu.
            equals: "StartMenuExperienceHost".to_string(),
          }),
          ..WindowMatchConfig::default()
        },
        WindowMatchConfig {
          window_process: Some(MatchType::Equals {
            // W10/11 screen snipping tool.
            equals: "ScreenClippingHost".to_string(),
          }),
          ..WindowMatchConfig::default()
        },
        WindowMatchConfig {
          window_process: Some(MatchType::Equals {
            // W11 lock screen.
            equals: "LockApp".to_string(),
          }),
          ..WindowMatchConfig::default()
        },
      ],
      on: vec![WindowRuleEvent::Manage],
      run_once: true,
    });

    window_rules
  }

  fn window_rules_by_event(
    config_value: &ParsedConfig,
  ) -> HashMap<WindowRuleEvent, Vec<WindowRuleConfig>> {
    let mut window_rules_by_event = HashMap::new();

    // Combine user-defined window rules with the default ones.
    let default_window_rules = Self::default_window_rules(config_value);
    let all_window_rules = config_value
      .window_rules
      .iter()
      .chain(default_window_rules.iter());

    for window_rule in all_window_rules {
      for event_type in &window_rule.on {
        window_rules_by_event
          .entry(event_type.clone())
          .or_insert_with(Vec::new)
          .push(window_rule.clone());
      }
    }

    window_rules_by_event
  }

  /// Window rules that should be applied to the window when the given
  /// event occurs.
  pub fn pending_window_rules(
    &self,
    window: &WindowContainer,
    event: &WindowRuleEvent,
  ) -> Vec<WindowRuleConfig> {
    let window_title = window.native_properties().title;
    #[cfg(target_os = "windows")]
    let window_class = window.native_properties().class_name;
    let window_process = window.native_properties().process_name;

    let pending_window_rules = self
      .window_rules_by_event
      .get(event)
      .unwrap_or(&Vec::new())
      .iter()
      .filter(|rule| {
        // Skip if window has already ran the rule.
        if window.done_window_rules().contains(rule) {
          return false;
        }

        // Check if the window matches the rule.
        rule.match_window.iter().any(|match_config| {
          let is_process_match = match_config
            .window_process
            .as_ref()
            .is_none_or(|match_type| match_type.is_match(&window_process));

          let is_class_match = {
            #[cfg(target_os = "windows")]
            {
              match_config.window_class.as_ref().is_none_or(|match_type| {
                match_type.is_match(&window_class)
              })
            }
            #[cfg(not(target_os = "windows"))]
            {
              match_config.window_class.is_none()
            }
          };

          let is_title_match = match_config
            .window_title
            .as_ref()
            .is_none_or(|match_type| match_type.is_match(&window_title));

          is_process_match && is_class_match && is_title_match
        })
      })
      .cloned()
      .collect::<Vec<_>>();

    pending_window_rules
  }

  /// Finds the first exclusive-app rule that matches a window.
  pub fn matching_exclusive_app(
    &self,
    process_name: Option<&str>,
    class_name: Option<&str>,
    window_title: Option<&str>,
  ) -> Option<usize> {
    self.value.general.exclusive_apps.apps.iter().position(
      |match_config| {
        matches_window_config(
          match_config,
          process_name,
          class_name,
          window_title,
        )
      },
    )
  }

  pub fn inactive_workspace_configs(
    &self,
    active_workspaces: &[Workspace],
  ) -> Vec<&WorkspaceConfig> {
    self
      .value
      .workspaces
      .iter()
      .filter(|config| {
        !active_workspaces
          .iter()
          .any(|workspace| workspace.config().name == config.name)
      })
      .collect()
  }

  pub fn workspace_config_for_monitor(
    &self,
    monitor: &Monitor,
    active_workspaces: &[Workspace],
  ) -> Option<&WorkspaceConfig> {
    let inactive_configs =
      self.inactive_workspace_configs(active_workspaces);

    inactive_configs.into_iter().find(|&config| {
      config
        .bind_to_monitor
        .as_ref()
        .is_some_and(|monitor_index| {
          monitor.index() == *monitor_index as usize
        })
    })
  }

  /// Gets exclusive-app toggle bindings that do not conflict with regular
  /// keybindings.
  pub fn exclusive_apps_toggle_bindings(
    &self,
  ) -> Vec<wm_platform::Keybinding> {
    let regular_keybindings = self
      .value
      .keybindings
      .iter()
      .chain(
        self
          .value
          .binding_modes
          .iter()
          .flat_map(|mode| &mode.keybindings),
      )
      .collect::<Vec<_>>();

    self
      .value
      .general
      .exclusive_apps
      .bindings
      .iter()
      .filter(|toggle_binding| {
        let conflicts = regular_keybindings.iter().any(|binding| {
          binding.bindings.contains(toggle_binding)
        });

        if conflicts {
          tracing::warn!(
            "Exclusive-app toggle binding conflicts with a keybinding; use the tray to toggle exclusive apps."
          );
        }

        !conflicts
      })
      .cloned()
      .collect()
  }

  /// Gets the first inactive workspace config, prioritizing configs that
  /// don't have a monitor binding.
  pub fn next_inactive_workspace_config(
    &self,
    active_workspaces: &[Workspace],
  ) -> Option<&WorkspaceConfig> {
    let inactive_configs =
      self.inactive_workspace_configs(active_workspaces);

    inactive_configs
      .iter()
      .find(|config| config.bind_to_monitor.is_none())
      .or(inactive_configs.first())
      .copied()
  }

  pub fn workspace_config_index(
    &self,
    workspace_name: &str,
  ) -> Option<usize> {
    self
      .value
      .workspaces
      .iter()
      .position(|config| config.name == workspace_name)
  }

  pub fn sort_workspaces(&self, workspaces: &mut [Workspace]) {
    workspaces.sort_by_key(|workspace| {
      self.workspace_config_index(&workspace.config().name)
    });
  }

  /// Keybinding configs that should be active for the current binding mode
  /// and pause state.
  ///
  /// When paused, only the configs with `InvokeCommand::WmTogglePause` are
  /// returned so that unpausing remains possible.
  pub fn active_keybinding_configs(
    &self,
    binding_modes: &[wm_common::BindingModeConfig],
    is_paused: bool,
  ) -> impl Iterator<Item = KeybindingConfig> {
    let source_configs = if let Some(first_mode) = binding_modes.first() {
      &first_mode.keybindings
    } else {
      &self.value.keybindings
    }
    .clone();

    source_configs.into_iter().filter(move |kb| {
      if is_paused {
        kb.commands
          .contains(&wm_common::InvokeCommand::WmTogglePause)
      } else {
        true
      }
    })
  }
}

/// Matches the process, class, and title fields of an app rule.
fn matches_window_config(
  match_config: &ExclusiveAppConfig,
  process_name: Option<&str>,
  class_name: Option<&str>,
  window_title: Option<&str>,
) -> bool {
  let is_process_match =
    match_config
      .window_process
      .as_ref()
      .is_none_or(|match_type| {
        process_name
          .is_some_and(|process_name| match_type.is_match(process_name))
      });

  let is_class_match =
    match_config.window_class.as_ref().is_none_or(|match_type| {
      class_name.is_some_and(|class_name| match_type.is_match(class_name))
    });

  let is_title_match =
    match_config.window_title.as_ref().is_none_or(|match_type| {
      window_title.is_some_and(|title| match_type.is_match(title))
    });

  is_process_match && is_class_match && is_title_match
}
