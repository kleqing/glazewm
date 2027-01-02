use anyhow::Context;
use wm_common::{
  try_warn, ActiveDrag, ActiveDragOperation, DisplayState,
  FloatingStateConfig, FullscreenStateConfig, HideMethod, WindowState,
};
#[cfg(target_os = "windows")]
use wm_platform::NativeWindowWindowsExt;
#[cfg(target_os = "macos")]
use wm_platform::{LengthValue, MouseButton};
use wm_platform::{NativeWindow, Rect, RectDelta};

use crate::{
  commands::{
    container::{flatten_split_container, move_container_within_tree},
    window::update_window_state,
  },
  events::handle_window_moved_or_resized_end,
  models::{Monitor, NonTilingWindow, WindowContainer},
  traits::{CommonGetters, PositionGetters, WindowGetters},
  user_config::UserConfig,
  wm_state::WmState,
};

#[allow(clippy::too_many_lines)]
pub fn handle_window_moved_or_resized(
  native_window: &NativeWindow,
  // LINT: `is_interactive_start` is only used on Windows.
  #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
  is_interactive_start: bool,
  // LINT: `is_interactive_end` is only used on Windows.
  #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
  is_interactive_end: bool,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let found_window = state.window_from_native(native_window);

  if let Some(window) = found_window {
    let old_frame_position = window.native_properties().frame;
    let frame_position = try_warn!(window.native().frame());

    window.update_native_properties(|properties| {
      properties.frame = frame_position.clone();
    });

    // Handle windows that are actively being dragged.
    if !state.is_paused && window.active_drag().is_some() {
      let is_drag_end = {
        // On Windows, the drag operation has ended when
        // `is_interactive_end` is `true`. This corresponds to a
        // `EVENT_SYSTEM_MOVESIZEEND` event, which is unavailable on macOS.
        #[cfg(target_os = "windows")]
        {
          is_interactive_end
        }
        // On macOS, the drag operation has ended when the mouse button is
        // no longer down. This is a fallback mechanism since for macOS,
        // `is_interactive_end` is always `false`. The `MouseEvent` handler
        // also catches `MouseButtonUp` events, but this provides
        // additional safety.
        // TODO: Can probably remove this check and rely 100% on the mouse
        // event handler.
        #[cfg(target_os = "macos")]
        {
          !state.dispatcher.is_mouse_down(&MouseButton::Left)
        }
      };

      if is_drag_end {
        return handle_window_moved_or_resized_end(&window, state, config);
      }

      return update_drag_state(&window, &frame_position, state, config);
    }

    let old_is_maximized = window.native_properties().is_maximized;
    let is_maximized = try_warn!(window.native().is_maximized());

    // Ignore duplicate move/resize events. Window position changes can
    // trigger multiple events. For example, restoring from maximized can
    // trigger as many as 4 identical events on Windows.
    if old_frame_position == frame_position
      && old_is_maximized == is_maximized
      && !is_interactive_start
    {
      // A duplicate event can still be the first event after an app
      // changed its maximum size constraint without changing its frame.
      #[cfg(target_os = "windows")]
      if matches!(window.state(), WindowState::Floating(_)) {
        if let WindowContainer::NonTilingWindow(non_tiling_window) =
          &window
        {
          try_return_auto_floated_window_to_tiling(
            non_tiling_window,
            state,
            config,
          )?;
        }
      }

      return Ok(());
    }

    window.update_native_properties(|properties| {
      properties.is_maximized = is_maximized;
    });

    // If the window is not maximized, update its cached shadow borders.
    // Maximized windows temporarily have 0 shadow borders, in which case
    // we should use its previous value for redraws.
    #[cfg(target_os = "windows")]
    {
      let shadow_borders = try_warn!(window.native().shadow_borders());
      if !is_maximized {
        window.update_native_properties(|properties| {
          properties.shadow_borders = shadow_borders;
        });
      }
    }

    let is_minimized = try_warn!(window.native().is_minimized());

    // Ignore events for minimized windows. Let them be handled by the
    // `PlatformEvent::WindowMinimized` event handler instead.
    if is_minimized {
      return Ok(());
    }

    // Detect whether the window is starting to be interactively moved or
    // resized by the user (e.g. via the window's drag handles).
    let is_drag_start = !state.is_paused && {
      #[cfg(target_os = "windows")]
      {
        // Drag events can be valid for all window states apart from
        // minimized.
        is_interactive_start
          && !matches!(window.state(), WindowState::Minimized)
      }
      #[cfg(target_os = "macos")]
      {
        // Drag events are never valid for minimized or maximized windows.
        let is_valid_state = !matches!(
          window.state(),
          WindowState::Fullscreen(FullscreenStateConfig {
            maximized: true,
            ..
          }) | WindowState::Minimized
        );

        let is_dragging_other_window =
          state.windows().iter().any(|w| w.active_drag().is_some());

        let is_left_click =
          state.dispatcher.is_mouse_down(&MouseButton::Left);

        // Only consider the window to be dragging if:
        //  1. The window is not minimized or maximized.
        //  2. No other window is being dragged.
        //  3. Left-click is down.
        //  4. The cursor is within 40px margin around the window's frame.
        if is_valid_state && !is_dragging_other_window && is_left_click {
          // The window frame can lag behind the cursor when moving or
          // resizing quickly, so allow for a bit of leeway.
          let frame_to_check = frame_position.apply_delta(
            &RectDelta::new(
              LengthValue::from_px(40),
              LengthValue::from_px(40),
              LengthValue::from_px(40),
              LengthValue::from_px(40),
            ),
            None,
          );

          // TODO: Might be more robust to also check if the window under
          // the cursor (i.e. via `dispatcher.window_from_point`) is not a
          // different window.
          let cursor_position = state.dispatcher.cursor_position()?;
          frame_to_check.contains_point(&cursor_position)
        } else {
          false
        }
      }
    };

    if is_drag_start {
      tracing::info!("Window started dragging: {window}");

      // Moving a compact player only changes its floating placement. Keep
      // its tiling history until an explicit `set-floating` takes over.

      window.set_active_drag(Some(ActiveDrag {
        operation: None,
        is_from_floating: matches!(
          window.state(),
          WindowState::Floating(_)
        ),
        #[cfg(target_os = "windows")]
        initial_position: old_frame_position.clone(),
        // The updated frame position is used here instead of the initial
        // frame position due to a quirk on macOS. When we resize an
        // AXUIElement to a value outside the allowed min/max width &
        // height, macOS doesn't actually apply that size. However, it
        // still reports the value we attempted to set until a subsequent
        // `WindowEvent::MovedOrResized` event.
        #[cfg(target_os = "macos")]
        initial_position: frame_position.clone(),
      }));

      #[cfg(target_os = "windows")]
      update_drag_state(&window, &frame_position, state, config)?;

      return Ok(());
    }

    let nearest_monitor = state
      .nearest_monitor(&window.native())
      .context("No nearest monitor.")?;

    // For `HideMethod::PlaceInCorner`, hiding/showing is implemented by
    // repositioning the window. Since the OS won't emit real
    // shown/hidden events in this mode, update `DisplayState` based on
    // whether the window has been moved to the monitor's bottom corner.
    if config.value.general.hide_method == HideMethod::PlaceInCorner {
      let is_in_corner = is_in_corner(
        &frame_position,
        &nearest_monitor.native_properties().working_area,
      );

      // TODO: Consider redrawing if hidden and should be shown, or if
      // shown and should be hidden.
      // TODO: It can be valid for a floating window to be in the corner,
      // in which case, it currently doesn't get updated to
      // `DisplayState::Shown`.
      let display_state = match (window.display_state(), is_in_corner) {
        (DisplayState::Hiding, true) => DisplayState::Hidden,
        (DisplayState::Showing, false) => DisplayState::Shown,
        _ => window.display_state(),
      };

      if display_state != window.display_state() {
        window.set_display_state(display_state);
        return Ok(());
      }
    }

    let should_fullscreen = {
      let workspace = nearest_monitor
        .displayed_workspace()
        .context("No workspace.")?;

      let should_fullscreen = window.should_fullscreen(&workspace)?;

      match window.state() {
        // Override the fullscreen check for when an app self-exits
        // fullscreen (e.g. Chrome via F11) and restores its window to
        // a position that exactly covers the workspace rect.
        WindowState::Fullscreen(fullscreen)
          if !fullscreen.maximized && should_fullscreen =>
        {
          let workspace_rect = workspace.max_workspace_rect()?;

          let old_frame = old_frame_position
            .apply_delta(&window.border_delta().inverse(), None);
          let new_frame = frame_position
            .apply_delta(&window.border_delta().inverse(), None);

          let old_exceeded =
            old_frame.inset(1).contains_rect(&workspace_rect);
          let new_exceeds =
            new_frame.inset(1).contains_rect(&workspace_rect);

          // The window should no longer be fullscreen if the old frame
          // exceeded the workspace bounds (app was in OS fullscreen), but
          // the new frame no longer does. Configs with 0px outer gaps
          // always use the `should_fullscreen` check, since the old frame
          // will never exceed the workspace bounds.
          if old_exceeded && !new_exceeds {
            false
          } else {
            should_fullscreen
          }
        }
        _ => should_fullscreen,
      }
    };

    // Handle a window being maximized or entering fullscreen.
    if is_maximized || should_fullscreen {
      let is_same_state = is_maximized
        && matches!(
          window.state(),
          WindowState::Fullscreen(FullscreenStateConfig {
            maximized: true,
            ..
          })
        )
        || should_fullscreen
          && matches!(
            window.state(),
            WindowState::Fullscreen(FullscreenStateConfig {
              maximized: false,
              ..
            })
          );

      // Ignore if there's no state change.
      if is_same_state {
        return Ok(());
      }

      let fullscreen_state = if let WindowState::Fullscreen(
        fullscreen_state,
      ) = window.state()
      {
        fullscreen_state
      } else {
        config
          .value
          .window_behavior
          .state_defaults
          .fullscreen
          .clone()
      };

      let window = update_window_state(
        window.clone(),
        WindowState::Fullscreen(FullscreenStateConfig {
          maximized: is_maximized,
          ..fullscreen_state
        }),
        state,
        config,
      )?;

      if is_maximized {
        // Dequeue the window from redraw if it's maximized, since the
        // window is already in the correct state.
        state
          .pending_sync
          .dequeue_container_from_redraw(window.clone());
      }

      // TODO: Handle a fullscreen window being moved from one monitor to
      // another.

      return Ok(());
    }

    match window.state() {
      WindowState::Fullscreen(_) => {
        // Window is no longer maximized/fullscreen and should be restored.
        tracing::info!("Restoring window from fullscreen: {window}");

        update_window_state(
          window.clone(),
          window.toggled_state(window.state(), config),
          state,
          config,
        )?;
      }
      WindowState::Floating(_) => {
        if let WindowContainer::NonTilingWindow(window) = window {
          // Return a window that was auto-floated for exceeding its
          // maximum size to tiling once that constraint no longer blocks
          // its previous tiling rect.
          #[cfg(target_os = "windows")]
          if try_return_auto_floated_window_to_tiling(
            &window, state, config,
          )? {
            return Ok(());
          }

          update_floating_window_position(
            &window,
            frame_position,
            &nearest_monitor,
            state,
          )?;
        }
      }
      WindowState::Tiling => {
        if let WindowContainer::TilingWindow(tiling_window) = &window {
          let tiling_rect = try_warn!(tiling_window.to_rect());
          let expected_frame = expected_tiling_frame(
            &tiling_rect,
            &tiling_window.border_delta(),
          );

          // Apps can programmatically move their own tiling windows (e.g.
          // restoring geometry to a screen boundary), which the OS doesn't
          // report as a drag. Queue a redraw to snap the window back to
          // its tiling rect if the frame has drifted beyond OS rounding
          // tolerance, unless the app's declared maximum size cannot fit
          // the tiling rect.
          if frames_differ_beyond_tolerance(
            &frame_position,
            &expected_frame,
            FRAME_DEVIATION_TOLERANCE_PX,
          ) {
            #[cfg(target_os = "windows")]
            if config.value.window_behavior.respect_max_size_constraints {
              let required_outer = tiling_rect.apply_delta(
                &try_warn!(tiling_window.total_border_delta()),
                None,
              );

              // Bind the query result before matching so the temporary
              // `Ref` borrow of the window is released before mutating
              // the window's state.
              let max_track_size = window.native().max_track_size();

              match max_track_size {
                Ok(max_size)
                  if !max_track_size_fits(max_size, &required_outer) =>
                {
                  tracing::info!(
                    "Tiling window maximum size cannot fit its tiling rect; floating window: {}",
                    tiling_window.as_window_container()?
                  );

                  float_window_for_max_size_constraint(
                    &window,
                    &frame_position,
                    &required_outer,
                    state,
                    config,
                  )?;

                  return Ok(());
                }
                Ok(_) => {}
                Err(err) => {
                  tracing::debug!(
                    "Failed to query maximum window size: {}",
                    err
                  );
                }
              }
            }

            tracing::info!(
              "Tiling window moved outside of its tiling rect: {}",
              tiling_window.as_window_container()?
            );

            state
              .pending_sync
              .queue_container_to_redraw(tiling_window.clone());
          }
        }
      }
      _ => {}
    }
  }

  Ok(())
}

