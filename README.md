<div align="center">

> V3 is finally out - check out the changelog [here](https://github.com/kleqing/GlazeWM/releases) 🔥

  <br>
  <img src="./resources/assets/logo.svg" width="230" alt="GlazeWM logo" />
  <br>

# GlazeWM

**A tiling window manager for Windows inspired by i3wm.**

[![Downloads][downloads-badge]][downloads-link]

GlazeWM lets you easily organize windows and adjust their layout on the fly by using keyboard-driven commands.

[Installation](#installation) •
[Default keybindings](#default-keybindings) •
[Config documentation](#config-documentation) •
[FAQ](#faq) •
[Contributing ↗](https://github.com/kleqing/glazewm/blob/main/CONTRIBUTING.md)

![Demo video][demo-video]

</div>

### 🌟 Key features

- Simple YAML configuration
- Multi-monitor support
- Customizable rules for specific windows
- Built-in and custom automatic layouts (BSP, master/stack, spiral, grid, and more)
- Cursor-based insertion and smart split direction
- Exclusive-app mode for games, remote desktops, and other apps that need raw keyboard input
- Easy one-click installation
- Standalone application with no external companion apps required

## Installation

**The latest Windows installer is downloadable via [releases](https://github.com/kleqing/GlazeWM/releases).**

The installer is standalone and only installs GlazeWM (no companion apps are required or bundled).

On Windows, the installer requests administrator privileges and installs per machine into `C:\Program Files\glzr.io\GlazeWM`. GlazeWM also runs elevated at all times so its low-level keyboard hook keeps working while elevated windows are focused (Windows UIPI blocks non-elevated keyboard input in that case). To start at logon without a UAC prompt, the installer creates a Task Scheduler task named `GlazeWM` that runs elevated for the installing user; the installer removes this task on uninstall. Because GlazeWM is elevated, programs launched by `startup_commands`, `shutdown_commands`, `config_reload_commands`, and `shell-exec` are elevated as well — only run trusted commands. The generated default config starts with a note explaining this.

> Note: this fork publishes Windows releases only. Package-manager packages (Winget, Chocolatey, Scoop) track upstream GlazeWM and are not maintained for this fork.

## Contributing

Help fix something that annoys you, or add a feature you've been wanting for a long time! Contributions are very welcome.

Local development and guidelines are available in the [contributing guide](https://github.com/kleqing/glazewm/blob/main/CONTRIBUTING.md).

GlazeWM was originally created by Glzr Software Pte. Ltd. ([glzr-io/glazewm](https://github.com/glzr-io/glazewm)). This fork keeps the original GPL-3 license and copyright notices.

## Default keybindings

On the first launch of GlazeWM, a default configuration can optionally be generated.

Below is a cheat sheet of all available commands and their default keybindings.

![Infographic](/resources/assets/cheatsheet.png)

Additional bindings in the default config (not shown in the infographic):

| Binding             | Command                                            | Description                                                    |
| ------------------- | -------------------------------------------------- | -------------------------------------------------------------- |
| `alt+shift+v`       | `toggle-auto-layout`                               | Toggle live auto layout for the focused workspace.             |
| `alt+ctrl+v`        | `cycle-auto-layout`                                | Select the next layout in `auto_layout.cycle`.                 |
| `alt+shift+ctrl+v`  | `apply-current-layout`                             | Arrange the workspace once with the current layout, then stop. |
| `alt+e`             | — (`general.exclusive_apps.bindings`)              | Toggle exclusive-app mode.                                     |

## Config documentation

The [default config](https://github.com/kleqing/glazewm/blob/main/resources/assets/sample-config.yaml) file is generated at `%userprofile%\.config\glazewm\config.yaml` on Windows and `~/.glzr/glazewm/config.yaml` on macOS. An existing Windows config at `%userprofile%\.glzr\glazewm\config.yaml` is copied to the new location on first launch; the legacy file is kept.

To use a different config file location, you can launch the GlazeWM executable with the CLI argument `--config="..."`, like so:

```sh
./glazewm.exe start --config="C:\<PATH_TO_CONFIG>\config.yaml"
```

Or pass a value for the `GLAZEWM_CONFIG_PATH` environment variable:

```sh
setx GLAZEWM_CONFIG_PATH "C:\<PATH_TO_CONFIG>\config.yaml"
```

With the benefit of using a custom path being that you can choose a different name for the config file, such as `glazewm.yaml`.

Error logs are written to `errors.log` in the same platform config directory (`%USERPROFILE%\.config\glazewm\errors.log` on Windows, `~/.glzr/glazewm/errors.log` on macOS). The generated default config contains comments explaining every option.

> On Windows, GlazeWM runs as administrator; see [Installation](#installation) for why and for the Task Scheduler task used at logon. Commands run by GlazeWM (including `startup_commands`, `shutdown_commands`, `config_reload_commands`, and `shell-exec`) inherit administrator privileges.

### Config: General

```yaml
general:
  # Commands to run when the WM has started (e.g. to run a script or launch
  # another application).
  startup_commands: []

  # Commands to run just before the WM is shutdown.
  shutdown_commands: []

  # Commands to run after the WM config has reloaded.
  config_reload_commands: []

  # Whether to automatically focus windows underneath the cursor.
  focus_follows_cursor: false

  # Whether to switch back and forth between the previously focused
  # workspace when focusing the current workspace.
  toggle_workspace_on_refocus: false

  cursor_jump:
    # Whether to automatically move the cursor on the specified trigger.
    enabled: true

    # Trigger for cursor jump:
    # - "monitor_focus": Jump when focus changes between monitors.
    # - "window_focus": Jump when focus changes between windows.
    trigger: "monitor_focus"

  # How windows are hidden when switching workspaces:
  # - "cloak": (Windows-only) Recommended option for Windows.
  # - "hide": (Windows-only) Legacy option with stability issues in some apps.
  # - "place_in_corner": Always used on macOS.
  hide_method: "cloak"

  # Whether to show windows from all workspaces in the native taskbar.
  show_all_in_taskbar: false

  # Pass keyboard input through to matching apps. See "Config: Exclusive apps".
  exclusive_apps:
    enabled: false
    bindings: ["alt+e"]
    apps: []
```

### Config: Exclusive apps

`general.exclusive_apps` makes GlazeWM stop handling its keybindings while a matching application window is focused, so the application receives keyboard input directly (useful for games, remote desktops, etc.).

- `enabled`: whether exclusive mode starts enabled. Default `false`.
- `bindings`: keybindings that toggle exclusive mode at runtime. Default `["alt+e"]`. A binding that conflicts with a regular keybinding is ignored with a warning in the log; use the tray menu instead.
- `apps`: match rules. Each rule must define at least one of `window_process`, `window_class` (Windows-only), or `window_title`, using the same match forms as window rules (`equals`, `includes`, `regex`, `not_equals`, `not_regex`). `display_name` is optional and sets the friendly label shown in the tray menu.

The system tray **Exclusive apps** submenu toggles the mode and lists configured apps grouped by process, class, and title.

```yaml
general:
  exclusive_apps:
    enabled: false
    bindings: ["alt+e"]
    apps:
      - display_name: "Genshin Impact"
        window_process: { equals: "GenshinImpact" }
      - display_name: "Picture in Picture"
        window_title: { regex: "[Pp]icture.in.[Pp]icture" }
        window_class: { regex: "Chrome_WidgetWin_1|MozillaDialogClass" }
```

### Config: Keybindings

The available keyboard shortcuts can be customized via the `keybindings` option. A keybinding consists of one or more key combinations and one or more commands to run when pressed.

It's recommended to use the alt key for keybindings. The Windows key is unfortunately a pain to remap, since the OS reserves certain keybindings (e.g. `lwin+l`).

```yaml
keybindings:
  # Command(s) to run.
  - commands: ["focus --workspace 1"]

    # Key combination(s) to trigger the keybinding.
    bindings: ["alt+1"]

  # Multiple commands can be run in a sequence (e.g. to move a window to a
  # workspace + focus workspace).
  - commands: ["move --workspace 1", "focus --workspace 1"]
    bindings: ["alt+shift+1"]
```

**Full list of keys that can be used for keybindings:**

<details>
<summary>Keys list</summary>

| Key                   | Description                                                               |
| --------------------- | ------------------------------------------------------------------------- |
| `a` - `z`             | Alphabetical letter keys                                                  |
| `0` - `9`             | Number keys                                                               |
| `numpad0` - `numpad9` | Numerical keypad keys                                                     |
| `f1` - `f24`          | Function keys                                                             |
| `shift`               | Either left or right SHIFT key                                            |
| `lshift`              | The left SHIFT key                                                        |
| `rshift`              | The right SHIFT key                                                       |
| `control`             | Either left or right CTRL key                                             |
| `lctrl`               | The left CTRL key                                                         |
| `rctrl`               | The right CTRL key                                                        |
| `alt`                 | Either left or right ALT key                                              |
| `lalt`                | The left ALT key                                                          |
| `ralt`                | The right ALT key                                                         |
| `lwin`                | The left ⊞ Windows logo key                                               |
| `rwin`                | The right ⊞ Windows logo key                                              |
| `space`               | The spacebar key                                                          |
| `escape`              | The ESCAPE key                                                            |
| `back`                | The BACKSPACE key                                                         |
| `tab`                 | The TAB key                                                               |
| `enter`               | The ENTER key                                                             |
| `left`                | The ← arrow key                                                           |
| `right`               | The → arrow key                                                           |
| `up`                  | The ↑ arrow key                                                           |
| `down`                | The ↓ arrow key                                                           |
| `num_lock`            | The NUM LOCK key                                                          |
| `scroll_lock`         | The SCROLL LOCK key                                                       |
| `caps_lock`           | The CAPS LOCK key                                                         |
| `page_up`             | The PAGE UP key                                                           |
| `page_down`           | The PAGE DOWN key                                                         |
| `insert`              | The INSERT key                                                            |
| `delete`              | The DELETE key                                                            |
| `end`                 | The END key                                                               |
| `home`                | The HOME key                                                              |
| `print_screen`        | The PRINT SCREEN key                                                      |
| `multiply`            | The `*` key (only on numpad)                                              |
| `add`                 | The `+` key (only on numpad)                                              |
| `subtract`            | The `-` key (only on numpad)                                              |
| `decimal`             | The DEL key (only on numpad)                                              |
| `divide`              | The `/` key (only on numpad)                                              |
| `volume_up`           | The volume up key                                                         |
| `volume_down`         | The volume down key                                                       |
| `volume_mute`         | The volume mute key                                                       |
| `media_next_track`    | The media next track key                                                  |
| `media_prev_track`    | The media prev track key                                                  |
| `media_stop`          | The media stop key                                                        |
| `media_play_pause`    | The media play/pause key                                                  |
| `oem_semicolon`       | The `;`/`:` key on a US standard keyboard (varies by keyboard)            |
| `oem_question`        | The `/`/`?` key on a US standard keyboard (varies by keyboard)            |
| `oem_tilde`           | The `` ` ``/`~` key on a US standard keyboard (varies by keyboard)        |
| `oem_open_brackets`   | The `[`/`{` key on a US standard keyboard (varies by keyboard)            |
| `oem_pipe`            | The `\`/`\|` key on a US standard keyboard (varies by keyboard)           |
| `oem_close_brackets`  | The `]`/`}` key on a US standard keyboard (varies by keyboard)            |
| `oem_quotes`          | The `'`/`"` key on a US standard keyboard (varies by keyboard)            |
| `oem_8`               | The `` ` ``/`¬` key on a UK keyboard (varies by keyboard)                 |
| `oem_102`             | The `\`/`\|` key next to left Shift on ISO keyboards (varies by keyboard) |
| `oem_plus`            | The `=`/`+` key on a US standard keyboard (varies by keyboard)            |
| `oem_comma`           | The `,`/`<` key on a US standard keyboard (varies by keyboard)            |
| `oem_minus`           | The `-`/`_` key on a US standard keyboard (varies by keyboard)            |
| `oem_period`          | The `.`/`>` key on a US standard keyboard (varies by keyboard)            |
| `muhenkan`            | The 無変換 (non-convert) key for Japanese keyboard layouts                |
| `henkan`              | The 変換 (convert) key for Japanese keyboard layouts                      |

</details>

If a key is not in the list above, it is likely still supported if you use its character in a keybinding (e.g. `alt+å` for the Norwegian Å character).

> German and US international keyboards treat the right-side alt key differently. For these keyboard layouts, use `ralt+ctrl` instead of `ralt` to bind the right-side alt key.

### Config: Gaps

The gaps between windows can be changed via the `gaps` property in the config file. Inner and outer gaps are set separately.

```yaml
gaps:
  # Gap between adjacent windows.
  inner_gap: "20px"

  # Gap between windows and the screen edge.
  outer_gap:
    top: "20px"
    right: "20px"
    bottom: "20px"
    left: "20px"
```

### Config: Initial tiling direction

`initial_tiling_direction` sets the initial tiling direction for new workspaces:

- `"horizontal"`: side by side; new tiled windows are placed to the right.
- `"vertical"`: one above the other; new tiled windows are placed below.
- `"default"`: picks `"horizontal"` on landscape monitors and `"vertical"` on portrait monitors.

```yaml
initial_tiling_direction: "default"
```

### Config: Smart direction

`smart_direction` automatically chooses the split direction for new windows based on the focused tile's shape: a wide tile is split left/right and a tall tile is split top/bottom. It only affects new insertions (it does not rearrange existing windows), is suspended while live auto layout is active, and a manual tiling edit turns it off for that workspace. The default is `false`, preserving i3-style manual behavior.

Use `per_workspace` (keyed by workspace `name`) to override the global value:

```yaml
smart_direction:
  enabled: false
  per_workspace:
    "1": true
    "2": false
```

### Config: Workspaces

Workspaces need to be predefined via the `workspaces` property in the config file. A workspace is automatically assigned to each monitor on startup.

```yaml
workspaces:
  # This is the unique ID for the workspace. It's used in keybinding
  # commands, and is also the label shown in 3rd-party apps if
  # `display_name` is not provided.
  - name: "1"

    # Optional override for the workspace label used in 3rd-party apps.
    # Does not need to be unique.
    display_name: "Work"

    # Optionally force the workspace on a specific monitor if it exists.
    # 0 is your leftmost screen, 1 is the next one to the right, and so on.
    bind_to_monitor: 0

    # Optionally prevent workspace from being deactivated when empty.
    keep_alive: false
```

### Config: Window rules

Commands can be run when a window is first launched. This is useful for adding window-specific behaviors like always starting a window as fullscreen or assigning to a specific workspace.

Windows can be targeted by their process, class, and title. Multiple matching criteria can be used together to target a window more precisely.

```yaml
window_rules:
  - commands: ["move --workspace 1"]
    match:
      # Move browsers to workspace 1.
      - window_process: { regex: "msedge|brave|chrome" }

  - commands: ["ignore"]
    match:
      # Ignores picture-in-picture windows for browsers.
      # Note that *both* the title and class must match for the rule to run.
      - window_title: { regex: "[Pp]icture.in.[Pp]icture" }
        window_class: { regex: "Chrome_WidgetWin_1|MozillaDialogClass" }
```

### Config: Window effects

Visual effects can be applied to windows via the `window_effects` option. Currently, colored borders are the only effect available with more to come in the future.

> Note: Window effects are exclusive to Windows 11.

```yaml
window_effects:
  # Visual effects to apply to the focused window.
  focused_window:
    # Highlight the window with a colored border.
    border:
      enabled: true
      color: "#0000ff"

  # Visual effects to apply to non-focused windows.
  other_windows:
    border:
      enabled: false
      color: "#d3d3d3"
```

### Config: Window behavior

The `window_behavior` config option exists to customize the states that a window can be in (`tiling`, `floating`, `minimized`, and `fullscreen`).

```yaml
window_behavior:
  # New windows are created in this state whenever possible.
  # Allowed values: "tiling", "floating".
  initial_state: "tiling"

  # Insert new tiled windows beside the tiled window under the cursor.
  # The cursor position chooses the side. Only applies on manual-layout
  # workspaces; live auto layout takes precedence. Off by default.
  cursor_based_insertion: false

  # Respect the maximum window size declared by apps. A tiled window whose
  # maximum size cannot fit its tile is moved to floating with its own
  # bounds preserved (e.g. a music player's mini player), and returns to
  # tiling once its maximum size fits again. Windows only. Off by default.
  respect_max_size_constraints: false
  max_size_floating_follow_workspace: when_on_top

  # Sets the default options for when a new window is created. This also
  # changes the defaults for when the state change commands, like
  # `set-floating`, are used without any flags.
  state_defaults:
    floating:
      # Whether to center floating windows by default.
      centered: true

      # Whether to show floating windows as always on top.
      shown_on_top: false

    fullscreen:
      # Maximize the window if possible. If the window doesn't have a
      # maximize button, then it'll be made fullscreen normally instead.
      maximized: false
```

`cursor_based_insertion` inserts a new tiled window beside the tiled window under the cursor, with the cursor position choosing the side. It only applies on manual-layout workspaces (live auto layout takes precedence). If the cursor is over a floating window, empty space, or an unmanaged window, the default insertion behavior is used.

`respect_max_size_constraints` (Windows only) makes GlazeWM respect the maximum tracking size that apps declare for their windows. If a tiled window's maximum size cannot fit its tiling rect, GlazeWM moves it to floating while keeping the bounds chosen by the app, and returns it to tiling when its maximum size fits again. This lets compact or mini player windows stay at their intended size instead of being stretched to fill a tile.

GlazeWM rechecks auto-floated windows every 250ms, including when the app changes its constraints without sending another move/resize event. Moving or resizing the compact player keeps its tiling history; an explicit `set-floating` command takes over and cancels automatic return. Windows that were already floating are unaffected. Minimized and fullscreen windows retain their history and are rechecked after returning to floating.

`max_size_floating_follow_workspace` (Windows only, requires `respect_max_size_constraints`) controls whether these auto-floated windows move to the displayed workspace on the same monitor. `when_on_top` (default) follows only while always-on-top is enabled by the app or GlazeWM; `always` follows regardless; `never` keeps the player on its current workspace. Following preserves placement and the focused window. Returning to normal inserts the player into its current workspace. GlazeWM preserves app-enabled always-on-top for these players during redraws.

**Media player limitations:** Some media players may briefly show blank or solid-colored areas, retain the mini player's content size, or appear to stutter while returning to a normal window, even when the correct tiling or floating state is restored. Restoring window state does not guarantee a smooth visual transition.

In local testing, Windows Media Player showed a blue region for approximately 1–2 seconds while the outer window had already expanded and its content still occupied the previous compact area. This also occurred with GlazeWM paused; the user reported that disabling Windows Battery Saver did not resolve it either. The cause of the content-rendering delay has not been isolated between the app and Windows. Other media players may behave differently.

### Config: Auto layout

GlazeWM can automatically arrange tiled windows using a built-in or custom layout. Auto layout is off by default. When live mode is enabled, GlazeWM recalculates only the affected workspace whenever tiled windows are added, removed, or moved. A manual tiling edit disables live mode for that workspace.

```yaml
auto_layout:
  # Initial enabled state for workspaces without a per-workspace override.
  enabled: false

  # Layout used by default. Can be a built-in layout or a custom layout from
  # `layout`. "dwindle" is accepted as an alias for "bsp".
  default: "bsp"

  # Save runtime layout choices to `auto-layout-state.yaml` beside this file
  # and restore them after a restart. When false, runtime choices are
  # forgotten on restart and these config defaults are used again.
  remember_state: false

  # Ordered layout names used by `cycle-auto-layout`. Unknown/removed names
  # are skipped.
  cycle:
    ["columns", "rows", "bsp", "spiral", "fibonacci", "master", "grid", "focus"]

  # Per-workspace overrides keyed by workspace name. A layout name inherits
  # the global `enabled` value; an object can override `enabled` and/or
  # `layout`.
  per_workspace:
    "1":
      enabled: true
      layout: "master"
    "2": "focus"
```

Built-in layouts:

| Name              | Behavior                                                                 |
| ----------------- | ------------------------------------------------------------------------ |
| `columns`         | Equal-width columns side by side.                                        |
| `rows`            | Equal-height rows stacked top to bottom.                                 |
| `bsp`             | Recursive 50/50 splits alternating between horizontal and vertical.      |
| `dwindle`         | Alias for `bsp` (prefer `bsp` in new configs).                           |
| `spiral`          | Alternating spiral splits using a constant ~62/38 split at each step.    |
| `fibonacci`       | Alternating spiral splits using ~62/38 and ~38/62 splits.                |
| `master`          | Main pane (60%) on the left; other windows stacked on the right (40%).   |
| `centered_master` | Main pane (60%) centered; other windows stacked on both sides.           |
| `right_main`      | Main pane (60%) on the right; other windows stacked on the left (40%).   |
| `bottom_stack`    | Main pane (60%) on top; other windows arranged side by side below (40%). |
| `grid`            | Near-square grid of equal cells, filled row by row.                      |

Layout commands and default bindings:

| Command                           | Default binding     | Description                                                                                              |
| --------------------------------- | ------------------- | -------------------------------------------------------------------------------------------------------- |
| `toggle-auto-layout`              | `alt+shift+v`       | Toggle live auto layout for the focused workspace.                                                       |
| `cycle-auto-layout`               | `alt+ctrl+v`        | Select the next valid layout in `auto_layout.cycle`. Keeps the current live setting; applies immediately if live mode is on. |
| `select-auto-layout --name <name>` | —                   | Select an exact layout without changing the live setting; applies immediately if live mode is on.         |
| `apply-layout --name <name>`      | —                   | Arrange the workspace once with the named layout, then leave live mode off.                              |
| `apply-current-layout`            | `alt+shift+ctrl+v`  | Arrange the workspace once with its currently selected layout, then leave live mode off.                 |
| `reapply-layout-config`           | —                   | Reset the workspace's runtime layout state to the values in the config file.                             |

The tray **Auto layout** submenu provides the same actions: toggle, **Next layout**, a **Layout** picker, **Arrange once**, and **Reset to config**.

### Config: Custom layouts

Named layouts are defined under `layout` and can be referenced anywhere a layout name is accepted (`auto_layout.default`, `auto_layout.per_workspace`, layout commands). Custom names cannot conflict with built-in layout names.

- `display_name` (root only): friendly label shown in the tray menu.
- `direction` (split nodes only): `horizontal` or `vertical`.
- `children` (split nodes only): at least two children; every child needs a positive percentage `size` and sibling sizes must total `100%`. Root cannot set `size`.
- Leaf nodes (no `children`) are window slots. Extra windows extend the last slot with alternating BSP splits; unused slots are omitted.

```yaml
layout:
  focus:
    display_name: "Focus"
    direction: "horizontal"
    children:
      - size: "60%"
      - size: "40%"
        direction: "vertical"
        children:
          - size: "50%"
          - size: "50%"
```

### Config: Binding modes

Binding modes are used to modify keybindings while GlazeWM is running.

A binding mode can be enabled with `wm-enable-binding-mode --name <NAME>` and disabled with `wm-disable-binding-mode --name <NAME>`.

```yaml
binding_modes:
  # When enabled, the focused window can be resized via arrow keys or HJKL.
  - name: "resize"
    keybindings:
      - commands: ["resize --width -2%"]
        bindings: ["h", "left"]
      - commands: ["resize --width +2%"]
        bindings: ["l", "right"]
      - commands: ["resize --height +2%"]
        bindings: ["k", "up"]
      - commands: ["resize --height -2%"]
        bindings: ["j", "down"]
      # Press enter/escape to return to default keybindings.
      - commands: ["wm-disable-binding-mode --name resize"]
        bindings: ["escape", "enter"]
```

## FAQ

**Q: How do I run GlazeWM on startup?**

On Windows, the installer creates a Task Scheduler task named `GlazeWM` that starts GlazeWM elevated at logon without a UAC prompt. Right-click the GlazeWM icon in the system tray and toggle "Run on system startup" to remove or recreate that task. On macOS, the same tray menu item toggles launching GlazeWM at login.

**Q: How can I create `<insert layout>`?**

GlazeWM has native automatic layouts. Enable live auto layout for the focused workspace with `toggle-auto-layout` (default `alt+shift+v`), cycle layouts with `cycle-auto-layout` (default `alt+ctrl+v`), or apply a layout once with `apply-current-layout` (default `alt+shift+ctrl+v`). See [Config: Auto layout](#config-auto-layout) for built-in layouts and per-workspace defaults, and [Config: Custom layouts](#config-custom-layouts) for defining your own layouts.

For manual layouts, change the tiling direction with `alt+v`. This changes where the next window is placed _in relation to the current window_: if horizontal, the new window is placed to the right; if vertical, it is placed below. This also applies when moving windows; the tiling direction of the stationary window affects where the moved window is placed.

**Q: How do I create a rule for `<insert application>`?**

To match a specific application, you need a command to execute and either the window's process name, title, or class name. For example, if you use Flow-Launcher and want to make the settings window float, you can do the following:

```yaml
window_rules:
  - commands: ["set-floating"]
    match:
      - window_process: { equals: "Flow.Launcher" }
        window_title: { equals: "Settings" }
```

Programs like Winlister or AutoHotkey's Window Spy can be useful for getting info about a window.

**Q: How can I ignore GlazeWM's keybindings when `<insert application>` is focused?**

Use `general.exclusive_apps` (see [Config: Exclusive apps](#config-exclusive-apps)): list the application under `apps` and toggle exclusive mode with `alt+e` or the tray menu, or set `enabled: true` to start with it enabled. As a temporary global switch, `alt+shift+p` in the default config toggles `wm-toggle-pause`, which disables window management and all other keybindings until pressed again.

[downloads-badge]: https://img.shields.io/github/downloads/kleqing/glazewm/total?logo=github&logoColor=white
[downloads-link]: https://github.com/kleqing/glazewm/releases
[demo-video]: resources/assets/demo.webp
