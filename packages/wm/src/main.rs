// The `windows` or `console` subsystem (default is `console`) determines
// whether a console window is spawned on launch, if not already ran
// through a console. The following prevents this additional console window
// in release mode.
#![cfg_attr(
  all(not(debug_assertions), target_os = "windows"),
  windows_subsystem = "windows"
)]
#![warn(clippy::all, clippy::pedantic)]
#![feature(iterator_try_collect)]

#[cfg(target_os = "macos")]
use std::io::IsTerminal;
use std::{env, path::PathBuf, process, time::Duration};

use anyhow::{Context, Error};
use tokio::{process::Command, signal};
use tracing::Level;
use tracing_subscriber::{
  fmt::{self, writer::MakeWriterExt},
  layer::SubscriberExt,
};
use wm_common::{
  AppCommand, InvokeCommand, MatchType, Verbosity, WmEvent,
};
#[cfg(target_os = "macos")]
use wm_platform::DispatcherExtMacOs;
#[cfg(target_os = "windows")]
use wm_platform::NativeWindowWindowsExt;
use wm_platform::{
  Dispatcher, DisplayListener, EventLoop, KeybindingListener,
  MouseEventKind, MouseListener, NativeWindow, PlatformEvent,
  SingleInstance, WindowEvent, WindowId, WindowListener,
};

use crate::{
  ipc_server::IpcServer,
  sys_tray::{ExclusiveAppsMenuConfig, SystemTray, TrayAutoLayoutAction},
  traits::CommonGetters,
  user_config::{default_config_dir, UserConfig},
  wm::WindowManager,
};

mod commands;
mod events;
mod ipc_server;
mod models;
mod pending_sync;
mod startup;
mod sys_tray;
mod traits;
mod user_config;
mod wm;
mod wm_state;

#[cfg(test)]
mod test_utils;

/// Main entry point for the application.
///
/// Conditionally starts the WM or runs a CLI command based on the given
/// subcommand.
fn main() -> anyhow::Result<()> {
  let args = std::env::args().collect::<Vec<_>>();
  let app_command = AppCommand::parse_with_default(&args);

  if let AppCommand::Start {
    config_path,
    verbosity,
  } = app_command
  {
    let rt = tokio::runtime::Runtime::new()?;
    let (event_loop, dispatcher) = EventLoop::new()?;

    let task_handle = std::thread::spawn(move || {
      rt.block_on(async {
        let start_res =
          start_wm(config_path, verbosity, &dispatcher).await;

        if let Err(err) = &start_res {
          // If unable to start the WM, the error is fatal and a message
          // dialog is shown.
          tracing::error!("{:?}", err);
          dispatcher.show_error_dialog("Fatal error", &err.to_string());
        }

        if let Err(err) = dispatcher.stop_event_loop() {
          // Forcefully exit the process to ensure the event loop is
          // stopped.
          tracing::error!("Failed to stop event loop gracefully: {}", err);
          process::exit(1);
        }

        start_res
      })
    });

    // Run event loop (blocks until shutdown). This must be on the main
    // thread for macOS compatibility.
    event_loop.run()?;

    // Wait for clean exit of the WM.
    task_handle.join().unwrap()
  } else {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(wm_cli::start(args))
  }
}

