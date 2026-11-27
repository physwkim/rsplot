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

use crate::core::colormap::Colormap;
use crate::core::complex::ComplexMode;
use crate::core::scene3d::axes::labelled_axes_chrome;
use crate::core::scene3d::camera::Camera;
use crate::core::scene3d::mat4::{Mat4, Vec3};
use crate::core::scene3d::pick::{clip_segment_to_bounds, picking_segment_in};
use crate::core::scene3d::plane::{Plane, box_plane_intersect, segment_plane_intersect};
use crate::core::scene3d::transform::Item3DTransform;
use crate::render::gpu_scene3d::PointMarker;
use crate::render::gpu_scene3d::{PLANE_OUTLINE_WIDTH_PX, Scene3dGeometry};
use crate::render::scene3d_items::{
    ClipPlane, ColormapMesh3D, ComplexCutPlane, ComplexField3D, ComplexIsosurface, CutPlane,
    HeightMapData, ImageData3D, Isosurface, Scatter2D, Scatter3D,
};

/// Identifies a node of a [`SceneTree`]; never reused within a tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(u64);

/// A data item that can be a leaf of the scene tree (silx `DataItem3D`).
pub trait SceneItem: Any + Debug {
    /// Append the item's geometry, already through its own transform stack.
    fn append_to(&self, geometry: &mut Scene3dGeometry);
    /// Append the geometry of this item as a child of `parent`, in the
    /// parent's raw (pre-transform) frame: the tree bakes the parent's
    /// transform stack afterwards. Defaults to [`append_to`](Self::append_to)
    /// for a child that needs nothing from its parent.
    fn append_to_parent(&self, _parent: &dyn SceneItem, geometry: &mut Scene3dGeometry) {
        self.append_to(geometry);
    }
    /// Data bounds in the item's own frame, before its transform stack;
    /// `None` when empty.
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)>;
    /// The item's transform stack.
    fn transform(&self) -> &Item3DTransform;
    /// Mutable access to the item's transform stack.
    fn transform_mut(&mut self) -> &mut Item3DTransform;
    /// The silx class name, the base of the default label.
    fn type_name(&self) -> &'static str;
    /// Whether the item is a silx `DataItem3D`, the only kind that has a
    /// bounding-box and a transform row; a plain `Item3D` (iso-surface, cut
    /// plane, clip plane) is not.
    fn is_data_item(&self) -> bool {
        true
    }
    /// The item as a [`ClipPlane`] when it is one: the tree clips the siblings
    /// that follow it and picks it through the pick context.
    fn as_clip_plane(&self) -> Option<&ClipPlane> {
        None
    }
    /// Items the tree adds below this one when it is inserted, with their
    /// visibility (silx creates a `ScalarField3D`'s cut plane in `__init__`).
    fn default_children(&self) -> Vec<(Box<dyn SceneItem>, bool)> {
        Vec::new()
    }
    /// Position among its siblings when drawn, ascending (stable): silx sorts
    /// iso-surfaces by `-level` so the transparent ones blend in order.
    fn draw_order(&self) -> f32 {
        0.0
    }
    /// The parent's state changed (data, transform…): refresh what this child
    /// derives from it. The tree calls it before the next read of its geometry.
    fn parent_changed(&mut self, _parent: &dyn SceneItem) {}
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

/// A hit of [`SceneTree::pick_items`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TreeHit<R> {
    /// A data item's hit, as the caller's picker reported it.
    Geometry(R),
    /// The ray crossed a [`ClipPlane`] inside its group's bounds.
    ClipPlane { position: Vec3, ndc_depth: f32 },
}

/// A clip plane in the world frame: parts on the side `normal` points to
/// stay (silx discards `normal·(p − point) < 1e-4`).
#[derive(Clone, Copy, Debug)]
struct WorldPlane {
    point: Vec3,
    normal: Vec3,
}

impl WorldPlane {
    /// `plane` (defined in the frame `to_world` maps from) in the world frame;
    /// `None` when it defines no plane.
    fn new(plane: &Plane, to_world: &Mat4) -> Option<Self> {
        if !plane.is_plane() {
            return None;
        }
        to_world.inverse()?;
        Some(Self {
            point: to_world.transform_point(plane.point(), false),
            normal: to_world.transform_normal(plane.normal()),
        })
    }
}

/// silx `PickContext`: what a clip plane changes for the following siblings.
#[derive(Clone, Copy, Debug)]
struct PickContext {
    enabled: bool,
    z_range: (f32, f32),
}

/// Picks one leaf's world-baked geometry within an NDC depth range.
pub type LeafPicker<'a, R> = dyn FnMut(&Scene3dGeometry, (f32, f32)) -> Option<R> + 'a;

struct PickEnv<'a, R> {
    camera: &'a Camera,
    ndc: (f32, f32),
    pickable: &'a dyn Fn(ItemId) -> bool,
    pick_geometry: &'a mut LeafPicker<'a, R>,
    out: Vec<(ItemId, TreeHit<R>)>,
}

/// What a node holds.
#[derive(Debug)]
enum NodeContent {
    Item(Box<dyn SceneItem>),
    /// Children sharing one transform (silx `GroupItem`).
    Group {
        transform: Item3DTransform,
    },
}

