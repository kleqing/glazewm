use std::collections::{HashMap, HashSet};

use anyhow::{bail, Context};
use wm_common::{LayoutNodeConfig, TilingDirection};
use wm_platform::Rect;

use crate::{
  commands::container::set_focused_descendant,
  models::{Container, SplitContainer, TilingWindow, Workspace},
  traits::{
    CommonGetters, PositionGetters, TilingDirectionGetters,
    TilingSizeGetters,
  },
  user_config::UserConfig,
  wm_state::WmState,
};

#[derive(Clone)]
enum LayoutNode {
  Window(TilingWindow),
  Split {
    direction: TilingDirection,
    children: Vec<(f32, LayoutNode)>,
  },
}

impl LayoutNode {}

/// Applies a named layout to the tiled windows in `workspace`.
///
/// The layout plan is built and checked before the workspace tree is
/// changed.
pub fn apply_layout(
  workspace: &Workspace,
  layout_name: &str,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  if !config.value.has_layout(layout_name) {
    bail!("Unknown auto layout '{layout_name}'.");
  }

  let windows = collect_tiling_windows(workspace);
  if windows.is_empty() {
    return Ok(());
  }

  let mut focused_windows = Vec::new();
  collect_focus_order(&workspace.clone().into(), &mut focused_windows);
  let focus_ranks = focused_windows
    .into_iter()
    .enumerate()
    .map(|(rank, id)| (id, rank))
    .collect::<HashMap<_, _>>();

  let root = build_layout_tree(layout_name, &windows, config)?;
  let root_direction = layout_root_direction(layout_name, config, &root);

  let non_tiling = workspace
    .children()
    .into_iter()
    .filter(|child| {
      child
        .as_window_container()
        .is_ok_and(|window| !window.is_tiling_window())
    })
    .collect::<Vec<_>>();

  // Detach all old split nodes before assigning windows to the new tree.
  let old_splits = workspace
    .descendants()
    .filter_map(|container| container.as_split().cloned())
    .collect::<Vec<_>>();
  workspace.borrow_children_mut().clear();
  workspace.borrow_child_focus_order_mut().clear();
  for split in old_splits {
    *split.borrow_parent_mut() = None;
    *split.borrow_children_mut() = Default::default();
    *split.borrow_child_focus_order_mut() = Default::default();
  }

  workspace.set_tiling_direction(root_direction);
  let root_children = append_root_children(
    root,
    workspace,
    &focus_ranks,
    &config.value.gaps,
  )?;

  let mut children = root_children
    .iter()
    .map(|(container, _)| container.clone())
    .collect::<Vec<_>>();
  let mut child_ranks = root_children;
  for child in non_tiling {
    *child.borrow_parent_mut() = Some(workspace.clone().into());
    child_ranks
      .push((child.clone(), child_focus_rank(&child, &focus_ranks)));
    children.push(child);
  }

  let mut focus_order = child_ranks
    .iter()
    .map(|(child, rank)| (*rank, child.id()))
    .collect::<Vec<_>>();
  focus_order.sort_by_key(|(rank, _)| *rank);

  *workspace.borrow_children_mut() = children.into();
  *workspace.borrow_child_focus_order_mut() =
    focus_order.into_iter().map(|(_, id)| id).collect();

  // Keep focus on the same window after replacing intermediate split
  // nodes.
  if let Some((focused_id, _)) =
    focus_ranks.iter().min_by_key(|(_, rank)| *rank)
  {
    if let Some(focused) = state.container_by_id(*focused_id) {
      set_focused_descendant(&focused, None);
    }
  }

  let window_rects = compute_workspace_rects(workspace)?;
  let workspace_window_ids = workspace
    .descendants()
    .filter_map(|container| container.as_window_container().ok())
    .map(|window| window.id())
    .collect::<Vec<_>>();
  state
    .pending_sync
    .clear_window_rects_for(workspace_window_ids);
  state.pending_sync.queue_window_rects(window_rects);
  state
    .pending_sync
    .queue_container_to_redraw(workspace.clone());
  Ok(())
}

