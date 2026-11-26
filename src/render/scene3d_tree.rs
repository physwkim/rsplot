//! The scene's item tree — the port of silx `plot3d.items.core`'s item model
//! (`Item3D`, `DataItem3D`, `GroupItem`): a tree of nodes, each with a label,
//! visibility, a transform stack and a bounding-box toggle, whose leaves are
//! data items and whose inner nodes are groups sharing one transform.
//!
//! silx applies the transforms in the scene graph at render time; this port
//! bakes them into [`Scene3dGeometry`] on traversal ([`SceneTree::visit_geometry`]),
//! so drawing and CPU picking read the same transformed positions.
//!
//! The tree owns its items; mutation goes through [`SceneTree`] methods that
//! bump [`SceneTree::revision`], which the owning widget compares to know the
//! geometry must be rebuilt and re-uploaded.

use std::any::Any;
use std::collections::HashMap;
use std::fmt::Debug;

use egui::Color32;

use crate::core::scene3d::mat4::Vec3;
use crate::core::scene3d::transform::Item3DTransform;
use crate::render::gpu_scene3d::Scene3dGeometry;

/// Identifies a node of a [`SceneTree`]; never reused within a tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(u64);

/// A data item that can be a leaf of the scene tree (silx `DataItem3D`).
pub trait SceneItem: Any + Debug {
    /// Append the item's geometry, already through its own transform stack.
    fn append_to(&self, geometry: &mut Scene3dGeometry);
    /// Data bounds in the item's own frame, before its transform stack;
    /// `None` when empty.
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)>;
    /// The item's transform stack.
    fn transform(&self) -> &Item3DTransform;
    /// Mutable access to the item's transform stack.
    fn transform_mut(&mut self) -> &mut Item3DTransform;
    /// The silx class name, the base of the default label.
    fn type_name(&self) -> &'static str;
    /// Upcast for [`SceneTree::item`].
    fn as_any(&self) -> &dyn Any;
    /// Upcast for [`SceneTree::item_mut`].
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// How the selected item is shown (silx `HighlightMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HighlightMode {
    /// Draw nothing for the selection.
    None,
    /// Draw the selected item's bounding box in the highlight colour.
    #[default]
    BoundingBox,
}

/// The current item of a [`SceneTree`] and how it is highlighted (silx
/// `SceneSelection`). The highlight is derived while drawing — the selected
/// item's box is shown in the highlight colour and reverts when unselected —
/// so no item state needs restoring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneSelection {
    current: Option<ItemId>,
    highlight_mode: HighlightMode,
}

impl SceneSelection {
    /// The current item, if any (silx `getCurrentItem`).
    pub fn current(&self) -> Option<ItemId> {
        self.current
    }

    /// The highlight mode (silx `getHighlightMode`).
    pub fn highlight_mode(&self) -> HighlightMode {
        self.highlight_mode
    }
}

/// silx default foreground (bounding boxes and chrome): white.
pub const DEFAULT_FOREGROUND: Color32 = Color32::WHITE;

/// silx `SceneWidget._highlightColor = (0.7, 0.7, 0.0, 1.0)`.
pub const DEFAULT_HIGHLIGHT_COLOR: Color32 = Color32::from_rgb(179, 179, 0);

/// What a node holds.
#[derive(Debug)]
enum NodeContent {
    Item(Box<dyn SceneItem>),
    /// Children sharing one transform (silx `GroupItem`).
    Group {
        children: Vec<ItemId>,
        transform: Item3DTransform,
    },
}

#[derive(Debug)]
struct Node {
    parent: Option<ItemId>,
    label: String,
    visible: bool,
    bbox_visible: bool,
    content: NodeContent,
}

/// A tree of scene items rooted in an always-present group.
#[derive(Debug)]
pub struct SceneTree {
    nodes: HashMap<ItemId, Node>,
    root: ItemId,
    next_id: u64,
    label_counts: HashMap<&'static str, u32>,
    revision: u64,
    selection: SceneSelection,
    /// Colour of item bounding boxes (silx `getForegroundColor`).
    foreground: Color32,
    /// Colour of the selected item's box (silx `getHighlightColor`).
    highlight: Color32,
}

impl Default for SceneTree {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneTree {
    /// An empty tree: a root group with no children.
    pub fn new() -> Self {
        let root = ItemId(0);
        let mut nodes = HashMap::new();
        nodes.insert(
            root,
            Node {
                parent: None,
                label: "GroupWithAxesItem".to_owned(),
                visible: true,
                bbox_visible: false,
                content: NodeContent::Group {
                    children: Vec::new(),
                    transform: Item3DTransform::default(),
                },
            },
        );
        SceneTree {
            nodes,
            root,
            next_id: 1,
            label_counts: HashMap::new(),
            revision: 0,
            selection: SceneSelection::default(),
            foreground: DEFAULT_FOREGROUND,
            highlight: DEFAULT_HIGHLIGHT_COLOR,
        }
    }