#[allow(clippy::too_many_lines)]
async fn start_wm(
  config_path: Option<PathBuf>,
  verbosity: Verbosity,
  dispatcher: &Dispatcher,
) -> anyhow::Result<()> {
  setup_logging(&verbosity)?;

  // Ensure that only one instance of the WM is running.
  let _single_instance = SingleInstance::new()?;

  #[cfg(target_os = "macos")]
  {
    if !dispatcher.has_ax_permission(true) {
      anyhow::bail!(
        "Accessibility permissions are not granted. In System Preferences, \
         go to Privacy & Security > Accessibility and enable GlazeWM."
      );
    }
  }

  // Parse and validate user config.
  let mut config = UserConfig::new(config_path)?;

  tracing::info!(
    path = %config.path.display(),
    initial_tiling_direction = ?config.value.initial_tiling_direction,
    "Loaded config."
  );

  // Add application icon to system tray.
  let mut tray = SystemTray::new(
    &config.path,
    config.value.available_layouts(),
    dispatcher.clone(),
  )?;
  update_exclusive_apps_menu_config(&tray, &config);

  let mut wm = WindowManager::new(&mut config, dispatcher.clone())?;
  update_tray_auto_layout_status(&tray, &wm, &config)?;

  let mut ipc_server = IpcServer::start().await?;

  // On Windows, start watcher process for restoring hidden windows on
  // crash. macOS' hidden windows are always accessible.
  #[cfg(target_os = "windows")]
  if let Err(err) = start_watcher_process() {
    tracing::warn!(
      "Failed to start watcher process: {err}{}",
      cfg!(debug_assertions)
        .then_some(".\n Run `cargo build -p wm-watcher` to build it.")
        .unwrap_or_default()
    );
  }

  // On macOS, update the current process' PATH variable so that
  // `shell-exec` can resolve programs defined in the shell's PATH. Skip if
  // running via a terminal.
  #[cfg(target_os = "macos")]
  if !std::io::stdin().is_terminal() {
    update_path_env();
  }

  // Start listening for platform events after populating initial state.
  let mut window_listener = WindowListener::new(dispatcher)?;
  let mut display_listener = DisplayListener::new(dispatcher)?;
  let mut mouse_listener = MouseListener::new(
    if config.value.general.focus_follows_cursor {
      &[MouseEventKind::Move, MouseEventKind::LeftButtonUp]
    } else {
      &[MouseEventKind::LeftButtonUp]
    },
    dispatcher,
  )?;
  let mut exclusive_apps_enabled =
    config.value.general.exclusive_apps.enabled;
  let mut foreground_window_status = ForegroundWindowStatus::from_window(
    dispatcher.focused_window().ok(),
    &config,
  );
  let mut keybinding_listener = KeybindingListener::new(
    &config
      .active_keybinding_configs(&[], false)
      .flat_map(|kb| kb.bindings)
      .collect::<Vec<_>>(),
    &config.exclusive_apps_toggle_bindings(),
    dispatcher,
  )?;
  update_exclusive_apps_state(
    &keybinding_listener,
    &tray,
    exclusive_apps_enabled,
    &foreground_window_status,
  );

  // Run user's startup commands.
  if let Err(err) = wm.process_commands(
    &config.value.general.startup_commands.clone(),
    None,
    &mut config,
  ) {
    tracing::error!("{:?}", err);
    dispatcher.show_error_dialog("Non-fatal error", &err.to_string());
  }
  update_tray_auto_layout_status(&tray, &wm, &config)?;

  // Create an interval for periodically cleaning up invalid windows.
  let mut cleanup_interval = tokio::time::interval(Duration::from_secs(5));
  cleanup_interval
    .set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

  // Create an interval for periodically rechecking windows that were
  // auto-floated because of a maximum size constraint.
  #[cfg(target_os = "windows")]
  let mut max_size_recheck_interval =
    tokio::time::interval(Duration::from_millis(250));
  #[cfg(target_os = "windows")]
  max_size_recheck_interval
    .set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

  loop {
    let res = tokio::select! {
      _ = signal::ctrl_c() => {
        tracing::info!("Received SIGINT signal.");
        break;
      },
      Some(()) = wm.exit_rx.recv() => {
        tracing::info!("Exiting through WM command.");
        break;
      },
      Some(()) = tray.exit_rx.recv() => {
        tracing::info!("Exiting through system tray.");
        break;
      },
      Some(event) = mouse_listener.next_event() => {
        tracing::debug!("Received mouse event: {:?}", event);
        wm.process_event(PlatformEvent::Mouse(event), &mut config)
      },
      Some(event) = window_listener.next_event() => {
        tracing::debug!("Received window event: {:?}", event);
        let focused_window = match &event {
          WindowEvent::Focused { window, .. } => Some(window),
          WindowEvent::TitleChanged { window, .. }
            if foreground_window_status.window_id == Some(window.id()) =>
          {
            Some(window)
          }
          _ => None,
        };

        if let Some(window) = focused_window {
          foreground_window_status = ForegroundWindowStatus::from_window(
            Some(window.clone()),
            &config,
          );
          update_exclusive_apps_state(
            &keybinding_listener,
            &tray,
            exclusive_apps_enabled,
            &foreground_window_status,
          );
        }

        wm.process_event(PlatformEvent::Window(event), &mut config)
      },
      Some(()) = display_listener.next_event() => {
        tracing::debug!("Received display settings changed event.");
        wm.process_event(PlatformEvent::DisplaySettingsChanged, &mut config)
      },
      Some(event) = keybinding_listener.next_event() => {
        tracing::debug!("Received keyboard event: {:?}", event);
        if event.is_exclusive_apps_toggle {
          exclusive_apps_enabled = !exclusive_apps_enabled;
          update_exclusive_apps_state(
            &keybinding_listener,
            &tray,
            exclusive_apps_enabled,
            &foreground_window_status,
          );
          Ok(())
        } else {
          wm.process_event(PlatformEvent::Keybinding(event), &mut config)
        }
      }
      _ = cleanup_interval.tick() => {
        if wm.state.is_paused {
          Ok(())
        } else {
          wm.state.cleanup_invalid_windows()
        }
      },
      () = async {
        #[cfg(target_os = "windows")]
        max_size_recheck_interval.tick().await;
        #[cfg(not(target_os = "windows"))]
        std::future::pending::<()>().await;
      } => wm.process_max_size_recheck(&config),
      Some((
        message,
        response_tx,
        disconnection_tx
      )) = ipc_server.message_rx.recv() => {
        tracing::info!("Received IPC message: {:?}", message);

        if let Err(err) = ipc_server.process_message(
          message,
          &response_tx,
          &disconnection_tx,
          &mut wm,
          &mut config,
        ) {
          tracing::error!("{:?}", err);
        }

        Ok(())
      },
      Some(wm_event) = wm.event_rx.recv() => {
        tracing::debug!("Received WM event: {:?}", wm_event);

        if matches!(&wm_event, WmEvent::UserConfigChanged { .. }) {
          tray.update_layout_choices(&config.value.available_layouts())?;
        }

        // Disable mouse listener when the WM is paused.
        if let WmEvent::PauseChanged { is_paused } = wm_event {
          let _ = mouse_listener.enable(!is_paused);
        }

        // Update keybinding and mouse listeners on config changes.
        if matches!(
          wm_event,
          WmEvent::UserConfigChanged { .. }
            | WmEvent::BindingModesChanged { .. }
            | WmEvent::PauseChanged { .. }
        ) {
          keybinding_listener.update(
            &config
              .active_keybinding_configs(&wm.state.binding_modes, false)
              .flat_map(|kb| kb.bindings)
              .collect::<Vec<_>>(),
            &config.exclusive_apps_toggle_bindings(),
          );

          if matches!(wm_event, WmEvent::UserConfigChanged { .. }) {
            exclusive_apps_enabled =
              config.value.general.exclusive_apps.enabled;
            foreground_window_status =
              ForegroundWindowStatus::from_window(
                foreground_window_status.window.clone(),
                &config,
              );
            update_exclusive_apps_menu_config(&tray, &config);
          }

          update_exclusive_apps_state(
            &keybinding_listener,
            &tray,
            exclusive_apps_enabled,
            &foreground_window_status,
          );

          mouse_listener.set_enabled_events(
            if config.value.general.focus_follows_cursor {
              &[MouseEventKind::Move, MouseEventKind::LeftButtonUp]
            } else {
              &[MouseEventKind::LeftButtonUp]
            },
          )?;
        }

        if let Err(err) = ipc_server.process_event(wm_event) {
          tracing::error!("{:?}", err);
        }

        Ok(())
      },
      Some(()) = tray.config_reload_rx.recv() => {
        wm.process_commands(
          &vec![InvokeCommand::WmReloadConfig],
          None,
          &mut config,
        ).map(|_| ())
      },
      Some(()) = tray.exclusive_apps_toggle_rx.recv() => {
        exclusive_apps_enabled = !exclusive_apps_enabled;
        update_exclusive_apps_state(
          &keybinding_listener,
          &tray,
          exclusive_apps_enabled,
          &foreground_window_status,
        );
        Ok(())
      },
      Some(action) = tray.auto_layout_rx.recv() => {
        let command = match action {
          TrayAutoLayoutAction::Toggle => InvokeCommand::ToggleAutoLayout,
          TrayAutoLayoutAction::Cycle => InvokeCommand::CycleAutoLayout,
          TrayAutoLayoutAction::ApplyOnce => InvokeCommand::ApplyCurrentLayout,
          TrayAutoLayoutAction::ReapplyConfig => InvokeCommand::ReapplyLayoutConfig,
          TrayAutoLayoutAction::SelectLayout(name) => {
            InvokeCommand::SelectAutoLayout { name }
          }
        };
        wm.process_commands(&vec![command], None, &mut config).map(|_| ())
      },
    };

    if let Err(err) = update_tray_auto_layout_status(&tray, &wm, &config) {
      tracing::warn!("Failed to update auto layout tray status: {err}");
    }

    if let Err(err) = res {
      tracing::error!("{:?}", err);
      dispatcher.show_error_dialog("Non-fatal error", &err.to_string());
    }
  }

  tracing::info!("Window manager shutting down.");
  if let Err(err) = config.save_runtime_layouts(&wm.state.workspaces()) {
    tracing::error!("Failed to save auto layout state: {err}");
  }
  wm.cleanup(&mut config, &mut ipc_server);

  Ok(())
}

