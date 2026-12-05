use std::{
  fmt::{self, Display},
  path::Path,
  str::FromStr,
  sync::{Arc, Mutex},
};

use anyhow::Context;
use auto_launch::AutoLaunch;
use tokio::sync::mpsc;
use tray_icon::{
  menu::{
    CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
  },
  Icon, TrayIcon, TrayIconBuilder,
};
#[cfg(target_os = "windows")]
use wm_platform::DispatcherExtWindows;
use wm_platform::{Dispatcher, ThreadBound};

#[derive(Debug, Clone, Eq, PartialEq)]
enum TrayMenuId {
  ReloadConfig,
  ShowConfigFolder,
  #[cfg(target_os = "windows")]
  ToggleWindowAnimations,
  ToggleExclusiveApps,
  RunOnStartup,
  Exit,
}

impl Display for TrayMenuId {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      TrayMenuId::ReloadConfig => write!(f, "reload_config"),
      TrayMenuId::ShowConfigFolder => write!(f, "show_config_folder"),
      #[cfg(target_os = "windows")]
      TrayMenuId::ToggleWindowAnimations => {
        write!(f, "toggle_window_animations")
      }
      TrayMenuId::ToggleExclusiveApps => {
        write!(f, "toggle_exclusive_apps")
      }
      TrayMenuId::RunOnStartup => write!(f, "run_on_startup"),
      TrayMenuId::Exit => write!(f, "exit"),
    }
  }
}

impl FromStr for TrayMenuId {
  type Err = anyhow::Error;

  fn from_str(event: &str) -> Result<Self, Self::Err> {
    match event {
      "show_config_folder" => Ok(Self::ShowConfigFolder),
      "reload_config" => Ok(Self::ReloadConfig),
      #[cfg(target_os = "windows")]
      "toggle_window_animations" => Ok(Self::ToggleWindowAnimations),
      "toggle_exclusive_apps" => Ok(Self::ToggleExclusiveApps),
      "run_on_startup" => Ok(Self::RunOnStartup),
      "exit" => Ok(Self::Exit),
      _ => anyhow::bail!("Invalid tray menu event: {}", event),
    }
  }
}

pub struct SystemTray {
  pub config_reload_rx: mpsc::UnboundedReceiver<()>,
  pub exit_rx: mpsc::UnboundedReceiver<()>,
  pub exclusive_apps_toggle_rx: mpsc::UnboundedReceiver<()>,
  _icon_thread: Option<std::thread::JoinHandle<()>>,
  _tray_icon: ThreadBound<TrayIcon>,
  exclusive_apps_status_items: ThreadBound<ExclusiveAppsStatusItems>,
}

struct ExclusiveAppsStatusItems {
  enabled: CheckMenuItem,
  submenu: Submenu,
}

/// Configured selector values grouped by the field they match.
#[derive(Default)]
pub struct ExclusiveAppsMenuConfig {
  pub process: Vec<String>,
  pub class: Vec<String>,
  pub title: Vec<String>,
}

struct TrayEventSenders {
  config_reload: mpsc::UnboundedSender<()>,
  exit: mpsc::UnboundedSender<()>,
  exclusive_apps_toggle: mpsc::UnboundedSender<()>,
}