    /// The root group.
    pub fn root(&self) -> ItemId {
        self.root
    }

    /// Bumped by every change that can alter what is drawn.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn touch(&mut self) {
        self.revision += 1;
    }

    /// silx default label: the class name, suffixed with a per-class index
    /// from the second instance on (`Item3D.__init__`).
    fn default_label(&mut self, name: &'static str) -> String {
        let n = self.label_counts.entry(name).or_insert(0);
        let label = if *n == 0 {
            name.to_owned()
        } else {
            format!("{name} {n}")
        };
        *n += 1;
        label
    }

    fn insert(
        &mut self,
        parent: ItemId,
        index: Option<usize>,
        label: String,
        content: NodeContent,
    ) -> Option<ItemId> {
        let NodeContent::Group { .. } = self.nodes.get(&parent)?.content else {
            return None;
        };
        let id = ItemId(self.next_id);
        self.next_id += 1;
        self.nodes.insert(
            id,
            Node {
                parent: Some(parent),
                label,
                visible: true,
                bbox_visible: false,
                content,
            },
        );
        if let Some(Node {
            content: NodeContent::Group { children, .. },
            ..
        }) = self.nodes.get_mut(&parent)
        {
            match index {
                Some(i) if i <= children.len() => children.insert(i, id),
                _ => children.push(id),
            }
        }
        self.touch();
        Some(id)
    }

    /// Add `item` as the last child of group `parent` (silx `addItem`);
    /// `None` when `parent` is not a group of this tree.
    pub fn add(&mut self, parent: ItemId, item: impl SceneItem) -> Option<ItemId> {
        let label = self.default_label(item.type_name());
        self.insert(parent, None, label, NodeContent::Item(Box::new(item)))
    }

    /// Add `item` to the root group.
    pub fn add_to_root(&mut self, item: impl SceneItem) -> ItemId {
        self.add(self.root, item).expect("the root is a group")
    }

    /// Add `item` to group `parent` at `index` (silx `addItem(item, index)`).
    pub fn insert_at(
        &mut self,
        parent: ItemId,
        index: usize,
        item: impl SceneItem,
    ) -> Option<ItemId> {
        let label = self.default_label(item.type_name());
        self.insert(
            parent,
            Some(index),
            label,
            NodeContent::Item(Box::new(item)),
        )
    }

    /// Add an empty group under `parent` (silx `GroupItem`).
    pub fn add_group(&mut self, parent: ItemId) -> Option<ItemId> {
        let label = self.default_label("GroupItem");
        self.insert(
            parent,
            None,
            label,
            NodeContent::Group {
                children: Vec::new(),
                transform: Item3DTransform::default(),
            },
        )
    }