fn collect_focus_order(
  container: &Container,
  window_ids: &mut Vec<uuid::Uuid>,
) {
  let children = container.children();
  let children_by_id = children
    .iter()
    .map(|child| (child.id(), child.clone()))
    .collect::<HashMap<_, _>>();
  let focus_order = container
    .borrow_child_focus_order()
    .iter()
    .copied()
    .collect::<Vec<_>>();

  for child_id in focus_order {
    if let Some(child) = children_by_id.get(&child_id) {
      if child.as_window_container().is_ok() {
        window_ids.push(child_id);
      } else {
        collect_focus_order(child, window_ids);
      }
    }
  }
}

fn compute_workspace_rects(
  workspace: &Workspace,
) -> anyhow::Result<HashMap<uuid::Uuid, Rect>> {
  fn visit(
    parent: &Container,
    parent_rect: Rect,
    rects: &mut HashMap<uuid::Uuid, Rect>,
  ) -> anyhow::Result<()> {
    let Ok(direction_container) = parent.as_direction_container() else {
      return Ok(());
    };
    let children = parent.tiling_children().collect::<Vec<_>>();
    let Some(first_child) = children.first() else {
      return Ok(());
    };
    let (horizontal_gap, vertical_gap) = first_child.inner_gaps()?;
    let direction = direction_container.tiling_direction();
    let gap = match direction {
      TilingDirection::Horizontal => horizontal_gap,
      TilingDirection::Vertical => vertical_gap,
    };

    #[allow(clippy::cast_precision_loss)]
    let gap_count = children.len().saturating_sub(1) as i32;
    let available_width = parent_rect.width() - gap * gap_count;
    let available_height = parent_rect.height() - gap * gap_count;
    let mut x = parent_rect.x();
    let mut y = parent_rect.y();

    for child in children {
      #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_possible_wrap
      )]
      let (width, height) = match direction {
        TilingDirection::Horizontal => (
          (available_width as f32 * child.tiling_size()).round() as i32,
          parent_rect.height(),
        ),
        TilingDirection::Vertical => (
          parent_rect.width(),
          (available_height as f32 * child.tiling_size()) as i32,
        ),
      };

      let rect = Rect::from_xy(x, y, width, height);
      if let Some(window) = child.as_tiling_window() {
        rects.insert(window.id(), rect);
      } else if child.as_split().is_some() {
        visit(&child.clone().into(), rect, rects)?;
      }

      match direction {
        TilingDirection::Horizontal => x += width + gap,
        TilingDirection::Vertical => y += height + gap,
      }
    }

    Ok(())
  }

  let mut rects = HashMap::new();
  visit(&workspace.clone().into(), workspace.to_rect()?, &mut rects)?;
  Ok(rects)
}

fn collect_tiling_windows(workspace: &Workspace) -> Vec<TilingWindow> {
  fn visit(container: &Container, windows: &mut Vec<TilingWindow>) {
    for child in container.children() {
      if let Some(window) = child.as_tiling_window() {
        windows.push(window.clone());
      } else if child.as_split().is_some() {
        visit(&child, windows);
      }
    }
  }

  let mut windows = Vec::new();
  visit(&workspace.clone().into(), &mut windows);
  windows
}

fn build_layout_tree(
  name: &str,
  windows: &[TilingWindow],
  config: &UserConfig,
) -> anyhow::Result<LayoutNode> {
  if let Some(layout) = config.value.layout.get(name) {
    return build_custom_layout(layout, windows);
  }

  let mut nodes = windows
    .iter()
    .cloned()
    .map(LayoutNode::Window)
    .collect::<Vec<_>>();

  match name {
    "columns" => Ok(equal_split(TilingDirection::Horizontal, nodes)),
    "rows" => Ok(equal_split(TilingDirection::Vertical, nodes)),
    "bsp" | "dwindle" => Ok(build_spiral(&mut nodes, 0.5)),
    "spiral" => Ok(build_spiral(&mut nodes, 0.618_034)),
    "fibonacci" => Ok(build_fibonacci(&nodes)),
    "master" => Ok(build_master(&nodes, false)),
    "right_main" => Ok(build_right_main(&nodes)),
    "centered_master" => Ok(build_centered_master(&nodes)),
    "bottom_stack" => Ok(build_bottom_stack(&nodes)),
    "grid" => Ok(build_grid(&nodes)),
    _ => bail!("Unknown auto layout '{name}'."),
  }
}