#[derive(Clone, Default)]
struct ForegroundWindowStatus {
  window: Option<NativeWindow>,
  window_id: Option<WindowId>,
  matches_exclusive_app: bool,
}

impl ForegroundWindowStatus {
  /// Reads the foreground window and resolves its matching app rule.
  fn from_window(
    window: Option<NativeWindow>,
    config: &UserConfig,
  ) -> Self {
    let Some(native_window) = window else {
      return ForegroundWindowStatus::default();
    };

    let process_name = match native_window.process_name() {
      Ok(process_name) => Some(process_name),
      Err(err) => {
        tracing::debug!("Failed to get foreground process name: {err}");
        None
      }
    };
    let window_title = native_window.title().ok();

    #[cfg(target_os = "windows")]
    let native_class_name = match native_window.class_name() {
      Ok(class_name) => Some(class_name),
      Err(err) => {
        tracing::debug!("Failed to get foreground window class: {err}");
        None
      }
    };

    #[cfg(target_os = "windows")]
    let matching_class_name = native_class_name.as_deref();
    #[cfg(not(target_os = "windows"))]
    let matching_class_name = None;

    let matches_exclusive_app = config
      .matching_exclusive_app(
        process_name.as_deref(),
        matching_class_name,
        window_title.as_deref(),
      )
      .is_some();

    ForegroundWindowStatus {
      window_id: Some(native_window.id()),
      window: Some(native_window),
      matches_exclusive_app,
    }
  }
}