    /// Remove `id` and its subtree (silx `removeItem`). The root cannot be
    /// removed. Returns whether a node was removed.
    pub fn remove(&mut self, id: ItemId) -> bool {
        if id == self.root || !self.nodes.contains_key(&id) {
            return false;
        }
        let parent = self.nodes[&id].parent;
        if let Some(Node {
            content: NodeContent::Group { children, .. },
            ..
        }) = parent.and_then(|p| self.nodes.get_mut(&p))
        {
            children.retain(|&c| c != id);
        }
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if self.selection.current == Some(n) {
                self.selection.current = None;
            }
            if let Some(node) = self.nodes.remove(&n)
                && let NodeContent::Group { children, .. } = node.content
            {
                stack.extend(children);
            }
        }
        self.touch();
        true
    }

    /// Remove every child of group `id` (silx `clearItems`).
    pub fn clear(&mut self, id: ItemId) {
        for child in self.children(id) {
            self.remove(child);
        }
    }

    /// The selection (silx `SceneWidget.selection`).
    pub fn selection(&self) -> &SceneSelection {
        &self.selection
    }

    /// Make `item` the current item, or clear the selection with `None`
    /// (silx `setCurrentItem`). Returns `false` and changes nothing when
    /// `item` is not in this tree.
    pub fn set_current_item(&mut self, item: Option<ItemId>) -> bool {
        if item.is_some_and(|i| !self.contains(i)) {
            return false;
        }
        if self.selection.current != item {
            self.selection.current = item;
            self.touch();
        }
        true
    }

    /// Set how the current item is highlighted (silx `setHighlightMode`).
    pub fn set_highlight_mode(&mut self, mode: HighlightMode) {
        if self.selection.highlight_mode != mode {
            self.selection.highlight_mode = mode;
            self.touch();
        }
    }

    /// Colour of item bounding boxes (silx `getForegroundColor`).
    pub fn foreground_color(&self) -> Color32 {
        self.foreground
    }

    /// Set the colour of item bounding boxes (silx `setForegroundColor`).
    pub fn set_foreground_color(&mut self, color: Color32) {
        if self.foreground != color {
            self.foreground = color;
            self.touch();
        }
    }

    /// Colour of the selected item's box (silx `getHighlightColor`).
    pub fn highlight_color(&self) -> Color32 {
        self.highlight
    }

    /// Set the colour of the selected item's box (silx `setHighlightColor`).
    pub fn set_highlight_color(&mut self, color: Color32) {
        if self.highlight != color {
            self.highlight = color;
            self.touch();
        }
    }

    /// Whether `id`'s bounding box is drawn: its own toggle, or the selection
    /// highlight when it is the current item.
    pub fn is_bbox_drawn(&self, id: ItemId) -> bool {
        self.is_bbox_visible(id)
            || (self.selection.highlight_mode == HighlightMode::BoundingBox
                && self.selection.current == Some(id))
    }

    /// Whether `id` is in the tree.
    pub fn contains(&self, id: ItemId) -> bool {
        self.nodes.contains_key(&id)
    }

    /// The parent of `id`; `None` for the root and unknown ids.
    pub fn parent(&self, id: ItemId) -> Option<ItemId> {
        self.nodes.get(&id)?.parent
    }

    /// The children of group `id` in drawing order (empty for items).
    pub fn children(&self, id: ItemId) -> Vec<ItemId> {
        match self.nodes.get(&id).map(|n| &n.content) {
            Some(NodeContent::Group { children, .. }) => children.clone(),
            _ => Vec::new(),
        }
    }

    /// Whether `id` is a group.
    pub fn is_group(&self, id: ItemId) -> bool {
        matches!(
            self.nodes.get(&id).map(|n| &n.content),
            Some(NodeContent::Group { .. })
        )
    }

    /// Every node below `id` (and `id` itself when `included`), top-down,
    /// left to right (silx `BaseNodeItem.visit`).
    pub fn visit(&self, id: ItemId, included: bool) -> Vec<ItemId> {
        let mut out = Vec::new();
        if included && self.contains(id) {
            out.push(id);
        }
        for child in self.children(id) {
            out.extend(self.visit(child, true));
        }
        out
    }

    /// The label (silx `getLabel`).
    pub fn label(&self, id: ItemId) -> Option<&str> {
        self.nodes.get(&id).map(|n| n.label.as_str())
    }

    /// Set the label (silx `setLabel`).
    pub fn set_label(&mut self, id: ItemId, label: &str) {
        if let Some(n) = self.nodes.get_mut(&id)
            && n.label != label
        {
            n.label = label.to_owned();
            self.touch();
        }
    }

    /// Whether the node is visible itself (silx `isVisible`); a node under a
    /// hidden group is not drawn either, see [`Self::is_drawn`].
    pub fn is_visible(&self, id: ItemId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.visible)
    }

    /// Show or hide the node (silx `setVisible`).
    pub fn set_visible(&mut self, id: ItemId, visible: bool) {
        if let Some(n) = self.nodes.get_mut(&id)
            && n.visible != visible
        {
            n.visible = visible;
            self.touch();
        }
    }

    /// Whether the node and all its ancestors are visible.
    pub fn is_drawn(&self, id: ItemId) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some(n) = self.nodes.get(&c) else {
                return false;
            };
            if !n.visible {
                return false;
            }
            cur = n.parent;
        }
        true
    }

    /// Whether the node's bounding box is shown (silx `isBoundingBoxVisible`).
    pub fn is_bbox_visible(&self, id: ItemId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.bbox_visible)
    }

    /// Show or hide the node's bounding box (silx `setBoundingBoxVisible`).
    pub fn set_bbox_visible(&mut self, id: ItemId, visible: bool) {
        if let Some(n) = self.nodes.get_mut(&id)
            && n.bbox_visible != visible
        {
            n.bbox_visible = visible;
            self.touch();
        }
    }

    /// The item at `id` downcast to `T`.
    pub fn item<T: SceneItem>(&self, id: ItemId) -> Option<&T> {
        match &self.nodes.get(&id)?.content {
            NodeContent::Item(item) => item.as_any().downcast_ref(),
            NodeContent::Group { .. } => None,
        }
    }

    /// Mutable access to the item at `id` as `T`. Counts as a change: the
    /// widget re-uploads on the next frame.
    pub fn item_mut<T: SceneItem>(&mut self, id: ItemId) -> Option<&mut T> {
        self.revision += 1;
        match &mut self.nodes.get_mut(&id)?.content {
            NodeContent::Item(item) => item.as_any_mut().downcast_mut(),
            NodeContent::Group { .. } => None,
        }
    }

    /// The transform stack of the node (item or group).
    pub fn transform(&self, id: ItemId) -> Option<&Item3DTransform> {
        match &self.nodes.get(&id)?.content {
            NodeContent::Item(item) => Some(item.transform()),
            NodeContent::Group { transform, .. } => Some(transform),
        }
    }

    /// Mutable access to the node's transform stack. Counts as a change.
    pub fn transform_mut(&mut self, id: ItemId) -> Option<&mut Item3DTransform> {
        self.revision += 1;
        match &mut self.nodes.get_mut(&id)?.content {
            NodeContent::Item(item) => Some(item.transform_mut()),
            NodeContent::Group { transform, .. } => Some(transform),
        }
    }

    /// Bounds of the node through its own transform (and, for a group, those
    /// of its visible children); `None` when it holds nothing.
    pub fn bounds(&self, id: ItemId) -> Option<(Vec3, Vec3)> {
        let node = self.nodes.get(&id)?;
        match &node.content {
            NodeContent::Item(item) => item.transform().transform_bounds(item.raw_bounds()),
            NodeContent::Group { transform, .. } => {
                transform.transform_bounds(self.raw_group_bounds(id))
            }
        }
    }

    /// The node's bounds in its own frame, before its transform.
    fn raw_bounds_of(&self, id: ItemId) -> Option<(Vec3, Vec3)> {
        match &self.nodes.get(&id)?.content {
            NodeContent::Item(item) => item.raw_bounds(),
            NodeContent::Group { .. } => self.raw_group_bounds(id),
        }
    }

    /// The node's bounding-box edges, in the frame its transform maps out of.
    fn bbox_geometry(&self, id: ItemId) -> Option<Scene3dGeometry> {
        if !self.is_bbox_drawn(id) {
            return None;
        }
        let raw = self.raw_bounds_of(id)?;
        let color = if self.selection.current == Some(id)
            && self.selection.highlight_mode == HighlightMode::BoundingBox
        {
            self.highlight
        } else {
            self.foreground
        };
        let mut g = Scene3dGeometry::new();
        g.add_wire_box(raw, color);
        Some(g)
    }

    /// A group's bounds in its own (pre-transform) frame: the union of its
    /// visible children's bounds.
    fn raw_group_bounds(&self, id: ItemId) -> Option<(Vec3, Vec3)> {
        let mut acc: Option<(Vec3, Vec3)> = None;
        for child in self.children(id) {
            if !self.is_visible(child) {
                continue;
            }
            if let Some((lo, hi)) = self.bounds(child) {
                acc = Some(match acc {
                    None => (lo, hi),
                    Some((a, b)) => (
                        Vec3::new(a.x.min(lo.x), a.y.min(lo.y), a.z.min(lo.z)),
                        Vec3::new(b.x.max(hi.x), b.y.max(hi.y), b.z.max(hi.z)),
                    ),
                });
            }
        }
        acc
    }

    /// Geometry of every drawn leaf, in drawing order, each baked through its
    /// own and all its ancestors' transforms.
    pub fn visit_geometry(&self) -> Vec<(ItemId, Scene3dGeometry)> {
        self.leaf_geometry(self.root)
    }

    fn leaf_geometry(&self, id: ItemId) -> Vec<(ItemId, Scene3dGeometry)> {
        let Some(node) = self.nodes.get(&id) else {
            return Vec::new();
        };
        if !node.visible {
            return Vec::new();
        }
        match &node.content {
            NodeContent::Item(item) => {
                let mut g = Scene3dGeometry::new();
                item.append_to(&mut g);
                if let Some(mut bbox) = self.bbox_geometry(id) {
                    let t = item.transform();
                    if !t.is_identity() {
                        bbox.apply_transform(&t.composed_matrix(item.raw_bounds()));
                    }
                    g.extend_from(&bbox);
                }
                vec![(id, g)]
            }
            NodeContent::Group {
                children,
                transform,
            } => {
                let mut out: Vec<_> = children
                    .iter()
                    .flat_map(|&c| self.leaf_geometry(c))
                    .collect();
                if let Some(bbox) = self.bbox_geometry(id) {
                    out.push((id, bbox));
                }
                if !transform.is_identity() {
                    let m = transform.composed_matrix(self.raw_group_bounds(id));
                    for (_, g) in &mut out {
                        g.apply_transform(&m);
                    }
                }
                out
            }
        }
    }

    /// All drawn geometry concatenated in drawing order.
    pub fn geometry(&self) -> Scene3dGeometry {
        let mut all = Scene3dGeometry::new();
        for (_, g) in self.visit_geometry() {
            all.extend_from(&g);
        }
        all
    }

    /// Bounds of everything drawn.
    pub fn scene_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.raw_group_bounds(self.root)
    }
}