fn layout_root_direction(
  name: &str,
  config: &UserConfig,
  root: &LayoutNode,
) -> TilingDirection {
  if let Some(custom) = config.value.layout.get(name) {
    if let Some(direction) = &custom.direction {
      return direction.clone();
    }
  }

  match root {
    LayoutNode::Split { direction, .. } => direction.clone(),
    LayoutNode::Window(_) => match name {
      "rows" | "bottom_stack" | "grid" => TilingDirection::Vertical,
      _ => TilingDirection::Horizontal,
    },
  }
}

fn equal_split(
  direction: TilingDirection,
  nodes: Vec<LayoutNode>,
) -> LayoutNode {
  let child_count = nodes.len();
  if child_count == 1 {
    return nodes.into_iter().next().unwrap_or_else(|| {
      LayoutNode::Split {
        direction,
        children: Vec::new(),
      }
    });
  }

  #[allow(clippy::cast_precision_loss)]
  let size = 1.0 / child_count as f32;
  LayoutNode::Split {
    direction,
    children: nodes.into_iter().map(|node| (size, node)).collect(),
  }
}

fn build_spiral(nodes: &mut [LayoutNode], first_size: f32) -> LayoutNode {
  let Some(last) = nodes.last().cloned() else {
    return LayoutNode::Split {
      direction: TilingDirection::Horizontal,
      children: Vec::new(),
    };
  };

  let mut tree = last;
  for index in (0..nodes.len().saturating_sub(1)).rev() {
    let direction = if index % 2 == 0 {
      TilingDirection::Horizontal
    } else {
      TilingDirection::Vertical
    };
    tree = LayoutNode::Split {
      direction,
      children: vec![
        (first_size, nodes[index].clone()),
        (1.0 - first_size, tree),
      ],
    };
  }
  tree
}

fn build_fibonacci(nodes: &[LayoutNode]) -> LayoutNode {
  let Some(last) = nodes.last().cloned() else {
    return LayoutNode::Split {
      direction: TilingDirection::Horizontal,
      children: Vec::new(),
    };
  };

  let mut tree = last;
  for index in (0..nodes.len().saturating_sub(1)).rev() {
    let direction = if index % 2 == 0 {
      TilingDirection::Horizontal
    } else {
      TilingDirection::Vertical
    };
    let first_size = if index % 2 == 0 { 0.618_034 } else { 0.381_966 };
    tree = LayoutNode::Split {
      direction,
      children: vec![
        (first_size, nodes[index].clone()),
        (1.0 - first_size, tree),
      ],
    };
  }
  tree
}

fn build_master(nodes: &[LayoutNode], reverse: bool) -> LayoutNode {
  if nodes.len() <= 1 {
    return nodes.first().cloned().unwrap_or_else(|| LayoutNode::Split {
      direction: TilingDirection::Horizontal,
      children: Vec::new(),
    });
  }

  let stack = equal_split(
    TilingDirection::Vertical,
    nodes.iter().skip(1).cloned().collect(),
  );
  let (main, stack) = if reverse {
    (stack, nodes[0].clone())
  } else {
    (nodes[0].clone(), stack)
  };

  LayoutNode::Split {
    direction: TilingDirection::Horizontal,
    children: vec![(0.6, main), (0.4, stack)],
  }
}

fn build_right_main(nodes: &[LayoutNode]) -> LayoutNode {
  if nodes.len() <= 1 {
    return nodes.first().cloned().unwrap_or_else(|| LayoutNode::Split {
      direction: TilingDirection::Horizontal,
      children: Vec::new(),
    });
  }

  LayoutNode::Split {
    direction: TilingDirection::Horizontal,
    children: vec![
      (
        0.4,
        equal_split(
          TilingDirection::Vertical,
          nodes.iter().skip(1).cloned().collect(),
        ),
      ),
      (0.6, nodes[0].clone()),
    ],
  }
}

