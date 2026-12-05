use std::{
  collections::HashMap,
  sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
  },
};

use tokio::sync::mpsc;

use crate::{
  platform_event::KeybindingEvent, platform_impl, Dispatcher, Key,
};

/// Modifier key groups, where each entry maps a generic key (e.g.
/// `Key::Shift`) to all its variants (e.g. `Key::LShift`, `Key::RShift`).
///
/// `Cmd` and `Win` are treated as aliases within the same group.
const MODIFIER_GROUPS: &[(Key, &[Key])] = &[
  (Key::Shift, &[Key::Shift, Key::LShift, Key::RShift]),
  (Key::Ctrl, &[Key::Ctrl, Key::LCtrl, Key::RCtrl]),
  (Key::Alt, &[Key::Alt, Key::LAlt, Key::RAlt]),
  (
    Key::Win,
    &[
      Key::Win,
      Key::LWin,
      Key::RWin,
      Key::Cmd,
      Key::LCmd,
      Key::RCmd,
    ],
  ),
];

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Keybinding(Vec<Key>);

impl Keybinding {
  /// Creates a new keybinding from a vector of keys.
  ///
  /// # Errors
  ///
  /// Returns [`Error::InvalidKeybinding`] if the keybinding is empty.
  pub fn new(keys: Vec<Key>) -> crate::Result<Self> {
    if keys.is_empty() {
      return Err(crate::Error::InvalidKeybinding);
    }

    Ok(Self(keys))
  }

  /// Returns the keys in the keybinding.
  #[must_use]
  pub fn keys(&self) -> &[Key] {
    &self.0
  }

  /// Returns the trigger key in the keybinding.
  #[must_use]
  #[allow(clippy::missing_panics_doc)]
  pub fn trigger_key(&self) -> &Key {
    // SAFETY: Keys vector is verified to be non-empty in
    // `Keybinding::new`.
    self.0.last().unwrap()
  }
}

/// Identifies whether a keybinding is a normal command or feature toggle.
#[derive(Clone, Copy, Debug)]
enum KeybindingKind {
  Regular,
  ExclusiveAppsToggle,
}

#[derive(Clone, Debug)]
struct MappedKeybinding {
  keybinding: Keybinding,
  kind: KeybindingKind,
}

type KeybindingMap = HashMap<Key, Vec<MappedKeybinding>>;
type SharedKeybindingMap = Arc<Mutex<KeybindingMap>>;

/// A listener for system-wide keybindings.
#[derive(Debug)]
pub struct KeybindingListener {
  /// A receiver channel for outgoing keybinding events.
  event_rx: mpsc::UnboundedReceiver<KeybindingEvent>,

  /// A map of keybindings to their trigger key and purpose.
  ///
  /// The trigger key is the final key in a keybinding. For example, in
  /// the keybinding `[Key::Cmd, Key::Shift, Key::A]`, `Key::A` is the
  /// trigger key.
  keybinding_map: SharedKeybindingMap,

  /// Whether matching application windows should receive normal
  /// keybindings.
  exclusive_apps_active: Arc<AtomicBool>,

  /// Whether the listener is currently enabled.
  enabled: Arc<AtomicBool>,

  /// The underlying keyboard hook used to listen for key events.
  keyboard_hook: platform_impl::KeyboardHook,
}

impl KeybindingListener {
  /// Creates an instance of `KeybindingListener`.
  pub fn new(
    keybindings: &[Keybinding],
    exclusive_apps_bindings: &[Keybinding],
    dispatcher: &Dispatcher,
  ) -> crate::Result<Self> {
    let (event_tx, event_rx) = mpsc::unbounded_channel();

    let keybinding_map = Arc::new(Mutex::new(
      Self::create_keybinding_map(keybindings, exclusive_apps_bindings),
    ));

    let enabled = Arc::new(AtomicBool::new(true));
    let exclusive_apps_active = Arc::new(AtomicBool::new(false));

    let keyboard_hook = Self::create_keyboard_hook(
      keybinding_map.clone(),
      enabled.clone(),
      exclusive_apps_active.clone(),
      event_tx,
      dispatcher,
    )?;

    Ok(Self {
      event_rx,
      keybinding_map,
      exclusive_apps_active,
      enabled,
      keyboard_hook,
    })
  }

  /// Returns the next keybinding event from the listener.
  ///
  /// This will block until a keybinding event is available.
  pub async fn next_event(&mut self) -> Option<KeybindingEvent> {
    self.event_rx.recv().await
  }

  /// Updates regular keybindings and always-active exclusive-app toggles.
  ///
  /// # Panics
  ///
  /// If the internal mutex is poisoned.
  pub fn update(
    &self,
    keybindings: &[Keybinding],
    exclusive_apps_bindings: &[Keybinding],
  ) {
    *self.keybinding_map.lock().unwrap() =
      Self::create_keybinding_map(keybindings, exclusive_apps_bindings);
  }