/// Gets the expected native frame of a tiling window.
///
/// The native frame matches the visible frame (`to_rect()` adjusted by
/// the configured border delta). On Windows, `NativeWindow::frame()`
/// returns the DWM extended frame bounds, which exclude the invisible
/// shadow borders included in `total_border_delta`; those shadow borders
/// only extend the outer window rect passed to `SetWindowPos`.
fn expected_tiling_frame(
  tiling_rect: &Rect,
  border_delta: &RectDelta,
) -> Rect {
  tiling_rect.apply_delta(border_delta, None)
}

/// Tolerance in pixels for OS-reported frame differences when checking
/// whether a tiling window has moved outside of its tiling rect.
const FRAME_DEVIATION_TOLERANCE_PX: i32 = 1;

/// Gets whether a window's declared maximum outer tracking size can fit
/// the given outer rect.
///
/// `None` represents an unconstrained (or unknown) maximum size, which can
/// fit any rect.
#[cfg(target_os = "windows")]
fn max_track_size_fits(
  max_track_size: Option<(i32, i32)>,
  required_outer: &Rect,
) -> bool {
  match max_track_size {
    Some((max_width, max_height)) => {
      max_width >= required_outer.width()
        && max_height >= required_outer.height()
    }
    None => true,
  }
}

/// Returns a floating window that was auto-floated for a maximum size
/// constraint to tiling if its declared maximum size can fit its previous
/// tiling rect again.
///
/// Returns `false` if the window is not eligible or the constraint still
/// does not fit.
#[cfg(target_os = "windows")]
pub fn try_return_auto_floated_window_to_tiling(
  window: &NonTilingWindow,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<bool> {
  if state.is_paused
    || !config.value.window_behavior.respect_max_size_constraints
    || !matches!(window.state(), WindowState::Floating(_))
    || window.active_drag().is_some()
  {
    return Ok(false);
  }

  let Some(required_outer) = window.max_size_floating_required_outer()
  else {
    return Ok(false);
  };

  // Native state can change before its event reaches the WM. Never let a
  // timer tick restore a window while it is minimizing or maximizing.
  if window.native().is_minimized()? || window.native().is_maximized()? {
    return Ok(false);
  }

  // Bind the query result before matching so the temporary `Ref` borrow
  // of the window is released before mutating the window's state.
  let max_track_size = window.native().max_track_size();

  match max_track_size {
    Ok(max_size) if max_track_size_fits(max_size, &required_outer) => {
      tracing::info!(
        "Window maximum size can fit its previous tiling rect again; tiling window: {}",
        window.as_window_container()?
      );

      update_window_state(
        window.clone().into(),
        WindowState::Tiling,
        state,
        config,
      )?;

      Ok(true)
    }
    Ok(_) => Ok(false),
    Err(err) => {
      tracing::debug!("Failed to query maximum window size: {}", err);
      Ok(false)
    }
  }
}

/// Moves a tiling window to floating because its maximum tracking size
/// cannot fit its tiling rect.
///
/// Preserves the bounds chosen by the app and remembers the tiling rect
/// size so the window can return to tiling once its maximum size fits
/// again.
#[cfg(target_os = "windows")]
fn float_window_for_max_size_constraint(
  window: &WindowContainer,
  frame_position: &Rect,
  required_outer: &Rect,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  window.set_floating_placement(frame_position.clone());
  window.set_has_custom_floating_placement(true);

  let target_state = WindowState::Floating(FloatingStateConfig {
    centered: false,
    ..config.value.window_behavior.state_defaults.floating.clone()
  });

  let updated_window =
    update_window_state(window.clone(), target_state, state, config)?;

  let WindowContainer::NonTilingWindow(floating_window) = updated_window
  else {
    return Ok(());
  };

  floating_window
    .set_max_size_floating_required_outer(Some(required_outer.clone()));

  // The app already positioned the window to fit its maximum size. Do not
  // queue a redraw for the newly floating window, since that would move it
  // back to a stored placement. Sibling tiling windows are still redrawn
  // to reclaim the freed tile space.
  state
    .pending_sync
    .dequeue_container_from_redraw(floating_window.clone());

  Ok(())
}

/// Gets whether two frames differ on any edge by more than the given
/// tolerance in pixels.
///
/// The tolerance accounts for OS rounding when positioning windows.
fn frames_differ_beyond_tolerance(
  actual: &Rect,
  expected: &Rect,
  tolerance_px: i32,
) -> bool {
  (actual.left - expected.left).abs() > tolerance_px
    || (actual.top - expected.top).abs() > tolerance_px
    || (actual.right - expected.right).abs() > tolerance_px
    || (actual.bottom - expected.bottom).abs() > tolerance_px
}

// TODO: Move to shared location. `handle_window_moved_or_resized_end.rs`
// also uses this.
pub fn update_floating_window_position(
  window: &NonTilingWindow,
  frame_position: Rect,
  nearest_monitor: &Monitor,
  state: &mut WmState,
) -> anyhow::Result<()> {
  tracing::info!(
    "Updating floating window position: {}",
    window.as_window_container()?
  );

  // Update state with the new location of the floating window.
  window.set_floating_placement(frame_position);
  window.set_has_custom_floating_placement(true);

  let monitor = window.monitor().context("No monitor.")?;

  // Update the window's workspace if it goes out of bounds of its
  // current workspace.
  if monitor.id() != nearest_monitor.id() {
    let updated_workspace = nearest_monitor
      .displayed_workspace()
      .context("Failed to get workspace of nearest monitor.")?;

    tracing::info!(
      "Floating window moved to new workspace: {updated_workspace}",
    );

    window.set_insertion_target(None);

    move_container_within_tree(
      &window.clone().into(),
      &updated_workspace.clone().into(),
      updated_workspace.child_count(),
      state,
    )?;
  }

  Ok(())
}

/// Updates the window operation based on changes in frame position.
///
/// This function determines whether a window is being moved or resized and
/// updates its operation state accordingly. If the window is being moved,
/// it's set to floating mode.
fn update_drag_state(
  window: &WindowContainer,
  frame_position: &Rect,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let Some(active_drag) = window.active_drag() else {
    return Ok(());
  };

  // Ignore if the window position has not changed yet.
  if *frame_position == active_drag.initial_position {
    return Ok(());
  }

  // Determine the drag operation if not already set.
  let is_move = if let Some(operation) = active_drag.operation {
    matches!(operation, ActiveDragOperation::Move)
  } else {
    let is_move = *frame_position != active_drag.initial_position
      && frame_position.height() == active_drag.initial_position.height()
      && frame_position.width() == active_drag.initial_position.width();

    let operation = if is_move {
      ActiveDragOperation::Move
    } else {
      ActiveDragOperation::Resize
    };

    window.set_active_drag(Some(ActiveDrag {
      operation: Some(operation),
      ..active_drag.clone()
    }));

    is_move
  };

  // Transition window to be floating while it's being dragged, but only
  // after it has been moved at least 10px from its initial position. The
  // 10px threshold is to account for small movements that may be
  // accidental.
  if is_move && !matches!(window.state(), WindowState::Floating(_)) {
    let move_distance = frame_position
      .center_point()
      .distance_between(&active_drag.initial_position.center_point());

    // Dragging operations on a maximized window can only occur on Windows.
    // The OS immediately restores it while it's being dragged, so we need
    // to update state accordingly without a redraw.
    let is_maximized = matches!(
      window.state(),
      WindowState::Fullscreen(FullscreenStateConfig {
        maximized: true,
        ..
      })
    );

    if move_distance >= 10.0 || is_maximized {
      let parent = window.parent().context("No parent")?;

      crate::commands::workspace::disable_auto_for_manual_edit(
        &window.clone().into(),
      );

      let is_fullscreen =
        matches!(window.state(), WindowState::Fullscreen(_))
          && !is_maximized;

      let window = update_window_state(
        window.clone(),
        WindowState::Floating(FloatingStateConfig {
          centered: false,
          ..config.value.window_behavior.state_defaults.floating
        }),
        state,
        config,
      )?;

      // `update_window_state` automatically adds the window for redraw,
      // which we don't want in this case. However, for fullscreen windows,
      // we do actually want it to be resized initially so that it's
      // easier to move around while dragging.
      if !is_fullscreen {
        state
          .pending_sync
          .dequeue_container_from_redraw(window.clone());
      }

      // Flatten the parent split container if it only contains the window.
      // TODO: Consider doing this to `move_container_within_tree`, so that
      // the behavior is consistent.
      if let Some(split_parent) = parent.as_split() {
        if split_parent.child_count() == 1 {
          flatten_split_container(split_parent.clone())?;

          // Hacky fix to redraw siblings after flattening. The parent is
          // queued for redraw from the state change, which gets detached
          // on flatten.
          // TODO: Change `queue_containers_to_redraw` to iterate over its
          // descendant windows and store those instead.
          state
            .pending_sync
            .queue_containers_to_redraw(window.tiling_siblings());
        }
      }
    }
  }

  Ok(())
}

/// Gets whether the window is in the corner of the monitor.
fn is_in_corner(window_frame: &Rect, monitor_rect: &Rect) -> bool {
  // Visible portion of the window used when positioning windows in the
  // monitor's corner. See `platform_sync` for how hidden windows are
  // positioned.
  const VISIBLE_SLIVER_PX: i32 = 1;

  // Allow 1px of leeway.
  let is_left_corner =
    (window_frame.right - VISIBLE_SLIVER_PX - monitor_rect.left).abs()
      <= 1;

  // Allow 1px of leeway.
  let is_right_corner =
    (window_frame.x() + VISIBLE_SLIVER_PX - monitor_rect.right).abs() <= 1;

  // On macOS, the window's title bar is prevented from being positioned
  // outside of monitor's working area, so we need to allow ~55px of
  // vertical leeway. Title bar height varies, but can be up to 52px.
  // TODO: See if possible to make this dynamic based on the window's title
  // bar height.
  let is_bottom_of_monitor =
    (window_frame.y() - monitor_rect.bottom).abs() <= 55;

  (is_left_corner || is_right_corner) && is_bottom_of_monitor
}

#[cfg(test)]
mod tests {
  use wm_platform::{LengthValue, Rect, RectDelta};

  #[cfg(target_os = "windows")]
  use super::max_track_size_fits;
  use super::{
    expected_tiling_frame, frames_differ_beyond_tolerance, is_in_corner,
  };

  #[test]
  fn matches_corner_positions() {
    let monitor = Rect::from_xy(0, 0, 1920, 1080);

    let frame_in_right_corner = Rect::from_xy(1919, 1050, 600, 600);
    assert!(is_in_corner(&frame_in_right_corner, &monitor));

    let frame_in_left_corner = Rect::from_xy(-599, 1050, 600, 600);
    assert!(is_in_corner(&frame_in_left_corner, &monitor));
  }

  #[test]
  fn does_not_match_non_corner_positions() {
    let monitor = Rect::from_xy(0, 0, 1920, 1080);
    let frame = Rect::from_xy(100, 100, 800, 600);

    assert!(!is_in_corner(&frame, &monitor));
  }

  #[test]
  fn detects_frame_deviation_beyond_tolerance() {
    let expected = Rect::from_xy(1602, 63, 1591, 1933);
    let within_tolerance = Rect::from_xy(1601, 64, 1592, 1932);
    let shifted_down = Rect::from_xy(1602, 90, 1591, 1933);

    assert!(!frames_differ_beyond_tolerance(
      &within_tolerance,
      &expected,
      1,
    ));
    assert!(frames_differ_beyond_tolerance(&shifted_down, &expected, 1,));
  }

  #[test]
  fn expected_tiling_frame_excludes_shadow_borders() {
    // A tiled Electron window at 150% DPI whose DWM frame is
    // `(7, 63, 1591, 1933)` has `(9, 0, 9, 9)` invisible shadow borders,
    // making its outer window rect `(-2, 63, 1609, 1942)`.
    let tiling_rect = Rect::from_xy(7, 63, 1591, 1933);
    let shadow_borders = RectDelta::new(
      LengthValue::from_px(9),
      LengthValue::from_px(0),
      LengthValue::from_px(9),
      LengthValue::from_px(9),
    );
    let expected = expected_tiling_frame(&tiling_rect, &RectDelta::zero());
    let with_shadow = tiling_rect.apply_delta(&shadow_borders, None);

    assert_eq!(expected, tiling_rect);
    assert_ne!(with_shadow, tiling_rect);
    assert!(frames_differ_beyond_tolerance(&with_shadow, &expected, 1));
  }

  #[test]
  fn expected_tiling_frame_applies_border_delta() {
    let tiling_rect = Rect::from_xy(100, 100, 800, 600);
    let border_delta = RectDelta::new(
      LengthValue::from_px(4),
      LengthValue::from_px(2),
      LengthValue::from_px(4),
      LengthValue::from_px(2),
    );

    assert_eq!(
      expected_tiling_frame(&tiling_rect, &border_delta),
      Rect::from_xy(96, 98, 808, 604)
    );
  }

  #[cfg(target_os = "windows")]
  #[test]
  fn max_track_size_must_fit_both_dimensions() {
    let required = Rect::from_xy(0, 0, 3204, 1942);

    assert!(max_track_size_fits(None, &required));
    assert!(max_track_size_fits(Some((3204, 1942)), &required));
    assert!(max_track_size_fits(Some((3204, 3000)), &required));
    assert!(!max_track_size_fits(Some((786, 461)), &required));
    assert!(!max_track_size_fits(Some((3204, 1941)), &required));
  }

  #[cfg(target_os = "windows")]
  #[test]
  fn auto_float_returns_after_late_constraint_change_without_resize() {
    use crate::{
      models::{TilingWindow, Workspace},
      test_utils::max_size::{Fixture, HiddenPlayer},
      traits::CommonGetters,
    };
    let player = HiddenPlayer::new();
    let tiled = TilingWindow::mock().native(player.native()).call();
    let workspace = Workspace::mock()
      .tiling_containers(vec![tiled.clone().into()])
      .call();
    let mut fixture = Fixture::new(vec![workspace.clone()]);
    let required = Rect::from_xy(0, 0, 1200, 800);
    super::float_window_for_max_size_constraint(
      &tiled.clone().into(),
      &Rect::from_xy(100, 100, 500, 300),
      &required,
      &mut fixture.state,
      &fixture.config,
    )
    .unwrap();
    let floating = fixture.state.windows()[0]
      .as_non_tiling_window()
      .unwrap()
      .clone();
    // More attempts than the previous 15-tick retry budget; no move/resize
    // event is delivered after the app eventually changes its constraint.
    for _ in 0..20 {
      assert!(!super::try_return_auto_floated_window_to_tiling(
        &floating,
        &mut fixture.state,
        &fixture.config,
      )
      .unwrap());
    }
    player.set_maximum(10000, 5000);
    assert!(super::try_return_auto_floated_window_to_tiling(
      &floating,
      &mut fixture.state,
      &fixture.config,
    )
    .unwrap());
    let restored = fixture.state.windows()[0].clone();
    assert!(restored.is_tiling_window());
    assert_eq!(restored.id(), tiled.id());
    assert_eq!(restored.workspace().unwrap().id(), workspace.id());
  }

  #[cfg(target_os = "windows")]
  #[test]
  fn auto_return_waits_for_drag_and_preserves_minimized_fullscreen_history(
  ) {
    use wm_common::{
      ActiveDrag, FloatingStateConfig, FullscreenStateConfig, WindowState,
    };

    use crate::{
      commands::window::update_window_state,
      models::{NonTilingWindow, Workspace},
      test_utils::max_size::{Fixture, HiddenPlayer},
      traits::WindowGetters,
    };
    let player = HiddenPlayer::new();
    player.set_maximum(10000, 5000);
    let floating = NonTilingWindow::mock().native(player.native()).call();
    let required = Rect::from_xy(0, 0, 1200, 800);
    floating.set_max_size_floating_required_outer(Some(required.clone()));
    let workspace = Workspace::mock()
      .non_tiling_windows(vec![floating.clone()])
      .call();
    let mut fixture = Fixture::new(vec![workspace]);
    let try_return = |fixture: &mut Fixture| {
      super::try_return_auto_floated_window_to_tiling(
        &floating,
        &mut fixture.state,
        &fixture.config,
      )
      .unwrap()
    };
    floating.set_active_drag(Some(ActiveDrag {
      operation: None,
      is_from_floating: true,
      initial_position: Rect::from_xy(100, 100, 500, 300),
    }));
    assert!(!try_return(&mut fixture));
    floating.set_active_drag(None);
    for state in [
      WindowState::Minimized,
      WindowState::Fullscreen(FullscreenStateConfig::default()),
    ] {
      floating.update_native_properties(|properties| {
        properties.is_minimized = state == WindowState::Minimized;
      });
      update_window_state(
        floating.clone().into(),
        state,
        &mut fixture.state,
        &fixture.config,
      )
      .unwrap();
      assert!(!try_return(&mut fixture));
      assert_eq!(
        floating.max_size_floating_required_outer(),
        Some(required.clone())
      );
      floating.update_native_properties(|properties| {
        properties.is_minimized = false;
      });
      update_window_state(
        floating.clone().into(),
        WindowState::Floating(FloatingStateConfig::default()),
        &mut fixture.state,
        &fixture.config,
      )
      .unwrap();
    }
    fixture.state.is_paused = true;
    assert!(!try_return(&mut fixture));
    fixture.state.is_paused = false;
    fixture
      .config
      .value
      .window_behavior
      .respect_max_size_constraints = false;
    assert!(!try_return(&mut fixture));
    fixture
      .config
      .value
      .window_behavior
      .respect_max_size_constraints = true;
    floating.set_max_size_floating_required_outer(None);
    assert!(!try_return(&mut fixture));
    floating.set_max_size_floating_required_outer(Some(required));
    assert!(try_return(&mut fixture));
  }
}