impl SystemTray {
  /// Install the system tray on the main thread after the run loop starts.
  pub fn new(
    config_path: &Path,
    dispatcher: Dispatcher,
  ) -> anyhow::Result<Self> {
    let (exit_tx, exit_rx) = mpsc::unbounded_channel();
    let (config_reload_tx, config_reload_rx) = mpsc::unbounded_channel();
    let (exclusive_apps_toggle_tx, exclusive_apps_toggle_rx) =
      mpsc::unbounded_channel();
    let event_senders = TrayEventSenders {
      config_reload: config_reload_tx,
      exit: exit_tx,
      exclusive_apps_toggle: exclusive_apps_toggle_tx,
    };

    let animations_enabled = Arc::new(Mutex::new({
      #[cfg(target_os = "windows")]
      {
        dispatcher.window_animations_enabled().unwrap_or(false)
      }
      #[cfg(not(target_os = "windows"))]
      {
        false
      }
    }));

    let run_on_startup_enabled = Arc::new(Mutex::new(
      auto_launch_instance()
        .and_then(|auto_launch| {
          auto_launch.is_enabled().map_err(Into::into)
        })
        .unwrap_or(false),
    ));

    let (tray_icon, exclusive_apps_status_items) = dispatcher
      .dispatch_sync(|| {
        Self::create_tray_icon(
          *animations_enabled.lock().unwrap(),
          *run_on_startup_enabled.lock().unwrap(),
        )
        .map(|(tray_icon, status_items)| {
          (
            ThreadBound::new(tray_icon, dispatcher.clone()),
            ThreadBound::new(status_items, dispatcher.clone()),
          )
        })
      })??;

    // Spawn thread to handle tray menu events.
    let config_path = config_path.to_owned();
    let icon_thread = std::thread::spawn(move || {
      let menu_event_rx = MenuEvent::receiver();

      while let Ok(event) = menu_event_rx.recv() {
        if let Ok(menu_event) = TrayMenuId::from_str(event.id.as_ref()) {
          if let Err(err) = Self::handle_menu_event(
            &menu_event,
            &dispatcher,
            &config_path,
            &event_senders,
            &animations_enabled,
            &run_on_startup_enabled,
          ) {
            tracing::warn!("Failed to handle tray menu event: {}", err);
          }
        }
      }
    });

    Ok(Self {
      config_reload_rx,
      exit_rx,
      exclusive_apps_toggle_rx,
      _icon_thread: Some(icon_thread),
      _tray_icon: tray_icon,
      exclusive_apps_status_items,
    })
  }

  fn create_tray_icon(
    // LINT: `animations_enabled` is only used on Windows.
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
    animations_enabled: bool,
    run_on_startup_enabled: bool,
  ) -> anyhow::Result<(TrayIcon, ExclusiveAppsStatusItems)> {
    let (exclusive_apps_submenu, exclusive_apps_status_items) =
      Self::create_exclusive_apps_submenu()?;

    let reload_config_item = MenuItem::with_id(
      TrayMenuId::ReloadConfig,
      "Reload config",
      true,
      None,
    );

    let config_dir_item = MenuItem::with_id(
      TrayMenuId::ShowConfigFolder,
      "Show config folder",
      true,
      None,
    );

    #[cfg(target_os = "windows")]
    let toggle_animations_item = CheckMenuItem::with_id(
      TrayMenuId::ToggleWindowAnimations,
      "Window animations",
      true,
      animations_enabled,
      None,
    );

    let run_on_startup_item = CheckMenuItem::with_id(
      TrayMenuId::RunOnStartup,
      "Run on system startup",
      true,
      run_on_startup_enabled,
      None,
    );

    let exit_item =
      MenuItem::with_id(TrayMenuId::Exit, "Exit", true, None);

    let tray_menu = Menu::new();
    tray_menu.append_items(&[
      &reload_config_item,
      &config_dir_item,
      &exclusive_apps_submenu,
      #[cfg(target_os = "windows")]
      &toggle_animations_item,
      &run_on_startup_item,
      &PredefinedMenuItem::separator(),
      &exit_item,
    ])?;

    let icon = Self::load_icon(include_bytes!(
      "../../../resources/assets/icon.png"
    ))?;

    let tray_icon = TrayIconBuilder::new()
      .with_menu(Box::new(tray_menu))
      .with_tooltip(format!("GlazeWM v{}", env!("VERSION_NUMBER")))
      .with_icon(icon)
      .build()?;

    Ok((tray_icon, exclusive_apps_status_items))
  }

  /// Creates the exclusive-app submenu and the items whose text changes.
  fn create_exclusive_apps_submenu(
  ) -> anyhow::Result<(Submenu, ExclusiveAppsStatusItems)> {
    let enabled_item = CheckMenuItem::with_id(
      TrayMenuId::ToggleExclusiveApps,
      "Enabled",
      true,
      false,
      None,
    );
    let submenu =
      Submenu::with_items("Exclusive apps", true, &[&enabled_item])?;

    Ok((
      submenu.clone(),
      ExclusiveAppsStatusItems {
        enabled: enabled_item,
        submenu,
      },
    ))
  }

  /// Updates the enabled state shown in the tray.
  pub fn update_exclusive_apps_status(
    &self,
    enabled: bool,
  ) -> anyhow::Result<()> {
    self.exclusive_apps_status_items.with(|items| {
      items.enabled.set_checked(enabled);
    })?;

    Ok(())
  }

