//! Helpers for starting `GlazeWM` automatically at logon.

/// Returns whether `GlazeWM` is configured to start at logon.
pub fn is_enabled() -> anyhow::Result<bool> {
  #[cfg(target_os = "windows")]
  {
    windows::is_enabled()
  }
  #[cfg(target_os = "macos")]
  {
    macos::is_enabled()
  }
}

/// Enables or disables starting `GlazeWM` automatically at logon.
pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
  #[cfg(target_os = "windows")]
  {
    windows::set_enabled(enabled)
  }
  #[cfg(target_os = "macos")]
  {
    macos::set_enabled(enabled)
  }
}

#[cfg(target_os = "windows")]
mod windows {
  use std::{
    env,
    os::windows::process::CommandExt,
    process::{Command, Output, Stdio},
  };

  use anyhow::{bail, Context};

  /// Task Scheduler task created by the installer to start `GlazeWM` at
  /// logon.
  const TASK_NAME: &str = "GlazeWM";

  /// Prevents `schtasks.exe` from flashing a console window.
  const CREATE_NO_WINDOW: u32 = 0x0800_0000;

  /// Returns whether the scheduled task exists and is enabled.
  pub fn is_enabled() -> anyhow::Result<bool> {
    let output = schtasks(&["/Query", "/TN", TASK_NAME, "/XML"])?;
    if !output.status.success() {
      return Ok(false);
    }

    let xml = String::from_utf8_lossy(&output.stdout);
    let settings_disabled = xml
      .split_once("<Settings>")
      .and_then(|(_, rest)| rest.split_once("</Settings>"))
      .is_some_and(|(settings, _)| {
        settings.contains("<Enabled>false</Enabled>")
      });

    Ok(!settings_disabled)
  }

  /// Creates or deletes the scheduled task used to start at logon.
  pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    if enabled {
      create_task()
    } else {
      delete_task()
    }
  }

  /// Creates the logon task for the current user with highest privileges.
  fn create_task() -> anyhow::Result<()> {
    let exe_path = env::current_exe()
      .context("Failed to resolve the GlazeWM executable path.")?;
    let run_command = format!("\"{}\"", exe_path.display());
    let user = current_user()?;
    let args = [
      "/Create",
      "/TN",
      TASK_NAME,
      "/TR",
      run_command.as_str(),
      "/SC",
      "ONLOGON",
      "/RL",
      "HIGHEST",
      "/RU",
      user.as_str(),
      "/IT",
      "/F",
    ];
    let output = schtasks(&args)?;
    ensure_success(&args, &output)
  }

  /// Deletes the logon task if it exists.
  fn delete_task() -> anyhow::Result<()> {
    let args = ["/Delete", "/TN", TASK_NAME, "/F"];
    let output = schtasks(&args)?;
    if output.status.success() || !task_exists()? {
      return Ok(());
    }
    ensure_success(&args, &output)
  }

  /// Returns whether the `GlazeWM` scheduled task currently exists.
  fn task_exists() -> anyhow::Result<bool> {
    let output = schtasks(&["/Query", "/TN", TASK_NAME])?;
    Ok(output.status.success())
  }

  /// Returns the current `DOMAIN\User` account name.
  fn current_user() -> anyhow::Result<String> {
    let username = env::var("USERNAME")
      .context("Environment variable `USERNAME` is not set.")?;
    if let Ok(domain) = env::var("USERDOMAIN") {
      if !domain.is_empty() {
        return Ok(format!("{domain}\\{username}"));
      }
    }
    Ok(username)
  }

  /// Runs `schtasks.exe` without showing a console window.
  fn schtasks(args: &[&str]) -> anyhow::Result<Output> {
    Command::new("schtasks.exe")
      .args(args)
      .stdin(Stdio::null())
      .creation_flags(CREATE_NO_WINDOW)
      .output()
      .context("Failed to run `schtasks.exe`.")
  }

  /// Returns an error with the command output when `schtasks.exe` failed.
  fn ensure_success(args: &[&str], output: &Output) -> anyhow::Result<()> {
    if output.status.success() {
      return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = [stderr.trim(), stdout.trim()]
      .into_iter()
      .find(|text| !text.is_empty())
      .unwrap_or("unknown error");

    bail!(
      "`schtasks.exe {}` failed ({}): {detail}",
      args.join(" "),
      output.status
    );
  }
}

#[cfg(target_os = "macos")]
mod macos {
  use anyhow::Context;
  use auto_launch::AutoLaunch;

  /// Returns whether the login item is enabled.
  pub fn is_enabled() -> anyhow::Result<bool> {
    auto_launch_instance()?
      .is_enabled()
      .context("Failed to read login item state.")
  }

  /// Enables or disables the login item.
  pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    let auto_launch = auto_launch_instance()?;
    if enabled {
      auto_launch.enable().context("Failed to enable login item.")
    } else {
      auto_launch
        .disable()
        .context("Failed to disable login item.")
    }
  }

  /// Creates an [`AutoLaunch`] instance for GlazeWM.
  fn auto_launch_instance() -> anyhow::Result<AutoLaunch> {
    let exe_path = std::env::current_exe()?.to_string_lossy().to_string();
    let args: [&str; 0] = [];
    Ok(AutoLaunch::new("GlazeWM", &exe_path, false, &args))
  }
}