/// Updates keyboard filtering and the tray's enabled indicator.
fn update_exclusive_apps_state(
  keybinding_listener: &KeybindingListener,
  tray: &SystemTray,
  enabled: bool,
  foreground_window_status: &ForegroundWindowStatus,
) {
  keybinding_listener.set_exclusive_apps_active(
    enabled && foreground_window_status.matches_exclusive_app,
  );

  if let Err(err) = tray.update_exclusive_apps_status(enabled) {
    tracing::warn!("Failed to update exclusive-app tray status: {err}");
  }
}

/// Rebuilds the tray's selector groups from configured exclusive-app
/// rules.
fn update_exclusive_apps_menu_config(
  tray: &SystemTray,
  config: &UserConfig,
) {
  let mut menu_config = ExclusiveAppsMenuConfig::default();

  for rule in &config.value.general.exclusive_apps.apps {
    let display_name = rule
      .display_name
      .as_deref()
      .filter(|name| !name.trim().is_empty());

    if let Some(match_type) = &rule.window_process {
      menu_config.process.push(
        display_name
          .unwrap_or_else(|| match_type_value(match_type))
          .to_string(),
      );
    }
    if let Some(match_type) = &rule.window_class {
      menu_config.class.push(
        display_name
          .unwrap_or_else(|| match_type_value(match_type))
          .to_string(),
      );
    }
    if let Some(match_type) = &rule.window_title {
      menu_config.title.push(
        display_name
          .unwrap_or_else(|| match_type_value(match_type))
          .to_string(),
      );
    }
  }

  if let Err(err) = tray.update_exclusive_apps_config(&menu_config) {
    tracing::warn!("Failed to update exclusive-app config in tray: {err}");
  }
}

