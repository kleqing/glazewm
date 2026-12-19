use super::flatten_split_container;
use crate::{
  models::Container,
  traits::{CommonGetters, TilingDirectionGetters},
};

/// Flattens any redundant split containers at the top-level of the given
/// parent container.
///
/// For example:
/// ```ignore,compile_fail
/// H[1 H[V[2, 3]]] -> H[1, 2, 3]
/// H[1 H[2, 3]] -> H[1, 2, 3]
/// H[V[1]] -> V[1]
/// ```
pub fn flatten_child_split_containers(
  parent: &Container,
) -> anyhow::Result<()> {
  if let Ok(parent) = parent.as_direction_container() {
    loop {
      // Get children that are either tiling windows or split containers.
      let tiling_children = parent
        .children()
        .into_iter()
        .filter(|child| child.is_tiling_window() || child.is_split())
        .collect::<Vec<_>>();

      if tiling_children.len() == 1 {
        // A single child split is redundant, but its direction still
        // determines the effective direction of the parent.
        if let Some(split_child) = tiling_children[0]
          .as_split()
          .filter(|split_child| split_child.child_count() > 0)
        {
          let child_direction = split_child.tiling_direction();
          flatten_split_container(split_child.clone())?;
          parent.set_tiling_direction(child_direction);
          continue;
        }

        break;
      }

      let split_child_to_flatten = tiling_children
        .iter()
        .filter_map(|child| child.as_split())
        .find(|split_child| {
          // A one-child split adds no layout information, regardless of
          // whether its direction matches the parent.
          split_child.child_count() > 0
            && (split_child.child_count() == 1
              || split_child.tiling_direction()
                == parent.tiling_direction())
        })
        .cloned();

      if let Some(split_child) = split_child_to_flatten {
        flatten_split_container(split_child)?;
      } else {
        break;
      }
    }
  }

  Ok(())
}
