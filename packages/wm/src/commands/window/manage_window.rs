use anyhow::Context;
use tracing::info;
use wm_common::{try_warn, WindowRuleEvent, WindowState, WmEvent};
use wm_platform::{NativeWindow, RectDelta};

use crate::{
  commands::{
    container::{attach_container, set_focused_descendant},
    window::run_window_rules,
    workspace::queue_auto_reflow,
  },
  models::{
    Container, NativeWindowProperties, NonTilingWindow, SplitContainer,
    TilingContainer, TilingWindow, WindowContainer,
  },
  traits::{CommonGetters, PositionGetters, WindowGetters},
  user_config::UserConfig,
  wm_state::WmState,
};

pub fn manage_window(
  native_window: NativeWindow,
  target_parent: Option<Container>,
  state: &mut WmState,
  config: &mut UserConfig,
) -> anyhow::Result<()> {
  let Some(native_properties) =
    check_is_manageable(&native_window).unwrap_or(None)
  else {
    return Ok(());
  };

  // Create the window instance. This may fail if the window handle has
  // already been destroyed.
  let window = try_warn!(create_window(
    native_window,
    native_properties,
    target_parent,
    state,
    config
  ));

  // Set the newly added window as focus descendant. This means the window
  // rules will be run as if the window is focused.
  set_focused_descendant(&window.clone().into(), None);

  // Window might be detached if `ignore` command has been invoked.
  let updated_window = run_window_rules(
    window.clone(),
    &WindowRuleEvent::Manage,
    state,
    config,
  )?;

  if let Some(window) = updated_window {
    info!("New window managed: {window}");

    state.emit_event(WmEvent::WindowManaged {
      managed_window: window.to_dto()?,
    });

    // OS focus should be set to the newly added window in case it's not
    // already focused.
    state.pending_sync.queue_focus_change();

    // Normally, a `PlatformEvent::WindowFocused` event is what triggers
    // focus effects and workspace reordering to be applied. However, when
    // a window is first launched, this event can come before the
    // window is managed, and so we need to force an update here.
    state.pending_sync.queue_focused_effect_update();
    state.pending_sync.queue_workspace_to_reorder(
      window.workspace().context("No workspace.")?,
    );

    if window.state() == WindowState::Tiling {
      queue_auto_reflow(
        window.workspace().context("No workspace.")?,
        state,
      );
    }

    // Sibling containers need to be redrawn if the window is tiling.
    state.pending_sync.queue_container_to_redraw(
      if window.state() == WindowState::Tiling {
        window.parent().context("No parent.")?
      } else {
        window.into()
      },
    );
  }

  Ok(())
}

/// Checks if a window is manageable and retrieves its native properties.
///
/// Returns `Ok(Some(properties))` if the window is manageable and its
/// properties were retrieved successfully.
fn check_is_manageable(
  native_window: &NativeWindow,
) -> anyhow::Result<Option<NativeWindowProperties>> {
  if !native_window.is_visible()? {
    return Ok(None);
  }

  #[cfg(target_os = "macos")]
  {
    use wm_platform::NativeWindowExtMacOs;

    let is_standard_window = native_window.role()? == "AXWindow"
      && native_window.subrole()? == "AXStandardWindow";

    if !is_standard_window {
      return Ok(None);
    }
  }

  // Ensure window has a valid process name, title, etc.
  let native_properties = NativeWindowProperties::try_from(native_window)?;

  #[cfg(target_os = "windows")]
  {
    use wm_platform::{
      NativeWindowWindowsExt, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE,
      WS_EX_TOOLWINDOW,
    };

    // TODO: Temporary fix for managing Flow Launcher until a force manage
    // command is added.
    let is_flow_launcher = native_properties.process_name
      == "Flow.Launcher"
      && native_properties.title == "Flow.Launcher";

    if !is_flow_launcher {
      // Ensure window is top-level (i.e. not a child window). Ignore
      // windows that cannot be focused or if they're unavailable in
      // task switcher (alt+tab menu).
      if native_window.has_window_style(WS_CHILD)
        || native_window
          .has_window_style_ex(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)
      {
        return Ok(None);
      }

      // Some applications spawn top-level windows for menus that
      // should be ignored. This includes the autocomplete popup in
      // Notepad++ and title bar menu in Keepass. Although not
      // foolproof, these can typically be identified by having an
      // owner window and no title bar.
      if native_window.has_owner_window()
        && !native_window.has_window_style(WS_CAPTION)
      {
        return Ok(None);
      }
    }
  }

  Ok(Some(native_properties))
}