fn build_centered_master(nodes: &[LayoutNode]) -> LayoutNode {
  if nodes.len() <= 1 {
    return nodes.first().cloned().unwrap_or_else(|| LayoutNode::Split {
      direction: TilingDirection::Horizontal,
      children: Vec::new(),
    });
  }

  let mut left = Vec::new();
  let mut right = Vec::new();
  for (index, node) in nodes.iter().skip(1).enumerate() {
    if index % 2 == 0 {
      left.push(node.clone());
    } else {
      right.push(node.clone());
    }
  }

  let has_left = !left.is_empty();
  let has_right = !right.is_empty();
  let mut children = Vec::new();
  if has_left {
    children.push((
      if right.is_empty() { 0.4 } else { 0.2 },
      equal_split(TilingDirection::Vertical, left),
    ));
  }
  children.push((0.6, nodes[0].clone()));
  if has_right {
    children.push((
      if !has_left { 0.4 } else { 0.2 },
      equal_split(TilingDirection::Vertical, right),
    ));
  }

  let total = children.iter().map(|(size, _)| *size).sum::<f32>();
  for (size, _) in &mut children {
    *size /= total;
  }

  LayoutNode::Split {
    direction: TilingDirection::Horizontal,
    children,
  }
}

fn build_bottom_stack(nodes: &[LayoutNode]) -> LayoutNode {
  if nodes.len() <= 1 {
    return nodes.first().cloned().unwrap_or_else(|| LayoutNode::Split {
      direction: TilingDirection::Vertical,
      children: Vec::new(),
    });
  }

  LayoutNode::Split {
    direction: TilingDirection::Vertical,
    children: vec![
      (0.6, nodes[0].clone()),
      (
        0.4,
        equal_split(
          TilingDirection::Horizontal,
          nodes.iter().skip(1).cloned().collect(),
        ),
      ),
    ],
  }
}

fn build_grid(nodes: &[LayoutNode]) -> LayoutNode {
  if nodes.len() <= 1 {
    return nodes.first().cloned().unwrap_or_else(|| LayoutNode::Split {
      direction: TilingDirection::Vertical,
      children: Vec::new(),
    });
  }

  let columns = (nodes.len() as f64).sqrt().ceil() as usize;
  let rows = nodes.len().div_ceil(columns);
  #[allow(clippy::cast_precision_loss)]
  let row_size = 1.0 / rows as f32;

  let row_nodes = nodes
    .chunks(columns)
    .map(|row| {
      #[allow(clippy::cast_precision_loss)]
      let col_size = 1.0 / row.len() as f32;
      (
        row_size,
        LayoutNode::Split {
          direction: TilingDirection::Horizontal,
          children: row
            .iter()
            .cloned()
            .map(|node| (col_size, node))
            .collect(),
        },
      )
    })
    .collect();

  LayoutNode::Split {
    direction: TilingDirection::Vertical,
    children: row_nodes,
  }
}

fn build_custom_layout(
  layout: &LayoutNodeConfig,
  windows: &[TilingWindow],
) -> anyhow::Result<LayoutNode> {
  let mut next_window = 0;
  let node = materialize_custom(layout, windows, &mut next_window)?
    .context("Custom layout has no available window slots.")?;

  let direction = layout
    .direction
    .as_ref()
    .map_or(TilingDirection::Horizontal, TilingDirection::inverse);
  let extras = windows
    .iter()
    .skip(next_window)
    .cloned()
    .map(LayoutNode::Window)
    .collect::<Vec<_>>();
  if extras.is_empty() {
    return Ok(node);
  }

  Ok(replace_last_leaf(node, &extras, direction))
}

fn replace_last_leaf(
  tree: LayoutNode,
  extras: &[LayoutNode],
  first_direction: TilingDirection,
) -> LayoutNode {
  match tree {
    leaf @ LayoutNode::Window(_) => {
      let mut tree = leaf;
      let mut direction = first_direction;
      for extra in extras {
        tree = LayoutNode::Split {
          direction: direction.clone(),
          children: vec![(0.5, tree), (0.5, extra.clone())],
        };
        direction = direction.inverse();
      }
      tree
    }
    LayoutNode::Split {
      direction,
      mut children,
    } => {
      if let Some((last_size, last_child)) = children.pop() {
        children.push((
          last_size,
          replace_last_leaf(last_child, extras, first_direction),
        ));
      }
      LayoutNode::Split {
        direction,
        children,
      }
    }
  }
}