  /// Enables or disables application-specific keybinding exclusion.
  pub fn set_exclusive_apps_active(&self, active: bool) {
    self.exclusive_apps_active.store(active, Ordering::Relaxed);
  }

  /// Enables or disables the keybinding listener.
  pub fn enable(&mut self, enabled: bool) {
    self.enabled.store(enabled, Ordering::Relaxed);
  }

  /// Terminates the keybinding listener.
  pub fn terminate(&mut self) -> crate::Result<()> {
    self.keyboard_hook.terminate()
  }

  /// Creates and starts the keyboard hook with the given callback.
  fn create_keyboard_hook(
    keybinding_map: SharedKeybindingMap,
    enabled: Arc<AtomicBool>,
    exclusive_apps_active: Arc<AtomicBool>,
    event_tx: mpsc::UnboundedSender<KeybindingEvent>,
    dispatcher: &Dispatcher,
  ) -> crate::Result<platform_impl::KeyboardHook> {
    platform_impl::KeyboardHook::new(
      move |event: platform_impl::KeyEvent| -> bool {
        if !enabled.load(Ordering::Relaxed) || !event.is_keypress {
          return false;
        }

        let Ok(keybinding_map) = keybinding_map.lock() else {
          tracing::error!("Failed to acquire lock on keybinding map.");
          return false;
        };

        // Find keybinding candidates whose trigger key is the pressed key.
        let Some(candidates) = keybinding_map.get(&event.key) else {
          return false;
        };

        let mut cached_key_states = HashMap::new();

        // Find the matching keybindings based on the pressed keys.
        let matched_keybindings =
          candidates.iter().filter(|mapped_keybinding| {
            mapped_keybinding.keybinding.keys().iter().all(|&key| {
              if key == event.key {
                return true;
              }

              *cached_key_states
                .entry(key)
                .or_insert_with(|| event.is_key_down(key))
            })
          });

        // Find the longest matching keybinding.
        let Some(longest_keybinding) =
          matched_keybindings.max_by_key(|mapped_keybinding| {
            (
              mapped_keybinding.keybinding.keys().len(),
              matches!(
                mapped_keybinding.kind,
                KeybindingKind::ExclusiveAppsToggle
              ),
            )
          })
        else {
          return false;
        };

        // Reject if any modifier keys not in the keybinding are held.
        let has_extra_modifiers = MODIFIER_GROUPS
          .iter()
          // Filter out modifier groups that have keys in the keybinding.
          .filter(|(_, group_keys)| {
            !group_keys.iter().any(|key| {
              longest_keybinding.keybinding.keys().contains(key)
            })
          })
          // Use the group's "generic" key (e.g. `Key::Shift`) to check if
          // the modifier is held. This avoids lookups for `Key::LShift`
          // and `Key::RShift`.
          .any(|(generic_key, _)| {
            cached_key_states
              .get(generic_key)
              .copied()
              .unwrap_or_else(|| event.is_key_down(*generic_key))
          });

        if has_extra_modifiers {
          return false;
        }

        let is_exclusive_apps_toggle = matches!(
          longest_keybinding.kind,
          KeybindingKind::ExclusiveAppsToggle
        );
        if exclusive_apps_active.load(Ordering::Relaxed)
          && !is_exclusive_apps_toggle
        {
          return false;
        }

        let _ = event_tx.send(KeybindingEvent {
          keybinding: longest_keybinding.keybinding.clone(),
          is_exclusive_apps_toggle,
        });

        true
      },
      dispatcher,
    )
  }

  /// Builds the keybinding map from configs.
  fn create_keybinding_map(
    keybindings: &[Keybinding],
    exclusive_apps_bindings: &[Keybinding],
  ) -> KeybindingMap {
    let mut keybinding_map = HashMap::new();

    for keybinding in keybindings {
      keybinding_map
        .entry(*keybinding.trigger_key())
        .or_insert_with(Vec::new)
        .push(MappedKeybinding {
          keybinding: keybinding.clone(),
          kind: KeybindingKind::Regular,
        });
    }

    for keybinding in exclusive_apps_bindings {
      keybinding_map
        .entry(*keybinding.trigger_key())
        .or_insert_with(Vec::new)
        .push(MappedKeybinding {
          keybinding: keybinding.clone(),
          kind: KeybindingKind::ExclusiveAppsToggle,
        });
    }

    keybinding_map
  }
}

impl Drop for KeybindingListener {
  fn drop(&mut self) {
    let _ = self.terminate();
  }
}