#[derive(Debug)]
struct Node {
    parent: Option<ItemId>,
    label: String,
    visible: bool,
    bbox_visible: bool,
    /// Axis names of a group drawn with labelled axes (silx
    /// `GroupWithAxesItem`); `None` for a plain group or an item.
    axes: Option<[String; 3]>,
    /// Drawing order. A group's children share its transform; an item's
    /// children are items that read their data from it (silx `ScalarField3D`
    /// owning its `CutPlane` and `Isosurface`) and are drawn in its frame.
    children: Vec<ItemId>,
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
    /// Parents mutated since their children were last told
    /// ([`SceneItem::parent_changed`]).
    dirty_parents: Vec<ItemId>,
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

/// `item` with `src`'s lookup table, normalization, gamma and range copied in.
fn merged(item: &Colormap, src: &Colormap) -> Colormap {
    let mut out = item.clone();
    out.lut.clone_from(&src.lut);
    out.normalization = src.normalization;
    out.gamma = src.gamma;
    out.vmin = src.vmin;
    out.vmax = src.vmax;
    out.vmin_auto = src.vmin_auto;
    out.vmax_auto = src.vmax_auto;
    out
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
                label: "Data".to_owned(),
                visible: true,
                bbox_visible: false,
                axes: None,
                children: Vec::new(),
                content: NodeContent::Group {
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
            dirty_parents: Vec::new(),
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
        let parent_node = self.nodes.get(&parent)?;
        // An item holds children only one level deep: they are drawn in its
        // frame, which its own group's matrix already completes.
        if matches!(parent_node.content, NodeContent::Item(_))
            && (!matches!(content, NodeContent::Item(_))
                || self
                    .nodes
                    .get(&parent_node.parent?)
                    .is_none_or(|g| !matches!(g.content, NodeContent::Group { .. })))
        {
            return None;
        }
        let id = ItemId(self.next_id);
        self.next_id += 1;
        self.nodes.insert(
            id,
            Node {
                parent: Some(parent),
                label,
                visible: true,
                bbox_visible: false,
                axes: None,
                children: Vec::new(),
                content,
            },
        );
        if let Some(Node { children, .. }) = self.nodes.get_mut(&parent) {
            match index {
                Some(i) if i <= children.len() => children.insert(i, id),
                _ => children.push(id),
            }
        }
        self.touch();
        self.add_default_children(id);
        // A child added to an item reads its parent at once (silx
        // `_syncDataWithParent` on `addItem`).
        self.mark_dirty(parent);
        Some(id)
    }

    /// Give a new item node the children its type creates with it.
    fn add_default_children(&mut self, id: ItemId) {
        let Some(NodeContent::Item(item)) = self.nodes.get(&id).map(|n| &n.content) else {
            return;
        };
        let children = item.default_children();
        if children.is_empty() {
            return;
        }
        for (child, visible) in children {
            let label = self.default_label(child.type_name());
            if let Some(child_id) = self.insert(id, None, label, NodeContent::Item(child)) {
                self.set_visible(child_id, visible);
            }
        }
        self.mark_dirty(id);
    }

    /// Remember that `id`'s children must be told about a change of `id`.
    fn mark_dirty(&mut self, id: ItemId) {
        let has_children = self.nodes.get(&id).is_some_and(|n| !n.children.is_empty());
        if has_children && !self.dirty_parents.contains(&id) {
            self.dirty_parents.push(id);
        }
    }

    /// Tell the children of every parent changed since the last call (data,
    /// transform…) so they refresh what they derive from it — silx children
    /// re-sync on the parent's `sigItemChanged`. Called by the widget before it
    /// reads geometry, and by whoever needs the children current at once.
    pub fn sync_children(&mut self) {
        for parent in std::mem::take(&mut self.dirty_parents) {
            for child in self.children(parent) {
                let Some(node) = self.nodes.get_mut(&child) else {
                    continue;
                };
                // The child leaves the map while it reads its parent.
                let mut content = std::mem::replace(
                    &mut node.content,
                    NodeContent::Group {
                        transform: Item3DTransform::default(),
                    },
                );
                if let (NodeContent::Item(item), Some(NodeContent::Item(p))) =
                    (&mut content, self.nodes.get(&parent).map(|n| &n.content))
                {
                    item.parent_changed(p.as_ref());
                }
                if let Some(node) = self.nodes.get_mut(&child) {
                    node.content = content;
                }
            }
        }
    }

    /// A child item and its parent item, the child mutable: what an operation
    /// that reads the parent's data (a cut plane against its field) needs.
    pub fn child_with_parent_mut<C: SceneItem, P: SceneItem>(
        &mut self,
        child: ItemId,
    ) -> Option<(&mut C, &P)> {
        let parent = self.nodes.get(&child)?.parent?;
        self.revision += 1;
        let [c, p] = self.nodes.get_disjoint_mut([&child, &parent]);
        let (NodeContent::Item(c), NodeContent::Item(p)) = (&mut c?.content, &p?.content) else {
            return None;
        };
        Some((c.as_any_mut().downcast_mut()?, p.as_any().downcast_ref()?))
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
                transform: Item3DTransform::default(),
            },
        )
    }

    /// Add an empty group drawn with labelled axes around its content (silx
    /// `GroupWithAxesItem`).
    pub fn add_group_with_axes(&mut self, parent: ItemId) -> Option<ItemId> {
        let id = self.add_group(parent)?;
        self.nodes.get_mut(&id)?.axes = Some(Default::default());
        self.touch();
        Some(id)
    }

    /// The axis names of a group with axes (silx `getAxesLabels`); `None` for
    /// anything else.
    pub fn axes_labels(&self, id: ItemId) -> Option<&[String; 3]> {
        self.nodes.get(&id)?.axes.as_ref()
    }

    /// Set the axis names, `None` leaving one unchanged (silx
    /// `setAxesLabels`). Returns false when `id` is not a group with axes.
    pub fn set_axes_labels(&mut self, id: ItemId, labels: [Option<&str>; 3]) -> bool {
        let Some(axes) = self.nodes.get_mut(&id).and_then(|n| n.axes.as_mut()) else {
            return false;
        };
        for (slot, new) in axes.iter_mut().zip(labels) {
            if let Some(new) = new {
                *slot = new.to_owned();
            }
        }
        self.touch();
        true
    }

    /// The box, tick lines and their bounds of a group with axes, in the
    /// group's own frame, drawn in the foreground colour (silx
    /// `LabelledAxes`).
    fn axes_geometry(&self, id: ItemId) -> Option<Scene3dGeometry> {
        let names = self.nodes.get(&id)?.axes.as_ref()?.clone();
        let bounds = self.raw_group_bounds(id)?;
        let mut g = Scene3dGeometry::new();
        g.add_bounding_box_with_axes(bounds, self.foreground);
        let tick = Color32::from_rgba_unmultiplied(
            self.foreground.r(),
            self.foreground.g(),
            self.foreground.b(),
            (self.foreground.a() as f32 * 0.6).round() as u8,
        );
        let chrome = labelled_axes_chrome(bounds, [&names[0], &names[1], &names[2]]);
        for &(a, b) in &chrome.tick_segments {
            g.add_dashed_line(a.to_array(), b.to_array(), tick, 1.0, [5.0, 10.0], true);
        }
        g.add_axes_text(&chrome, self.foreground);
        Some(g)
    }

    /// Remove `id` and its subtree (silx `removeItem`). The root cannot be
    /// removed. Returns whether a node was removed.
    pub fn remove(&mut self, id: ItemId) -> bool {
        if id == self.root || !self.nodes.contains_key(&id) {
            return false;
        }
        let parent = self.nodes[&id].parent;
        if let Some(Node { children, .. }) = parent.and_then(|p| self.nodes.get_mut(&p)) {
            children.retain(|&c| c != id);
        }
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if self.selection.current == Some(n) {
                self.selection.current = None;
            }
            if let Some(node) = self.nodes.remove(&n) {
                stack.extend(node.children);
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

    /// The children of `id` in drawing order: a group's items and groups, or
    /// the items an item owns.
    pub fn children(&self, id: ItemId) -> Vec<ItemId> {
        self.nodes
            .get(&id)
            .map_or_else(Vec::new, |n| n.children.clone())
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

    /// Give every item under `group` that has a colormap `colormap`'s lookup
    /// table, normalization, gamma and range, keeping its other settings such
    /// as the NaN colour (silx `GroupPropertiesWidget`, over `group.visit()`);
    /// a scalar field takes it on its cut plane. Returns how many items changed.
    pub fn set_group_colormap(&mut self, group: ItemId, colormap: &Colormap) -> usize {
        let mut n = 0;
        for id in self.visit(group, true) {
            n += usize::from(
                self.item_mut::<Scatter3D>(id)
                    .map(|i| i.set_colormap(merged(i.colormap(), colormap)))
                    .or_else(|| {
                        self.item_mut::<Scatter2D>(id)
                            .map(|i| i.set_colormap(merged(i.colormap(), colormap)))
                    })
                    .or_else(|| {
                        self.item_mut::<ColormapMesh3D>(id)
                            .map(|i| i.set_colormap(merged(i.colormap(), colormap)))
                    })
                    .or_else(|| {
                        self.item_mut::<ImageData3D>(id)
                            .map(|i| i.set_colormap(merged(i.colormap(), colormap)))
                    })
                    .or_else(|| {
                        self.item_mut::<HeightMapData>(id)
                            .map(|i| i.set_colormap(merged(i.colormap(), colormap)))
                    })
                    .or_else(|| {
                        let set = self
                            .item_mut::<CutPlane>(id)
                            .map(|i| i.set_colormap(merged(i.colormap(), colormap)))
                            .or_else(|| {
                                self.item_mut::<ComplexCutPlane>(id).map(|i| {
                                    let m = merged(i.cut_plane().colormap(), colormap);
                                    i.cut_plane_mut().set_colormap(m)
                                })
                            });
                        // The parent's volume re-ranges an autoscale colormap.
                        if set.is_some()
                            && let Some(parent) = self.parent(id)
                        {
                            self.mark_dirty(parent);
                        }
                        set
                    })
                    .is_some(),
            );
        }
        if n > 0 {
            self.touch();
        }
        n
    }

    /// Switch the complex mode of the [`ComplexField3D`] `field` (silx
    /// `setComplexMode`). A change removes every iso-surface child, solid and
    /// colormapped, whose levels were tied to the old mode's range; the cut
    /// plane stays. `false` when the mode is unchanged or unsupported, or `field`
    /// is not a complex field.
    pub fn set_complex_mode(&mut self, field: ItemId, mode: ComplexMode) -> bool {
        let changed = self
            .item_mut::<ComplexField3D>(field)
            .is_some_and(|f| f.set_complex_mode(mode));
        if changed {
            for id in self.children(field) {
                if self.item::<Isosurface>(id).is_some()
                    || self.item::<ComplexIsosurface>(id).is_some()
                {
                    self.remove(id);
                }
            }
        }
        changed
    }

    /// Make the iso-surface `iso` (plain or complex) follow `auto` and recompute
    /// its level from its field's data at once (silx
    /// `Isosurface.setAutoLevelFunction`). `false` when `iso` is not an
    /// iso-surface of this tree.
    pub fn set_isosurface_auto_level(&mut self, iso: ItemId, auto: fn(&[f32]) -> f32) -> bool {
        if let Some(i) = self.item_mut::<Isosurface>(iso) {
            i.set_auto_level(auto);
        } else if let Some(i) = self.item_mut::<ComplexIsosurface>(iso) {
            i.set_auto_level(auto);
        } else {
            return false;
        }
        if let Some(parent) = self.parent(iso) {
            self.mark_dirty(parent);
            self.sync_children();
        }
        true
    }

    /// Set the marker of every scatter under `group` (silx
    /// `GroupPropertiesWidget` marker). Returns how many items changed.
    pub fn set_group_marker(&mut self, group: ItemId, marker: PointMarker) -> usize {
        let mut n = 0;
        for id in self.visit(group, true) {
            n += usize::from(
                self.item_mut::<Scatter3D>(id)
                    .map(|i| i.set_marker(marker))
                    .or_else(|| self.item_mut::<Scatter2D>(id).map(|i| i.set_marker(marker)))
                    .is_some(),
            );
        }
        if n > 0 {
            self.touch();
        }
        n
    }

    /// Set the marker size of every scatter under `group`: the size of one
    /// with a single size, the size scale factor of one with a size array
    /// (silx `GroupPropertiesWidget` marker size). Returns how many changed.
    pub fn set_group_marker_size(&mut self, group: ItemId, size: f32) -> usize {
        let mut n = 0;
        for id in self.visit(group, true) {
            if let Some(i) = self.item_mut::<Scatter3D>(id) {
                match i.sizes() {
                    None => i.set_size(size),
                    Some(_) => i.set_size_scale_factor(size),
                }
                n += 1;
            } else if let Some(i) = self.item_mut::<Scatter2D>(id) {
                match i.sizes() {
                    None => i.set_size(size),
                    Some(_) => i.set_size_scale_factor(size),
                }
                n += 1;
            }
        }
        if n > 0 {
            self.touch();
        }
        n
    }

    /// Set the line width of every item under `group` that has one (silx
    /// `GroupPropertiesWidget` line width). Returns how many items changed.
    pub fn set_group_line_width(&mut self, group: ItemId, width: f32) -> usize {
        let mut n = 0;
        for id in self.visit(group, true) {
            if let Some(i) = self.item_mut::<Scatter2D>(id) {
                i.set_line_width(width);
                n += 1;
            }
        }
        if n > 0 {
            self.touch();
        }
        n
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
        self.mark_dirty(id);
        match &mut self.nodes.get_mut(&id)?.content {
            NodeContent::Item(item) => item.as_any_mut().downcast_mut(),
            NodeContent::Group { .. } => None,
        }
    }

    /// Whether the node has the bounding-box and transform rows: a group or
    /// a silx `DataItem3D`.
    pub fn is_data_item(&self, id: ItemId) -> bool {
        match self.nodes.get(&id).map(|n| &n.content) {
            Some(NodeContent::Item(item)) => item.is_data_item(),
            Some(NodeContent::Group { .. }) => true,
            None => false,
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
        self.mark_dirty(id);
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
    /// own and all its ancestors' transforms, then clipped by the plane that
    /// was active when it was drawn.
    pub fn visit_geometry(&self) -> Vec<(ItemId, Scene3dGeometry)> {
        let mut clip = None;
        self.leaf_geometry(self.root, Mat4::IDENTITY, &mut clip)
            .into_iter()
            .map(|(id, mut g, plane)| {
                if let Some(plane) = plane {
                    g.clip_to_half_space(plane.point, plane.normal);
                }
                (id, g)
            })
            .collect()
    }

    /// Walk the node: its geometry baked into the world frame, each part with
    /// the clip plane (world frame) active when it is drawn. `parent_world`
    /// maps the node's parent frame to the world; `clip` is the context's
    /// single clip plane, as silx `RenderContext.setClipPlane`.
    fn leaf_geometry(
        &self,
        id: ItemId,
        parent_world: Mat4,
        clip: &mut Option<WorldPlane>,
    ) -> Vec<(ItemId, Scene3dGeometry, Option<WorldPlane>)> {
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
                let mut out = vec![(id, g, *clip)];
                for child in self.draw_ordered(&node.children) {
                    if let Some(g) = self.child_geometry(child, item.as_ref()) {
                        out.push((child, g, *clip));
                    }
                }
                out
            }
            NodeContent::Group { transform } => {
                let local = self.group_matrix(id);
                let world = parent_world * local;
                let mut out = Vec::new();
                let mut had_clip_plane = false;
                for &child in &node.children {
                    if let Some(cp) = self.visible_clip_plane(child) {
                        // silx `PlaneInGroup` draws before the plane takes effect.
                        if let Some(outline) = self.clip_outline(id, child, cp) {
                            out.push((child, outline, *clip));
                        }
                        // `setClipPlane` replaces whatever plane was set.
                        *clip = WorldPlane::new(&cp.effective_plane(), &world);
                        had_clip_plane = true;
                        continue;
                    }
                    out.extend(self.leaf_geometry(child, world, clip));
                }
                if let Some(bbox) = self.bbox_geometry(id) {
                    out.push((id, bbox, *clip));
                }
                if let Some(axes) = self.axes_geometry(id) {
                    out.push((id, axes, *clip));
                }
                // `ClipPlane.postRender`: leaving the group disables clipping.
                if had_clip_plane {
                    *clip = None;
                }
                if !transform.is_identity() {
                    for (_, g, _) in &mut out {
                        g.apply_transform(&local);
                    }
                }
                // Parts are baked to this group's parent frame so far; the
                // ancestors bake the rest. Clip planes are already world-frame,
                // so they are applied once all baking is done (see
                // `visit_geometry`).
                out
            }
        }
    }

    /// `children` sorted by their items' [`SceneItem::draw_order`].
    fn draw_ordered(&self, children: &[ItemId]) -> Vec<ItemId> {
        let order = |id: &ItemId| match self.nodes.get(id).map(|n| &n.content) {
            Some(NodeContent::Item(item)) => item.draw_order(),
            _ => 0.0,
        };
        let mut out = children.to_vec();
        out.sort_by(|a, b| order(a).total_cmp(&order(b)));
        out
    }

    /// An item child's geometry in its parent's parent frame: built in the
    /// parent's raw frame, then through the parent's transform stack.
    fn child_geometry(&self, id: ItemId, parent: &dyn SceneItem) -> Option<Scene3dGeometry> {
        let node = self.nodes.get(&id)?;
        let NodeContent::Item(item) = &node.content else {
            return None;
        };
        if !node.visible {
            return None;
        }
        let mut g = Scene3dGeometry::new();
        item.append_to_parent(parent, &mut g);
        let t = parent.transform();
        if !t.is_identity() {
            g.apply_transform(&t.composed_matrix(parent.raw_bounds()));
        }
        Some(g)
    }

    /// The node's item when it is a visible [`ClipPlane`].
    fn visible_clip_plane(&self, id: ItemId) -> Option<&ClipPlane> {
        let node = self.nodes.get(&id)?;
        match (&node.content, node.visible) {
            (NodeContent::Item(item), true) => item.as_clip_plane(),
            _ => None,
        }
    }

    /// silx `PlaneInGroup`: the contour of the plane with the group's bounds,
    /// as a closed loop in the group's frame, in the foreground colour or, for
    /// the selected plane, the highlight colour (silx `_setForegroundColor`).
    fn clip_outline(&self, group: ItemId, id: ItemId, cp: &ClipPlane) -> Option<Scene3dGeometry> {
        let plane = cp.effective_plane();
        if !cp.stroke_visible() || !plane.is_plane() {
            return None;
        }
        let contour =
            box_plane_intersect(self.raw_group_bounds(group)?, plane.normal(), plane.point());
        if contour.len() < 3 {
            return None;
        }
        let mut g = Scene3dGeometry::new();
        for (i, a) in contour.iter().enumerate() {
            let b = contour[(i + 1) % contour.len()];
            g.add_wide_line(
                a.to_array(),
                b.to_array(),
                if self.selection.current == Some(id) {
                    self.highlight
                } else {
                    self.foreground
                },
                PLANE_OUTLINE_WIDTH_PX,
                true,
            );
        }
        Some(g)
    }

    /// The group's own matrix (identity when it has no transform).
    fn group_matrix(&self, id: ItemId) -> Mat4 {
        match self.nodes.get(&id).map(|n| &n.content) {
            Some(NodeContent::Group { transform, .. }) if !transform.is_identity() => {
                transform.composed_matrix(self.raw_group_bounds(id))
            }
            _ => Mat4::IDENTITY,
        }
    }

    /// The frame the item `id` lives in: the matrices of the groups above it
    /// composed, outermost first (identity at the root), and the bounds of its
    /// holding group in that frame — what a plane pan clamps the plane point to
    /// (silx `PlanePan.drag` reads `plane.parent.bounds(dataBounds=True)`).
    pub fn holding_frame(&self, id: ItemId) -> Option<(Mat4, Option<(Vec3, Vec3)>)> {
        let parent = self.parent(id)?;
        let mut chain = Vec::new();
        let mut cur = Some(parent);
        while let Some(g) = cur {
            chain.push(self.group_matrix(g));
            cur = self.parent(g);
        }
        let frame = chain.iter().rev().fold(Mat4::IDENTITY, |acc, m| acc * *m);
        Some((frame, self.raw_group_bounds(parent)))
    }

    /// Pick through the tree like silx `BaseNodeItem._pickItems`: top-down,
    /// left to right, skipping hidden nodes. `pick_geometry` picks one leaf's
    /// world-baked geometry within the NDC depth range it is given;
    /// `pickable` is silx's `condition`. A [`ClipPlane`] narrows the depth
    /// range, or disables picking, for the siblings after it (its pick rule,
    /// `items/clipplane.py:_pick`).
    pub fn pick_items<R>(
        &self,
        camera: &Camera,
        ndc: (f32, f32),
        pickable: &dyn Fn(ItemId) -> bool,
        pick_geometry: &mut LeafPicker<'_, R>,
    ) -> Vec<(ItemId, TreeHit<R>)> {
        let mut env = PickEnv {
            camera,
            ndc,
            pickable,
            pick_geometry,
            out: Vec::new(),
        };
        let mut frames = Vec::new();
        let ctx = PickContext {
            enabled: true,
            z_range: (-1.0, 1.0),
        };
        self.pick_group(self.root, &mut frames, ctx, &mut env);
        env.out
    }

    /// silx `Item3D._pickFastCheck` / `BaseNodeItem._pickItems` precheck: the
    /// click must lie inside the NDC x/y box of `bounds` (a node's bounds in
    /// the frame `frames` maps out of); a node without bounds is never picked.
    fn ndc_box_contains_click<R>(
        env: &PickEnv<'_, R>,
        frames: &[Mat4],
        bounds: Option<(Vec3, Vec3)>,
    ) -> bool {
        let Some((lo, hi)) = bounds else {
            return false;
        };
        let to_ndc = frames.iter().fold(env.camera.matrix(), |acc, m| acc * *m);
        let (mut min, mut max) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for i in 0..8 {
            let corner = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            );
            let p = to_ndc.transform_point(corner, true);
            for (k, v) in [p.x, p.y].into_iter().enumerate() {
                min[k] = min[k].min(v);
                max[k] = max[k].max(v);
            }
        }
        min[0] <= env.ndc.0 && env.ndc.0 <= max[0] && min[1] <= env.ndc.1 && env.ndc.1 <= max[1]
    }

    /// `frames` holds the matrices of the groups above and including `id`,
    /// outermost first. `ctx` is this group's own copy: a clip plane's changes
    /// do not outlive the group (silx `PickContext.copy`).
    fn pick_group<R>(
        &self,
        id: ItemId,
        frames: &mut Vec<Mat4>,
        mut ctx: PickContext,
        env: &mut PickEnv<'_, R>,
    ) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if !matches!(node.content, NodeContent::Group { .. }) {
            return;
        }
        if !node.visible || !ctx.enabled {
            return;
        }
        frames.push(self.group_matrix(id));
        if !Self::ndc_box_contains_click(env, frames, self.raw_group_bounds(id)) {
            frames.pop();
            return;
        }
        for &child in &node.children {
            let Some(c) = self.nodes.get(&child) else {
                continue;
            };
            if !c.visible || !ctx.enabled {
                continue;
            }
            match &c.content {
                NodeContent::Group { .. } => self.pick_group(child, frames, ctx, env),
                NodeContent::Item(item) => {
                    if let Some(cp) = item.as_clip_plane() {
                        self.pick_clip_plane(child, id, cp, frames, &mut ctx, env);
                    } else if Self::ndc_box_contains_click(env, frames, self.bounds(child)) {
                        // `pickable` filters what is reported, not what is
                        // searched: an unpickable item's children still are.
                        if (env.pickable)(child) {
                            let mut g = Scene3dGeometry::new();
                            item.append_to(&mut g);
                            for m in frames.iter().rev() {
                                g.apply_transform(m);
                            }
                            if let Some(hit) = (env.pick_geometry)(&g, ctx.z_range) {
                                env.out.push((child, TreeHit::Geometry(hit)));
                            }
                        }
                        // The item's own children sit in its frame and are
                        // hit by the click when the item's box is. They are
                        // listed as `getItems()` does, not in draw order.
                        for &sub in &c.children {
                            if !(env.pickable)(sub) {
                                continue;
                            }
                            let Some(mut g) = self.child_geometry(sub, item.as_ref()) else {
                                continue;
                            };
                            for m in frames.iter().rev() {
                                g.apply_transform(m);
                            }
                            if let Some(hit) = (env.pick_geometry)(&g, ctx.z_range) {
                                env.out.push((sub, TreeHit::Geometry(hit)));
                            }
                        }
                    }
                }
            }
        }
        frames.pop();
    }

    /// silx `ClipPlane._pick` + `__pickPreProcessing`, in the plane's frame
    /// (the frame of its parent group, `parent`).
    fn pick_clip_plane<R>(
        &self,
        id: ItemId,
        parent: ItemId,
        cp: &ClipPlane,
        frames: &[Mat4],
        ctx: &mut PickContext,
        env: &mut PickEnv<'_, R>,
    ) {
        let plane = cp.effective_plane();
        if !plane.is_plane() {
            return;
        }
        let to_world = frames.iter().fold(Mat4::IDENTITY, |acc, m| acc * *m);
        let (Some(inverse), Some(bounds), Some(world_ray)) = (
            to_world.inverse(),
            self.raw_group_bounds(parent),
            picking_segment_in(env.camera, env.ndc, ctx.z_range),
        ) else {
            return;
        };
        let ray = (
            inverse.transform_point(world_ray.0, false),
            inverse.transform_point(world_ray.1, false),
        );
        // silx tests the plane on the full segment; the clip only decides
        // whether the ray reaches the group's bounds at all.
        if clip_segment_to_bounds(ray, bounds).is_none() {
            return;
        }
        let points = segment_plane_intersect(ray.0, ray.1, plane.normal(), plane.point());
        let (lo, hi) = (bounds.0.to_array(), bounds.1.to_array());
        let picked = match points[..] {
            [p] => (0..3).all(|k| lo[k] <= p.to_array()[k] && p.to_array()[k] <= hi[k]),
            _ => false,
        };
        if picked {
            let to_ndc = env.camera.matrix() * to_world;
            let ndc_z = to_ndc.transform_point(points[0], true).z;
            if (env.pickable)(id) {
                env.out.push((
                    id,
                    TreeHit::ClipPlane {
                        position: to_world.transform_point(points[0], false),
                        ndc_depth: ndc_z,
                    },
                ));
            }
            let Some(inv) = to_ndc.inverse() else {
                return;
            };
            let n = plane.normal();
            // silx `transformNormal`: (M⁻¹)ᵀ n, only its z sign matters.
            let normal_z = inv.rows[0][2] * n.x + inv.rows[1][2] * n.y + inv.rows[2][2] * n.z;
            ctx.z_range = if normal_z < 0.0 {
                (-1.0, ndc_z)
            } else {
                (ndc_z, 1.0)
            };
        } else {
            // The ray never crosses the plane inside the bounds: if it starts on
            // the clipped side, everything after is clipped away.
            let [a, b, c, d] = plane.parameters();
            if a * ray.0.x + b * ray.0.y + c * ray.0.z + d < 0.0 {
                ctx.enabled = false;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit-box parent that scales by its transform, and a child that draws
    /// a line to the parent's far corner — it must read the parent.
    #[derive(Debug, Default)]
    struct Box3 {
        transform: Item3DTransform,
        far: f32,
    }
    #[derive(Debug, Default)]
    struct Reader {
        transform: Item3DTransform,
    }
    macro_rules! item_impl {
        ($ty:ty, $name:expr) => {
            fn transform(&self) -> &Item3DTransform {
                &self.transform
            }
            fn transform_mut(&mut self) -> &mut Item3DTransform {
                &mut self.transform
            }
            fn type_name(&self) -> &'static str {
                $name
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
        };
    }
    impl SceneItem for Box3 {
        fn append_to(&self, _: &mut Scene3dGeometry) {}
        fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
            Some((Vec3::ZERO, Vec3::new(self.far, self.far, self.far)))
        }
        item_impl!(Box3, "Box3");
    }
    impl SceneItem for Reader {
        fn append_to(&self, _: &mut Scene3dGeometry) {}
        fn append_to_parent(&self, parent: &dyn SceneItem, g: &mut Scene3dGeometry) {
            let (_, hi) = parent.raw_bounds().expect("parent bounds");
            g.add_line([0.0; 3], hi.to_array(), Color32::WHITE);
        }
        fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
            None
        }
        item_impl!(Reader, "Reader");
    }

    #[test]
    fn an_item_child_reads_its_parent_and_is_drawn_in_the_parents_frame() {
        let mut tree = SceneTree::new();
        let mut parent = Box3 {
            far: 2.0,
            ..Default::default()
        };
        parent.transform.set_scale(3.0, 1.0, 1.0);
        let parent = tree.add_to_root(parent);
        let child = tree.add(parent, Reader::default()).expect("item child");
        assert_eq!(tree.children(parent), vec![child]);
        assert_eq!(tree.parent(child), Some(parent));
        assert!(!tree.is_group(parent));
        let geometry = tree.visit_geometry();
        let (_, g) = geometry.iter().find(|(id, _)| *id == child).expect("child");
        assert_eq!(g.lines.len(), 2);
        // (2, 2, 2) through the parent's x scale of 3.
        assert_eq!(g.lines[1].pos, [6.0, 2.0, 2.0]);
        // Removing the parent removes its child; a child cannot hold children,
        // and a group is not a child's parent type.
        assert!(tree.add(child, Reader::default()).is_none());
        assert!(tree.remove(parent));
        assert!(!tree.contains(child));
    }

    #[test]
    fn root_group_is_labelled_data_like_silx_scene_widget() {
        // silx SceneWidget `_SceneGroup` root: `setLabel("Data")`.
        let tree = SceneTree::new();
        assert_eq!(tree.label(tree.root()), Some("Data"));
    }

    /// The colour of the first outline segment of the tree's geometry.
    fn outline_color(tree: &SceneTree) -> [f32; 4] {
        let g = tree.geometry();
        g.wide_lines.first().expect("the plane outline").a.color
    }

    fn as_drawn(color: Color32) -> [f32; 4] {
        let mut g = Scene3dGeometry::new();
        g.add_wide_line([0.0; 3], [1.0; 3], color, 2.0, true);
        g.wide_lines[0].a.color
    }

    #[test]
    fn a_plane_outline_takes_the_foreground_and_the_highlight_when_selected() {
        // silx `SceneWidget.setForegroundColor` / `setHighlightColor` reach every
        // plane's `_setForegroundColor`; the selected one gets the highlight.
        let mut tree = SceneTree::new();
        tree.add_to_root(crate::render::scene3d_items::Scatter3D::new().with_data(
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[0.0, 1.0],
        ));
        let plane = tree.add_to_root(ClipPlane::new(
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(0.0, 0.0, 1.0),
        ));
        assert_eq!(outline_color(&tree), as_drawn(DEFAULT_FOREGROUND));

        let fg = Color32::from_rgb(10, 200, 30);
        let hl = Color32::from_rgb(200, 10, 30);
        tree.set_foreground_color(fg);
        tree.set_highlight_color(hl);
        assert_eq!(outline_color(&tree), as_drawn(fg));

        tree.set_current_item(Some(plane));
        assert_eq!(outline_color(&tree), as_drawn(hl));
    }

    #[test]
    fn a_group_with_axes_draws_a_labelled_box_around_its_content_in_its_own_frame() {
        let scatter = || {
            crate::render::scene3d_items::Scatter3D::new().with_data(
                &[0.0, 4.0],
                &[0.0, 4.0],
                &[0.0, 4.0],
                &[0.0, 1.0],
            )
        };
        let mut tree = SceneTree::new();
        let root = tree.root();
        let plain = tree.add_group(root).unwrap();
        tree.add(plain, scatter()).unwrap();
        let plain_lines = tree.geometry().wide_lines.len() + tree.geometry().lines.len();

        let mut tree = SceneTree::new();
        let root = tree.root();
        let grp = tree.add_group_with_axes(root).unwrap();
        tree.add(grp, scatter()).unwrap();
        assert!(tree.set_axes_labels(grp, [Some("X"), None, Some("Z")]));
        assert_eq!(
            tree.axes_labels(grp).unwrap().clone(),
            ["X".to_owned(), String::new(), "Z".to_owned()]
        );
        assert!(!tree.set_axes_labels(root, [Some("X"), None, None]));
        let g = tree.geometry();
        assert!(
            g.wide_lines.len() + g.lines.len() > plain_lines,
            "box + ticks"
        );
        assert!(
            g.wide_lines.iter().any(|l| l.dash == [5.0, 10.0]),
            "dashed ticks"
        );

        // The box lives in the group's frame: translating the group moves it.
        let x_of = |g: &Scene3dGeometry| {
            g.wide_lines
                .iter()
                .flat_map(|l| [l.a.pos[0], l.b.pos[0]])
                .fold(f32::INFINITY, f32::min)
        };
        let before = x_of(&tree.geometry());
        tree.transform_mut(grp)
            .unwrap()
            .set_translation(10.0, 0.0, 0.0);
        assert!((x_of(&tree.geometry()) - before - 10.0).abs() < 1e-4);
    }

    #[test]
    fn group_properties_reach_every_item_below_the_group() {
        let scatter =
            || Scatter3D::new().with_data(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0]);
        let mut tree = SceneTree::new();
        let root = tree.root();
        let outer = tree.add_group(root).unwrap();
        let inner = tree.add_group(outer).unwrap();
        let direct = tree.add(outer, scatter()).unwrap();
        let nested = tree.add(inner, scatter()).unwrap();
        let sized = tree.add(inner, scatter()).unwrap();
        tree.item_mut::<Scatter3D>(sized)
            .unwrap()
            .set_sizes(&[2.0, 3.0]);
        let outside = tree.add_to_root(scatter());
        let s2 = tree
            .add(inner, Scatter2D::new().with_data(&[0.0], &[0.0], &[0.0]))
            .unwrap();

        assert_eq!(tree.set_group_marker(outer, PointMarker::Diamond), 4);
        assert_eq!(tree.set_group_marker_size(outer, 7.0), 4);
        assert_eq!(tree.set_group_line_width(outer, 3.0), 1);
        let cm = Colormap::autoscale(crate::core::colormap::ColormapName::Viridis);
        assert_eq!(tree.set_group_colormap(outer, &cm), 4);

        for id in [direct, nested] {
            let s = tree.item::<Scatter3D>(id).unwrap();
            assert_eq!((s.marker(), s.size()), (PointMarker::Diamond, 7.0));
            assert_eq!(s.colormap(), &cm);
        }
        // A size array keeps its sizes and takes the value as scale factor.
        let s = tree.item::<Scatter3D>(sized).unwrap();
        assert_eq!((s.size_scale_factor(), s.sizes().is_some()), (7.0, true));
        assert_eq!(tree.item::<Scatter2D>(s2).unwrap().line_width(), 3.0);
        // Outside the group nothing moves.
        let s = tree.item::<Scatter3D>(outside).unwrap();
        assert_eq!(s.marker(), PointMarker::Circle);
    }

    #[test]
    fn group_colormap_copies_only_the_dialog_fields() {
        use crate::core::colormap::{ColormapName, Normalization};
        let mut tree = SceneTree::new();
        let id = tree.add_to_root(Scatter3D::new().with_data(&[0.0], &[0.0], &[0.0], &[0.0]));
        let mut own = Colormap::autoscale(ColormapName::Gray);
        own.nan_color = [1, 2, 3, 255];
        own.autoscale_percentiles = (10.0, 90.0);
        tree.item_mut::<Scatter3D>(id).unwrap().set_colormap(own);

        let mut dialog = Colormap::new(ColormapName::Viridis, 2.0, 50.0);
        dialog.set_normalization(Normalization::Log).unwrap();
        dialog.gamma = 3.0;
        dialog.nan_color = [9, 9, 9, 9];
        dialog.autoscale_percentiles = (1.0, 99.0);
        tree.set_group_colormap(tree.root(), &dialog);

        let got = tree.item::<Scatter3D>(id).unwrap().colormap();
        assert_eq!(got.lut, dialog.lut);
        assert_eq!(got.normalization, Normalization::Log);
        assert_eq!((got.vmin, got.vmax, got.gamma), (2.0, 50.0, 3.0));
        assert_eq!(got.nan_color, [1, 2, 3, 255]);
        assert_eq!(got.autoscale_percentiles, (10.0, 90.0));
    }

    #[test]
    fn nested_group_bounds_match_silx() {
        use crate::core::scene3d::transform::RotationCenter as RC;
        let sc = |x: &[f32], y: &[f32], z: &[f32]| {
            Scatter3D::new().with_data(x, y, z, &vec![1.0; x.len()])
        };
        let mut tree = SceneTree::new();
        let root = tree.root();
        let a = tree.add_group(root).unwrap();
        let b = tree.add_group(a).unwrap();
        let s1 = tree
            .add(a, sc(&[0., 2., 1.], &[0., 1., 3.], &[0., 1., 2.]))
            .unwrap();
        let s2 = tree.add(a, sc(&[50.], &[50.], &[50.])).unwrap();
        let s3 = tree.add(b, sc(&[-1., 4.], &[2., 2.], &[0., 5.])).unwrap();
        tree.set_visible(s2, false);
        {
            let t = tree.transform_mut(s1).unwrap();
            t.set_translation(1., 2., 3.);
            t.set_scale(2., 1., 0.5);
            t.set_rotation(30., Vec3::new(0., 1., 0.));
            t.set_rotation_center(RC::Center, RC::Absolute(0.), RC::Upper);
        }
        {
            let t = tree.transform_mut(b).unwrap();
            t.set_matrix(Some([[1., 0.5, 0.], [0., 1., 0.], [0.2, 0., 2.]]));
            t.set_translation(-3., 0., 1.);
            t.set_rotation(40., Vec3::new(1., 2., 3.));
            t.set_rotation_center(RC::Lower, RC::Center, RC::Absolute(1.5));
        }
        tree.transform_mut(s3).unwrap().set_scale(1., 3., 1.);
        {
            let t = tree.transform_mut(a).unwrap();
            t.set_rotation(25., Vec3::new(1., 0., 1.));
            t.set_rotation_center(RC::Center, RC::Center, RC::Center);
            t.set_translation(0.5, 0.5, 0.);
        }
        let near = |got: Option<(Vec3, Vec3)>, lo: [f32; 3], hi: [f32; 3]| {
            let (l, h) = got.expect("bounds");
            let (l, h) = (l.to_array(), h.to_array());
            for k in 0..3 {
                assert!((l[k] - lo[k]).abs() < 1e-4, "lo {l:?} vs {lo:?}");
                assert!((h[k] - hi[k]).abs() < 1e-4, "hi {h:?} vs {hi:?}");
            }
        };
        near(
            tree.bounds(s1),
            [0.76795, 2.0, 2.13397],
            [4.73205, 5.0, 5.0],
        );
        near(
            tree.bounds(b),
            [-1.66932, 5.40634, 0.39123],
            [6.57535, 8.79406, 10.10649],
        );
        near(
            tree.bounds(a),
            [-2.21892, 0.13474, -0.58948],
            [8.12495, 11.65933, 11.0872],
        );
    }
}