/// Returns the configured value of a window match selector.
fn match_type_value(match_type: &MatchType) -> &str {
  match match_type {
    MatchType::Equals { equals } => equals,
    MatchType::Includes { includes } => includes,
    MatchType::Regex { regex } => regex,
    MatchType::NotEquals { not_equals } => not_equals,
    MatchType::NotRegex { not_regex } => not_regex,
  }
}

fn update_tray_auto_layout_status(
  tray: &SystemTray,
  wm: &WindowManager,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let workspace = wm
    .state
    .focused_container()
    .and_then(|container| container.workspace());

  if let Some(workspace) = workspace {
    let layout_name = workspace.auto_layout_name();
    let display_name = config.value.layout_display_name(&layout_name);
    tray.update_auto_layout_status(
      Some(&workspace.config().name),
      workspace.auto_layout_enabled(),
      Some(&layout_name),
      Some(&display_name),
    )
  } else {
    tray.update_auto_layout_status(None, false, None, None)
  }
}

/// Initialize logging with the specified verbosity level.
///
/// Error logs are saved to the platform default config directory
/// (`%USERPROFILE%/.config/glazewm` on Windows, `~/.glzr/glazewm` on
/// macOS).
fn setup_logging(verbosity: &Verbosity) -> anyhow::Result<()> {
  let error_log_dir = default_config_dir()?;

  std::fs::create_dir_all(&error_log_dir).with_context(|| {
    format!(
      "Unable to create log directory {}.",
      error_log_dir.display()
    )
  })?;

  let error_writer =
    tracing_appender::rolling::never(error_log_dir, "errors.log");

  let subscriber = tracing_subscriber::registry()
    .with(
      // Output to stdout with specified verbosity level.
      fmt::Layer::new()
        .with_writer(std::io::stdout.with_max_level(verbosity.level())),
    )
    .with(
      // Output to error log file.
      fmt::Layer::new()
        .with_writer(error_writer.with_max_level(Level::ERROR)),
    );

  tracing::subscriber::set_global_default(subscriber)?;

  tracing::info!(
    "Starting WM with log level {:?}.",
    verbosity.level().to_string()
  );

  Ok(())
}

/// Launches watcher binary (Windows-only). This is a separate process that
/// is responsible for restoring hidden windows in case the main WM process
/// crashes.
///
/// This assumes the watcher binary exists in the same directory as the
/// WM binary.
#[allow(unused)]
fn start_watcher_process() -> anyhow::Result<tokio::process::Child, Error>
{
  let watcher_path = env::current_exe()?
    .parent()
    .context("Failed to resolve path to the watcher process.")?
    .join("glazewm-watcher");

  Command::new(&watcher_path)
    .spawn()
    .context("Failed to start watcher process.")
}

/// Updates the current process' PATH by querying the login shell.
///
/// Apps launched outside a terminal (Spotlight, Finder, login items)
/// inherit a PATH that only contains `/usr/bin:/bin:/usr/sbin:/sbin`. This
/// causes `shell-exec` to fail for binaries that aren't in the system
/// PATH.
#[cfg(target_os = "macos")]
fn update_path_env() {
  let shell =
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());

  // Use `-l` and `-i` (login + interactive) so that both profile and rc
  // files are sourced.
  let path_var = match std::process::Command::new(&shell)
    .args(["-lic", "printf '%s' \"$PATH\""])
    .output()
  {
    Ok(output) if output.status.success() => {
      String::from_utf8(output.stdout)
        .ok()
        .filter(|path| !path.is_empty())
    }
    _ => None,
  };

  if let Some(path) = path_var {
    std::env::set_var("PATH", path);
  } else {
    tracing::warn!(
      "Failed to query login shell for PATH. Keeping existing PATH."
    );
  }
}
