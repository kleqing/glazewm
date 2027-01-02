//! Hidden native player and isolated container tree for regression tests.
use std::cell::Cell;

use tokio::sync::mpsc;
use windows::{
  core::w,
  Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::WindowsAndMessaging::{
      CreateWindowExW, DefWindowProcW, DestroyWindow, SetWindowLongPtrW,
      GWLP_WNDPROC, MINMAXINFO, WINDOW_EX_STYLE, WM_GETMINMAXINFO,
      WS_OVERLAPPEDWINDOW,
    },
  },
};
use wm_platform::{Dispatcher, NativeWindow, NativeWindowWindowsExt};

use crate::{
  commands::container::attach_container,
  models::{Monitor, RootContainer, Workspace},
  user_config::UserConfig,
  wm_state::WmState,
};

thread_local! {
  static MAX_TRACK_SIZE: Cell<(i32, i32)> = const { Cell::new((500, 300)) };
}

/// Handles maximum-size queries for the hidden test player.
unsafe extern "system" fn player_proc(
  hwnd: HWND,
  message: u32,
  wparam: WPARAM,
  lparam: LPARAM,
) -> LRESULT {
  if message == WM_GETMINMAXINFO {
    // SAFETY: Windows supplies a writable `MINMAXINFO` for this
    // synchronous message.
    let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
    let (width, height) = MAX_TRACK_SIZE.get();
    info.ptMaxTrackSize.x = width;
    info.ptMaxTrackSize.y = height;
    return LRESULT(0);
  }
  // SAFETY: Forward the unchanged callback parameters to the default
  // window procedure.
  unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

pub struct HiddenPlayer(HWND);

impl HiddenPlayer {
  /// Creates a hidden player owned by the current test thread.
  pub fn new() -> Self {
    MAX_TRACK_SIZE.set((500, 300));
    // SAFETY: The built-in STATIC class and null-terminated strings are
    // valid. No `WS_VISIBLE`: this fixture stays off the user's desktop.
    let hwnd = unsafe {
      CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        w!("STATIC"),
        w!("GlazeWM regression fixture"),
        WS_OVERLAPPEDWINDOW,
        100,
        100,
        500,
        300,
        None,
        None,
        None,
        None,
      )
    };
    assert_ne!(hwnd.0, 0);
    // SAFETY: The test thread owns this live window and keeps the callback
    // available until the window is destroyed.
    unsafe {
      SetWindowLongPtrW(
        hwnd,
        GWLP_WNDPROC,
        player_proc as *const () as isize,
      )
    };
    Self(hwnd)
  }

  /// Wraps the fixture's live native handle.
  pub fn native(&self) -> NativeWindow {
    NativeWindow::from_handle(self.0 .0)
  }

  /// Changes the tracking size returned by the next native query.
  pub fn set_maximum(&self, width: i32, height: i32) {
    assert!(self.native().is_valid());
    MAX_TRACK_SIZE.set((width, height));
  }
}

impl Drop for HiddenPlayer {
  /// Destroys the native window on its owning test thread.
  fn drop(&mut self) {
    // SAFETY: This fixture owns the live window and drops on its creating
    // thread.
    unsafe { DestroyWindow(self.0).unwrap() };
  }
}

pub struct Fixture {
  pub state: WmState,
  pub config: UserConfig,
}

impl Fixture {
  /// Creates an isolated WM tree and loads the checked-in sample config.
  pub fn new(workspaces: Vec<Workspace>) -> Self {
    let (event_tx, _) = mpsc::unbounded_channel();
    let (exit_tx, _) = mpsc::unbounded_channel();
    let state = WmState::new(Dispatcher::mock(), event_tx, exit_tx);
    let monitor = Monitor::mock().workspaces(workspaces).call();
    attach_container(
      &monitor.into(),
      &state.root_container.clone().into(),
      None,
    )
    .unwrap();
    let mut config = UserConfig::new(Some(
      std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../resources/assets/sample-config.yaml"),
    ))
    .unwrap();
    config.value.window_behavior.respect_max_size_constraints = true;
    Self { state, config }
  }
}

impl Drop for Fixture {
  /// Detaches the mock tree before production shutdown cleanup runs.
  fn drop(&mut self) {
    // Avoid production shutdown redraws: mock trees contain no desktop
    // windows.
    self.state.root_container = RootContainer::new();
  }
}