  /// Replaces the selector groups shown in the tray from the current
  /// config.
  pub fn update_exclusive_apps_config(
    &self,
    config: &ExclusiveAppsMenuConfig,
  ) -> anyhow::Result<()> {
    self.exclusive_apps_status_items.with(|items| {
      while items.submenu.items().len() > 1 {
        items.submenu.remove_at(1);
      }

      let groups = [
        ("Process", "process", &config.process),
        ("Class", "class", &config.class),
        ("Title", "title", &config.title),
      ];
      if groups.iter().any(|(_, _, values)| !values.is_empty()) {
        items.submenu.append(&PredefinedMenuItem::separator())?;
      }
      let mut has_group = false;

      for (heading, id, values) in groups {
        if values.is_empty() {
          continue;
        }
        if has_group {
          items.submenu.append(&PredefinedMenuItem::separator())?;
        }

        items.submenu.append(&MenuItem::with_id(
          format!("exclusive_apps_{id}_heading"),
          heading,
          true,
          None,
        ))?;

        for (index, value) in values.iter().enumerate() {
          items.submenu.append(&MenuItem::with_id(
            format!("exclusive_apps_{id}_{index}"),
            truncate_status_value(value),
            false,
            None,
          ))?;
        }

        has_group = true;
      }

      anyhow::Ok(())
    })??;

    Ok(())
  }

  fn load_icon(bytes: &[u8]) -> anyhow::Result<Icon> {
    let (icon_rgba, icon_width, icon_height) = {
      let image = image::load_from_memory(bytes)
        .context("Failed to to create tray icon image from resource.")?
        .into_rgba8();

      let (width, height) = image.dimensions();
      let rgba = image.into_raw();
      (rgba, width, height)
    };

    Ok(tray_icon::Icon::from_rgba(
      icon_rgba,
      icon_width,
      icon_height,
    )?)
  }

  fn handle_menu_event(
    menu_id: &TrayMenuId,
    dispatcher: &Dispatcher,
    config_path: &Path,
    event_senders: &TrayEventSenders,
    // LINT: `animations_enabled` is only used on Windows.
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
    animations_enabled: &Arc<Mutex<bool>>,
    run_on_startup_enabled: &Arc<Mutex<bool>>,
  ) -> anyhow::Result<()> {
    tracing::info!("Processing tray menu event: {:?}", menu_id);

    match menu_id {
      TrayMenuId::ShowConfigFolder => {
        dispatcher.open_file_explorer({
          #[cfg(target_os = "windows")]
          {
            config_path.parent().context("Invalid config path.")?
          }
          #[cfg(target_os = "macos")]
          {
            // On macOS, pass the file path directly since Finder
            // navigates one level too high with the parent directory.
            config_path
          }
        })?;

        Ok(())
      }
      TrayMenuId::ReloadConfig => {
        event_senders.config_reload.send(())?;
        Ok(())
      }
      TrayMenuId::ToggleExclusiveApps => {
        event_senders.exclusive_apps_toggle.send(())?;
        Ok(())
      }
      #[cfg(target_os = "windows")]
      TrayMenuId::ToggleWindowAnimations => {
        let mut animations_enabled = animations_enabled.lock().unwrap();
        dispatcher.set_window_animations_enabled(!*animations_enabled)?;
        *animations_enabled = !*animations_enabled;
        Ok(())
      }
      TrayMenuId::RunOnStartup => {
        let mut run_on_startup_enabled =
          run_on_startup_enabled.lock().unwrap();

        if *run_on_startup_enabled {
          auto_launch_instance()?.disable()?;
        } else {
          auto_launch_instance()?.enable()?;
        }

        *run_on_startup_enabled = !*run_on_startup_enabled;
        Ok(())
      }
      TrayMenuId::Exit => {
        event_senders.exit.send(())?;
        Ok(())
      }
    }
  }
}

/// Creates a new [`AutoLaunch`] instance for managing auto-launch at
/// system startup.
fn auto_launch_instance() -> anyhow::Result<AutoLaunch> {
  let exe_path = std::env::current_exe()?.to_string_lossy().to_string();
  let args: [&str; 0] = [];

  #[cfg(target_os = "windows")]
  let instance = AutoLaunch::new("GlazeWM", &exe_path, &args);

  #[cfg(target_os = "macos")]
  let instance = AutoLaunch::new("GlazeWM", &exe_path, false, &args);

  Ok(instance)
}

/// Truncates tray text so long configured selector values fit in the menu.
fn truncate_status_value(value: &str) -> String {
  const MAX_CHARS: usize = 48;

  if value.chars().count() <= MAX_CHARS {
    return value.to_string();
  }

  format!("{}…", value.chars().take(MAX_CHARS - 1).collect::<String>())
}