fn materialize_custom(
  config_node: &LayoutNodeConfig,
  windows: &[TilingWindow],
  next_window: &mut usize,
) -> anyhow::Result<Option<LayoutNode>> {
  if config_node.children.is_empty() {
    let Some(window) = windows.get(*next_window) else {
      return Ok(None);
    };
    *next_window += 1;
    return Ok(Some(LayoutNode::Window(window.clone())));
  }

  let direction = config_node
    .direction
    .clone()
    .context("Custom split node has no direction.")?;
  let mut children = Vec::new();
  for child_config in &config_node.children {
    if let Some(child) =
      materialize_custom(child_config, windows, next_window)?
    {
      children.push((
        child_config.size.as_ref().map_or(0.0, |size| size.amount),
        child,
      ));
    }
  }

  match children.len() {
    0 => Ok(None),
    1 => Ok(children.pop().map(|(_, child)| child)),
    _ => {
      let total = children.iter().map(|(size, _)| *size).sum::<f32>();
      for (size, _) in &mut children {
        *size /= total;
      }
      Ok(Some(LayoutNode::Split {
        direction,
        children,
      }))
    }
  }
}

fn append_root_children(
  root: LayoutNode,
  workspace: &Workspace,
  focus_ranks: &HashMap<uuid::Uuid, usize>,
  gaps: &wm_common::GapsConfig,
) -> anyhow::Result<Vec<(Container, usize)>> {
  match root {
    LayoutNode::Split { children, .. } => children
      .into_iter()
      .map(|(size, node)| {
        build_container(
          node,
          size,
          workspace.clone().into(),
          focus_ranks,
          gaps,
        )
      })
      .collect(),
    node => Ok(vec![build_container(
      node,
      1.0,
      workspace.clone().into(),
      focus_ranks,
      gaps,
    )?]),
  }
}

fn build_container(
  node: LayoutNode,
  size: f32,
  parent: Container,
  focus_ranks: &HashMap<uuid::Uuid, usize>,
  gaps: &wm_common::GapsConfig,
) -> anyhow::Result<(Container, usize)> {
  match node {
    LayoutNode::Window(window) => {
      *window.borrow_parent_mut() = Some(parent);
      window.set_tiling_size(size);
      let id = window.id();
      Ok((
        window.into(),
        focus_ranks.get(&id).copied().unwrap_or(usize::MAX),
      ))
    }
    LayoutNode::Split {
      direction,
      children,
    } => {
      let split = SplitContainer::new(direction, gaps.clone());
      split.set_tiling_size(size);
      *split.borrow_parent_mut() = Some(parent);

      let mut built_children = Vec::with_capacity(children.len());
      for (child_size, child) in children {
        let (container, child_rank) = build_container(
          child,
          child_size,
          split.clone().into(),
          focus_ranks,
          gaps,
        )?;
        built_children.push((container, child_rank));
      }

      let mut focus_order = built_children
        .iter()
        .map(|(child, rank)| (*rank, child.id()))
        .collect::<Vec<_>>();
      focus_order.sort_by_key(|(rank, _)| *rank);

      let parent_rank = built_children
        .iter()
        .map(|(_, rank)| *rank)
        .min()
        .unwrap_or(usize::MAX);
      *split.borrow_children_mut() =
        built_children.into_iter().map(|(child, _)| child).collect();
      *split.borrow_child_focus_order_mut() =
        focus_order.into_iter().map(|(_, id)| id).collect();

      Ok((split.into(), parent_rank))
    }
  }
}

fn child_focus_rank(
  container: &Container,
  ranks: &HashMap<uuid::Uuid, usize>,
) -> usize {
  container
    .self_and_descendants()
    .filter_map(|descendant| ranks.get(&descendant.id()).copied())
    .min()
    .unwrap_or(usize::MAX)
}

/// Queues an automatic reflow after tiled-window topology changes.
pub fn queue_auto_reflow(workspace: Workspace, state: &mut WmState) {
  if workspace.auto_layout_enabled() {
    state.pending_sync.queue_workspace_to_relayout(workspace);
  }
}

/// Toggles live automatic layout for the workspace containing `subject`.
pub fn toggle_auto_layout(
  subject: &Container,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let workspace = subject.workspace().context("No workspace.")?;
  let enabled = !workspace.auto_layout_enabled();
  let name = workspace.auto_layout_name();
  if enabled && !config.value.has_layout(&name) {
    bail!("Unknown auto layout '{name}'.");
  }
  workspace.set_auto_layout_state(enabled, name.clone());
  if enabled {
    apply_layout(&workspace, &name, state, config)?;
  }
  Ok(())
}