fn create_window(
  native_window: NativeWindow,
  native_properties: NativeWindowProperties,
  target_parent: Option<Container>,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<WindowContainer> {
  let nearest_monitor = state
    .nearest_monitor(&native_window)
    .context("No nearest monitor.")?;

  let nearest_workspace = nearest_monitor
    .displayed_workspace()
    .context("No nearest workspace.")?;

  let gaps_config = config.value.gaps.clone();
  let window_state = window_state_to_create(&native_properties, config)?;

  // Attach the new window as the first child of the target parent (if
  // provided), otherwise, add as a sibling of the focused container.
  let has_explicit_target = target_parent.is_some();
  let (mut target_parent, mut target_index) = match target_parent {
    Some(parent) => (parent, 0),
    None => insertion_target(&window_state, state)?,
  };

  let cursor_insertion_applied = if !has_explicit_target
    && window_state == WindowState::Tiling
    && config.value.window_behavior.cursor_based_insertion
  {
    if let Some((target, direction, child_index)) =
      cursor_insertion_target(state, &native_window)?
    {
      let split_parent = target.parent().context("No parent.")?;
      let split = SplitContainer::new(direction, gaps_config.clone());

      crate::commands::container::wrap_in_split_container(
        &split,
        &split_parent,
        &[target],
      )?;

      target_parent = split.into();
      target_index = child_index;
      true
    } else {
      false
    }
  } else {
    false
  };

  if window_state == WindowState::Tiling {
    if let Some(workspace) = target_parent.workspace() {
      if !cursor_insertion_applied
        && workspace.smart_direction_enabled()
        && !workspace.auto_layout_enabled()
        && target_index > 0
      {
        let focused_sibling = target_parent
          .children()
          .get(target_index - 1)
          .and_then(|container| container.as_tiling_container().ok());

        if let Some(focused_sibling) = focused_sibling {
          let focused_rect = focused_sibling.to_rect()?;
          let split_direction =
            if focused_rect.width() >= focused_rect.height() {
              wm_common::TilingDirection::Horizontal
            } else {
              wm_common::TilingDirection::Vertical
            };
          let split = crate::models::SplitContainer::new(
            split_direction,
            gaps_config.clone(),
          );
          crate::commands::container::wrap_in_split_container(
            &split,
            &target_parent,
            &[focused_sibling],
          )?;
          target_parent = split.into();
          target_index = 1;
        }
      }
    }
  }

  let target_workspace =
    target_parent.workspace().context("No target workspace.")?;

  let prefers_centered = config
    .value
    .window_behavior
    .state_defaults
    .floating
    .centered;

  // Calculate where window should be placed when floating is enabled. Use
  // the original width/height of the window and optionally position it in
  // the center of the workspace.
  let is_same_workspace = nearest_workspace.id() == target_workspace.id();
  let floating_placement = {
    let placement = if !is_same_workspace || prefers_centered {
      native_properties
        .frame
        .translate_to_center(&target_workspace.to_rect()?)
    } else {
      native_properties.frame.clone()
    };

    // Clamp the window size to be within the workspace's outer gaps. 10px
    // is arbitrary - helps differentiate from tiling windows.
    let max_workspace_rect = target_workspace.max_workspace_rect()?;
    placement.clamp_size(
      max_workspace_rect.width() - 10,
      max_workspace_rect.height() - 10,
    )
  };

  // Window has no border delta unless it's later changed via the
  // `adjust_borders` command.
  let border_delta = RectDelta::zero();

  let window_container: WindowContainer = match window_state {
    WindowState::Tiling => TilingWindow::new(
      None,
      native_window,
      native_properties,
      None,
      border_delta,
      floating_placement,
      false,
      gaps_config,
      Vec::new(),
      None,
    )
    .into(),
    _ => NonTilingWindow::new(
      None,
      native_window,
      native_properties,
      window_state,
      None,
      border_delta,
      None,
      floating_placement,
      !prefers_centered,
      Vec::new(),
      None,
    )
    .into(),
  };

  attach_container(
    &window_container.clone().into(),
    &target_parent,
    Some(target_index),
  )?;

  // The OS might spawn the window on a different monitor to the target
  // parent, so adjustments might need to be made because of DPI.
  if nearest_monitor
    .has_dpi_difference(&window_container.clone().into())?
  {
    window_container.set_has_pending_dpi_adjustment(true);
  }

  Ok(window_container)
}

/// Finds a tiling window under the cursor and returns the split direction
/// and child index for inserting a new window beside it.
fn cursor_insertion_target(
  state: &WmState,
  new_window: &NativeWindow,
) -> anyhow::Result<
  Option<(TilingContainer, wm_common::TilingDirection, usize)>,
> {
  let Ok(cursor_position) = state.dispatcher.cursor_position() else {
    return Ok(None);
  };

  let Some(cursor_monitor) = state.monitor_at_point(&cursor_position)
  else {
    return Ok(None);
  };
  let Some(cursor_workspace) = cursor_monitor.displayed_workspace() else {
    return Ok(None);
  };

  let Ok(Some(native_window_under_cursor)) =
    state.dispatcher.window_from_point(&cursor_position)
  else {
    return Ok(None);
  };

  let target = if native_window_under_cursor.id() == new_window.id() {
    // A newly created native window can already cover the cursor before it
    // has been attached to the container tree. In that case, use the
    // existing tiling geometry below it as the insertion target.
    let floating_window_under_cursor =
      state.windows().into_iter().any(|window| {
        window.state() != WindowState::Tiling
          && window.workspace().is_some_and(|workspace| {
            workspace.id() == cursor_workspace.id()
          })
          && window
            .to_rect()
            .is_ok_and(|rect| rect.contains_point(&cursor_position))
      });
    if floating_window_under_cursor {
      return Ok(None);
    }

    let workspace_container: Container = cursor_workspace.clone().into();
    state
      .containers_at_point(&workspace_container, &cursor_position)
      .into_iter()
      .filter(Container::is_tiling_window)
      .max_by_key(|container| container.ancestors().count())
  } else {
    let Some(window) =
      state.window_from_native(&native_window_under_cursor)
    else {
      return Ok(None);
    };
    let target: Container = window.into();
    target.is_tiling_window().then_some(target)
  };
  let Some(target) = target else {
    return Ok(None);
  };

  let Some(target_workspace) = target.workspace() else {
    return Ok(None);
  };

  // Auto layout controls placement for its workspace, so cursor insertion
  // only applies when the target workspace is in manual layout mode.
  if target_workspace.id() != cursor_workspace.id()
    || target_workspace.auto_layout_enabled()
  {
    return Ok(None);
  }

  let rect = target.to_rect()?;
  let center = rect.center_point();
  let horizontal_offset =
    (i64::from(cursor_position.x) - i64::from(center.x)).abs();
  let vertical_offset =
    (i64::from(cursor_position.y) - i64::from(center.y)).abs();
  let is_horizontal_split = i128::from(horizontal_offset)
    * i128::from(rect.height().max(1))
    >= i128::from(vertical_offset) * i128::from(rect.width().max(1));

  let (direction, child_index) = if is_horizontal_split {
    (
      wm_common::TilingDirection::Horizontal,
      if cursor_position.x >= center.x { 1 } else { 0 },
    )
  } else {
    (
      wm_common::TilingDirection::Vertical,
      if cursor_position.y >= center.y { 1 } else { 0 },
    )
  };

  Ok(Some((
    target.as_tiling_container()?,
    direction,
    child_index,
  )))
}

/// Gets the initial state for a window based on its native state.
///
/// Minimized windows stay minimized, and windows that can't be resized are
/// initialized as floating. All other windows use the configured initial
/// state, regardless of their initial frame size.
fn window_state_to_create(
  native_properties: &NativeWindowProperties,
  config: &UserConfig,
) -> anyhow::Result<WindowState> {
  if native_properties.is_minimized {
    return Ok(WindowState::Minimized);
  }

  // Initialize windows that can't be resized as floating.
  if !native_properties.is_resizable {
    return Ok(WindowState::Floating(
      config.value.window_behavior.state_defaults.floating.clone(),
    ));
  }

  Ok(WindowState::default_from_config(&config.value))
}

/// Gets where to insert a new window in the container tree.
///
/// Rules:
/// - For non-tiling windows: Always append to the workspace.
/// - For tiling windows:
///   1. Try to insert after the focused tiling window if one exists.
///   2. If a non-tiling window is focused, try to insert after the first
///      tiling window found.
///   3. If no tiling windows exist, append to the workspace.
///
/// Returns tuple of (parent container, insertion index).
fn insertion_target(
  window_state: &WindowState,
  state: &WmState,
) -> anyhow::Result<(Container, usize)> {
  let focused_container =
    state.focused_container().context("No focused container.")?;

  let focused_workspace =
    focused_container.workspace().context("No workspace.")?;

  // For tiling windows, try to find a suitable tiling window to insert
  // next to.
  if *window_state == WindowState::Tiling {
    let sibling = match focused_container {
      Container::TilingWindow(_) => Some(focused_container),
      _ => focused_workspace
        .descendant_focus_order()
        .find(Container::is_tiling_window),
    };

    if let Some(sibling) = sibling {
      return Ok((
        sibling.parent().context("No parent.")?,
        sibling.index() + 1,
      ));
    }
  }

  // Default to appending to workspace.
  Ok((
    focused_workspace.clone().into(),
    focused_workspace.child_count(),
  ))
}