/// Selects the next valid configured layout, preserving the current
/// live-auto setting.
pub fn cycle_auto_layout(
  subject: &Container,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let workspace = subject.workspace().context("No workspace.")?;
  let mut seen_layouts = HashSet::new();
  let cycle = config
    .value
    .auto_layout
    .cycle
    .iter()
    .filter_map(|name| {
      if !config.value.has_layout(name) {
        return None;
      }

      let canonical_name = if name == "dwindle" {
        "bsp"
      } else {
        name.as_str()
      };
      seen_layouts
        .insert(canonical_name)
        .then_some(canonical_name)
    })
    .collect::<Vec<_>>();
  if cycle.is_empty() {
    bail!("The auto layout cycle is empty.");
  }

  let current = workspace.auto_layout_name();
  let current = if current == "dwindle" {
    "bsp"
  } else {
    &current
  };
  let current_index = cycle.iter().position(|name| *name == current);
  let next_index =
    current_index.map_or(0, |index| (index + 1) % cycle.len());
  let next = cycle[next_index];
  select_auto_layout(subject, next, state, config)
}

/// Selects an exact layout without enabling live reflow.
///
/// If live auto layout is already enabled, the workspace is immediately
/// arranged using the selected layout.
pub fn select_auto_layout(
  subject: &Container,
  name: &str,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let workspace = subject.workspace().context("No workspace.")?;
  if !config.value.has_layout(name) {
    bail!("Unknown auto layout '{name}'.");
  }

  let enabled = workspace.auto_layout_enabled();
  let name = name.to_string();
  workspace.set_auto_layout_state(enabled, name.clone());
  if enabled {
    apply_layout(&workspace, &name, state, config)?;
  }
  Ok(())
}

/// Applies a named layout once without enabling live reflow.
pub fn apply_layout_once(
  subject: &Container,
  name: &str,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let workspace = subject.workspace().context("No workspace.")?;
  if !config.value.has_layout(name) {
    bail!("Unknown auto layout '{name}'.");
  }
  workspace.set_auto_layout_state(false, name.to_string());
  apply_layout(&workspace, name, state, config)
}

/// Reapplies config defaults for the workspace containing `subject`.
pub fn reapply_layout_config(
  subject: &Container,
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  let workspace = subject.workspace().context("No workspace.")?;
  let workspace_name = workspace.config().name;
  let (enabled, layout) =
    config.value.auto_layout_for_workspace(&workspace_name);
  workspace.initialize_layout_state(
    enabled,
    layout.clone(),
    config.value.smart_direction_for_workspace(&workspace_name),
  );
  if enabled {
    apply_layout(&workspace, &layout, state, config)?;
  }
  Ok(())
}

/// Disables runtime automation before a manual tiling edit.
pub fn disable_auto_for_manual_edit(subject: &Container) {
  if let Some(workspace) = subject.workspace() {
    if workspace.auto_layout_enabled() {
      workspace.set_auto_layout_state(false, workspace.auto_layout_name());
    }
    if workspace.smart_direction_enabled() {
      workspace.set_smart_direction_state(false);
    }
  }
}

/// Disables automation silently if the selected layout was removed on
/// reload.
pub fn reconcile_auto_layouts(
  state: &mut WmState,
  config: &UserConfig,
) -> anyhow::Result<()> {
  for workspace in state.workspaces() {
    let workspace_name = workspace.config().name;
    if !workspace.has_runtime_direction_override() {
      workspace.set_direction_config_state(
        config.value.smart_direction_for_workspace(&workspace_name),
      );
    }

    if workspace.has_runtime_layout_override() {
      if !config.value.has_layout(&workspace.auto_layout_name()) {
        workspace.set_auto_layout_state(
          false,
          config.value.auto_layout_for_workspace(&workspace_name).1,
        );
      } else if workspace.auto_layout_enabled() {
        state.pending_sync.queue_workspace_to_relayout(workspace);
      }
      continue;
    }

    let (enabled, name) =
      config.value.auto_layout_for_workspace(&workspace_name);
    workspace.set_layout_config_state(enabled, name);
    if enabled {
      state.pending_sync.queue_workspace_to_relayout(workspace);
    }
  }
  Ok(())
}
