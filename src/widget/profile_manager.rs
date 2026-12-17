//! Port of silx `plot/tools/profile` (`manager.py`, `rois.py`, `core.py`,
//! `editors.py`): the profile ROIs, what each computes from a plot item, and
//! the manager that owns the ROI list and a profile window per ROI.
//!
//! The model is plain data: a host feeds it the active item and the plot axis
//! labels/limits and reads back [`ProfileData`] per ROI. The profile maths are
//! the ones in [`crate::widget::high_level`] (`aligned_profile_values`,
//! `free_line_profile`, `line_profile_band`, ...); this module adds silx's
//! origin/scale handling, titles and labels around them.

use egui_wgpu::RenderState;

use crate::core::colormap::Colormap;
use crate::core::plot::PlotId;
use crate::core::scatter_viz::{GridMajorOrder, RegularGrid, scatter_line_profile};
use crate::widget::high_level::{
    ProfileMethod, StackPerspective, StackProfile, StackProfileDimension, aligned_profile_values,
    free_line_profile, line_profile_band, rect_profile_values, stack_frame,
};
use crate::widget::profile_window::{
    ProfileLabels, ProfileWindow, aligned_band, format_g, line_profile_desc_in,
    line_title_template, method_label, relabel,
};
use crate::widget::stack_profile_window::StackProfileWindow;

/// The kind of a profile ROI (silx `rois.Profile*ROI` classes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileRoiKind {
    /// `ProfileImageHorizontalLineROI`.
    ImageHLine,
    /// `ProfileImageVerticalLineROI`.
    ImageVLine,
    /// `ProfileImageLineROI`.
    ImageLine,
    /// `ProfileImageDirectedLineROI`.
    ImageDirectedLine,
    /// An rsplot extra with no silx class: the mean (or sum) of the rows of a
    /// rectangle, per column. Its geometry is a [`ProfileGeometry::Segment`] of
    /// two opposite corners.
    ImageRect,
    /// `ProfileScatterHorizontalLineROI`.
    ScatterHLine,
    /// `ProfileScatterVerticalLineROI`.
    ScatterVLine,
    /// `ProfileScatterLineROI`.
    ScatterLine,
    /// `ProfileScatterHorizontalSliceROI`.
    ScatterSliceH,
    /// `ProfileScatterVerticalSliceROI`.
    ScatterSliceV,
    /// `ProfileImageStackHorizontalLineROI`.
    StackHLine,
    /// `ProfileImageStackVerticalLineROI`.
    StackVLine,
    /// `ProfileImageStackLineROI`.
    StackLine,
}

/// Where a profile ROI sits (silx ROI position / end points), in plot data
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProfileGeometry {
    /// A horizontal line's `y`, or a vertical line's `x`.
    Position(f64),
    /// A line ROI's end points `(x, y)`.
    Segment {
        /// First end point.
        start: (f64, f64),
        /// Second end point.
        end: (f64, f64),
    },
}

/// The editable profile parameters (silx `ProfileRoiEditor` fields).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileParams {
    /// Band reduction (silx `getProfileMethod`).
    pub method: ProfileMethod,
    /// Band width in pixels (silx `getProfileLineWidth`).
    pub line_width: u32,
    /// Samples of a scatter profile (silx `getNPoints`).
    pub n_points: usize,
    /// Profile of the current frame or of every frame (silx `getProfileType`,
    /// stack ROIs only).
    pub profile_type: StackProfileDimension,
}

impl Default for ProfileParams {
    fn default() -> Self {
        Self {
            method: ProfileMethod::Mean,
            line_width: 1,
            n_points: 1024,
            profile_type: StackProfileDimension::OneD,
        }
    }
}

/// A profile ROI: kind, geometry and parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileRoi {
    /// What the ROI profiles.
    pub kind: ProfileRoiKind,
    /// Where it sits.
    pub geometry: ProfileGeometry,
    /// Its profile parameters.
    pub params: ProfileParams,
}

/// An image item to profile (silx `items.ImageBase`: data, origin, scale).
#[derive(Clone, Debug, PartialEq)]
pub struct ImageItem {
    /// Columns.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Row-major pixel values.
    pub data: Vec<f32>,
    /// Plot position of the image origin `(x, y)`.
    pub origin: (f64, f64),
    /// Plot size of a pixel `(sx, sy)`.
    pub scale: (f64, f64),
    /// The colour channels of an RGB(A) image, whose `data` is then its
    /// intensity (silx `ImageRgba`).
    pub rgba: Option<RgbaChannels>,
}

/// The channels of an RGB(A) image, row-major like [`ImageItem::data`].
#[derive(Clone, Debug, PartialEq)]
pub struct RgbaChannels {
    /// Red.
    pub r: Vec<f32>,
    /// Green.
    pub g: Vec<f32>,
    /// Blue.
    pub b: Vec<f32>,
    /// Alpha, absent for an RGB image.
    pub a: Option<Vec<f32>>,
}

impl ImageItem {
    /// An RGB(A) image from interleaved 8-bit `pixels` (`channels` 3 or 4).
    /// `data` is silx `ImageRgba._getValueData`: ITU-R BT.601 intensity scaled
    /// by alpha (an RGB image counts as opaque).
    pub fn from_rgba(
        width: u32,
        height: u32,
        pixels: &[u8],
        channels: usize,
        origin: (f64, f64),
        scale: (f64, f64),
    ) -> Option<Self> {
        let n = width as usize * height as usize;
        if !(channels == 3 || channels == 4) || pixels.len() != n * channels {
            return None;
        }
        let plane = |c: usize| -> Vec<f32> {
            pixels
                .chunks_exact(channels)
                .map(|p| f32::from(p[c]))
                .collect()
        };
        let (r, g, b) = (plane(0), plane(1), plane(2));
        let a = (channels == 4).then(|| plane(3));
        let data = (0..n)
            .map(|i| {
                let intensity = r[i] * 0.299 + g[i] * 0.587 + b[i] * 0.114;
                intensity * (a.as_ref().map_or(255.0, |a| a[i]) / 255.0)
            })
            .collect();
        Some(Self {
            width,
            height,
            data,
            origin,
            scale,
            rgba: Some(RgbaChannels { r, g, b, a }),
        })
    }
}

/// An image-stack item to profile (silx `items.ImageStack`).
#[derive(Clone, Debug, PartialEq)]
pub struct StackItem {
    /// Row-major `[d0, d1, d2]` volume.
    pub data: Vec<f32>,
    /// Volume shape.
    pub shape: [usize; 3],
    /// Browsed dimension.
    pub perspective: StackPerspective,
    /// Current frame along the browsed dimension.
    pub index: usize,
    /// Plot position of the image origin `(x, y)`.
    pub origin: (f64, f64),
    /// Plot size of a pixel `(sx, sy)`.
    pub scale: (f64, f64),
    /// The stack's colormap, shown on its 2D profile (silx `getColormap`).
    pub colormap: Colormap,
}

/// A scatter item to profile (silx `items.Scatter`).
#[derive(Clone, Debug, PartialEq)]
pub struct ScatterItem {
    /// Point X, shared with the view that owns the scatter.
    pub x: std::sync::Arc<[f64]>,
    /// Point Y, shared like `x`.
    pub y: std::sync::Arc<[f64]>,
    /// Point values, shared like `x`.
    pub values: std::sync::Arc<[f64]>,
    /// The regular grid the slice ROIs index (silx `GRID_SHAPE` /
    /// `GRID_MAJOR_ORDER`); `None` when the scatter is not a regular grid.
    pub grid: Option<RegularGrid>,
}

/// The plot axis limits horizontal/vertical scatter lines span (silx
/// `plot.getXAxis().getLimits()`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotLimits {
    /// X axis `(min, max)`.
    pub x: (f64, f64),
    /// Y axis `(min, max)`.
    pub y: (f64, f64),
}

/// The plot axis labels `{xlabel}`/`{ylabel}` are filled from (silx
/// `_relabelAxes`).
#[derive(Clone, Debug, PartialEq)]
pub struct AxisLabels {
    /// X axis label.
    pub x: String,
    /// Y axis label.
    pub y: String,
}

impl Default for AxisLabels {
    fn default() -> Self {
        Self {
            x: "X".into(),
            y: "Y".into(),
        }
    }
}

/// A profile drawn as a curve (silx `CurveProfileData`).
#[derive(Clone, Debug, PartialEq)]
pub struct CurveProfile {
    /// X of each sample.
    pub coords: Vec<f64>,
    /// Value of each sample.
    pub profile: Vec<f64>,
    /// Plot title.
    pub title: String,
    /// X axis label.
    pub x_label: String,
    /// Y axis label.
    pub y_label: String,
}

/// A computed profile (silx `core.*ProfileData`).
#[derive(Clone, Debug, PartialEq)]
pub enum ProfileData {
    /// Drawn as a curve.
    Curve(CurveProfile),
    /// Drawn as an image (silx `ImageProfileData`, a stack's 2D profile).
    Image(ImageProfile),
    /// Intensity and colour channels of an RGB(A) image (silx
    /// `RgbaProfileData`).
    Rgba(RgbaProfile),
}

/// A profile of an RGB(A) image: the intensity curve plus one per channel.
#[derive(Clone, Debug, PartialEq)]
pub struct RgbaProfile {
    /// The intensity profile, with the title and labels.
    pub curve: CurveProfile,
    /// Red channel profile.
    pub r: Vec<f64>,
    /// Green channel profile.
    pub g: Vec<f64>,
    /// Blue channel profile.
    pub b: Vec<f64>,
    /// Alpha channel profile, absent for an RGB image.
    pub a: Option<Vec<f64>>,
}

/// A profile of every frame of a stack, drawn as an image.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageProfile {
    /// X of each column.
    pub coords: Vec<f64>,
    /// Row-major `shape.0` frames by `shape.1` positions.
    pub profile: Vec<f64>,
    /// `(frames, positions)`.
    pub shape: (usize, usize),
    /// Plot title.
    pub title: String,
    /// X axis label.
    pub x_label: String,
    /// Y axis label.
    pub y_label: String,
    /// The stack's colormap (silx `ImageProfileData.colormap`).
    pub colormap: Colormap,
}

/// The silx `core.createProfile` projection mode: `"X"`, `"Y"` or `"D"`.
enum Projection {
    /// Whole-image row at plot `y`.
    X(f64),
    /// Whole-image column at plot `x`.
    Y(f64),
    /// Free line between two plot points.
    D((f64, f64), (f64, f64)),
}

/// silx `core.createProfile` for one 2D frame: `(coords, profile, title
/// template, x label template)`, templates still holding `{xlabel}`/`{ylabel}`.
fn create_profile(
    img: &ImageItem,
    mode: &Projection,
    line_width: u32,
    method: ProfileMethod,
) -> Option<(Vec<f64>, Vec<f64>, String, String)> {
    let (w, h) = (img.width, img.height);
    let ((ox, oy), (sx, sy)) = (img.origin, img.scale);
    let width = line_width.max(1);
    match *mode {
        Projection::X(y) => {
            let pos = (y - oy) / sy;
            let profile = aligned_profile_values(w, h, &img.data, pos, width, true, method).ok()?;
            let coords = (0..profile.len()).map(|i| i as f64 * sx + ox).collect();
            let (lo, hi) = aligned_band(pos, h, width);
            let (y_min, y_max) = band_title_bounds((lo, hi), sy, oy);
            let title = if width <= 1 {
                format!("{{ylabel}} = {}", format_g(y_min))
            } else {
                format!("{{ylabel}} = [{}, {}]", format_g(y_min), format_g(y_max))
            };
            Some((coords, profile, title, "{xlabel}".into()))
        }
        Projection::Y(x) => {
            let pos = (x - ox) / sx;
            let profile =
                aligned_profile_values(w, h, &img.data, pos, width, false, method).ok()?;
            let coords = (0..profile.len()).map(|i| i as f64 * sy + oy).collect();
            let (lo, hi) = aligned_band(pos, w, width);
            let (x_min, x_max) = band_title_bounds((lo, hi), sx, ox);
            let title = if width <= 1 {
                format!("{{xlabel}} = {}", format_g(x_min))
            } else {
                format!("{{xlabel}} = [{}, {}]", format_g(x_min), format_g(x_max))
            };
            Some((coords, profile, title, "{ylabel}".into()))
        }
        Projection::D(start, end) => {
            let s = ((start.0 - ox) / sx, (start.1 - oy) / sy);
            let e = ((end.0 - ox) / sx, (end.1 - oy) / sy);
            let (x_pix, profile) = free_line_profile(w, h, &img.data, s, e, width, method).ok()?;
            let (title, x_label) = line_profile_desc_in(s, e, img.origin, img.scale);
            // The profiled axis is Y only for a column-aligned line.
            let along_y = x_label == "{ylabel}";
            let coords = x_pix
                .iter()
                .map(|p| if along_y { p * sy + oy } else { p * sx + ox })
                .collect();
            Some((coords, profile, title, x_label))
        }
    }
}

/// The `[min, max]` an aligned profile's title gives its band of rows or
/// columns (silx `createProfile`: `min(area)`, `max(area) - 1` of the band's
/// plot coordinates, so a negative scale keeps them ordered).
fn band_title_bounds((lo, hi): (i64, i64), scale: f64, origin: f64) -> (f64, f64) {
    let a = lo as f64 * scale + origin;
    let b = (hi + 1) as f64 * scale + origin;
    (a.min(b), a.max(b) - 1.0)
}

impl ProfileRoi {
    /// silx `_DefaultImageProfileRoiMixIn.computeProfile` /
    /// `ProfileImageDirectedLineROI.computeProfile`.
    pub fn compute_image(&self, img: &ImageItem, labels: &AxisLabels) -> Option<ProfileData> {
        let Some(ProfileData::Curve(curve)) = self.compute_image_data(img, labels) else {
            return None;
        };
        // silx's directed line profiles `getValueData` alone, no channels.
        let channels = img
            .rgba
            .as_ref()
            .filter(|_| self.kind != ProfileRoiKind::ImageDirectedLine);
        let Some(ch) = channels else {
            return Some(ProfileData::Curve(curve));
        };
        let channel = |data: &Vec<f32>| {
            let plane = ImageItem {
                data: data.clone(),
                rgba: None,
                ..img.clone()
            };
            match self.compute_image_data(&plane, labels) {
                Some(ProfileData::Curve(c)) => Some(c.profile),
                _ => None,
            }
        };
        Some(ProfileData::Rgba(RgbaProfile {
            r: channel(&ch.r)?,
            g: channel(&ch.g)?,
            b: channel(&ch.b)?,
            a: match &ch.a {
                Some(a) => Some(channel(a)?),
                None => None,
            },
            curve,
        }))
    }

    fn compute_image_data(&self, img: &ImageItem, labels: &AxisLabels) -> Option<ProfileData> {
        let ProfileParams {
            method, line_width, ..
        } = self.params;
        let width = line_width.max(1);
        let y_label = method_label(method).to_string();
        let curve = |coords, profile, title: String, x_label: String| {
            Some(ProfileData::Curve(CurveProfile {
                coords,
                profile,
                title: relabel(
                    &format!("{title}; width = {line_width}"),
                    &labels.x,
                    &labels.y,
                ),
                x_label: relabel(&x_label, &labels.x, &labels.y),
                y_label: y_label.clone(),
            }))
        };
        match (self.kind, self.geometry) {
            (ProfileRoiKind::ImageHLine, ProfileGeometry::Position(y)) => {
                let (c, p, t, x) = create_profile(img, &Projection::X(y), width, method)?;
                curve(c, p, t, x)
            }
            (ProfileRoiKind::ImageVLine, ProfileGeometry::Position(x)) => {
                let (c, p, t, xl) = create_profile(img, &Projection::Y(x), width, method)?;
                curve(c, p, t, xl)
            }
            (ProfileRoiKind::ImageLine, ProfileGeometry::Segment { start, end }) => {
                let (c, p, t, x) = create_profile(img, &Projection::D(start, end), width, method)?;
                curve(c, p, t, x)
            }
            (ProfileRoiKind::ImageDirectedLine, ProfileGeometry::Segment { start, end }) => {
                let ((ox, oy), (sx, sy)) = (img.origin, img.scale);
                let s = ((start.0 - ox) / sx, (start.1 - oy) / sy);
                let e = ((end.0 - ox) / sx, (end.1 - oy) / sy);
                if s == e {
                    return None;
                }
                let (_, profile) = line_profile_band(
                    img.width,
                    img.height,
                    &img.data,
                    (s.0 - 0.5, s.1 - 0.5),
                    (e.0 - 0.5, e.1 - 0.5),
                    line_width,
                    method,
                )
                .ok()?;
                let size = (end.0 - start.0).hypot(end.1 - start.1);
                let last = profile.len().saturating_sub(1).max(1) as f64;
                let coords = (0..profile.len()).map(|i| size * i as f64 / last).collect();
                let title = line_title_template(start.0, start.1, end.0, end.1);
                curve(coords, profile, title, "√({xlabel}²+{ylabel}²)".into())
            }
            (ProfileRoiKind::ImageRect, ProfileGeometry::Segment { start, end }) => {
                let ((ox, oy), (sx, sy)) = (img.origin, img.scale);
                let (x0, x1) = ((start.0 - ox) / sx, (end.0 - ox) / sx);
                let (y0, y1) = ((start.1 - oy) / sy, (end.1 - oy) / sy);
                let rect = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
                let (cols, profile) =
                    rect_profile_values(img.width, img.height, &img.data, rect, true, method)
                        .ok()?;
                if profile.is_empty() {
                    return None;
                }
                let y_range =
                    |lo: f64, hi: f64| format!("{{ylabel}} = [{}, {}]", format_g(lo), format_g(hi));
                let title = y_range(rect.2.round().max(0.0) * sy + oy, rect.3.round() * sy + oy);
                Some(ProfileData::Curve(CurveProfile {
                    coords: cols.iter().map(|c| c * sx + ox).collect(),
                    profile,
                    title: relabel(&title, &labels.x, &labels.y),
                    x_label: relabel("{xlabel}", &labels.x, &labels.y),
                    y_label,
                }))
            }
            _ => None,
        }
    }
}

impl ProfileRoi {
    /// silx `_DefaultImageStackProfileRoiMixIn.computeProfile`.
    pub fn compute_stack(&self, item: &StackItem, labels: &AxisLabels) -> Option<ProfileData> {
        let image_kind = match self.kind {
            ProfileRoiKind::StackHLine => ProfileRoiKind::ImageHLine,
            ProfileRoiKind::StackVLine => ProfileRoiKind::ImageVLine,
            ProfileRoiKind::StackLine => ProfileRoiKind::ImageLine,
            _ => return None,
        };
        let frame = |k: usize| item.frame_image(k);
        if self.params.profile_type == StackProfileDimension::OneD {
            let as_image = ProfileRoi {
                kind: image_kind,
                ..self.clone()
            };
            return as_image.compute_image(&frame(item.index)?, labels);
        }
        let mode = match (self.kind, self.geometry) {
            (ProfileRoiKind::StackHLine, ProfileGeometry::Position(y)) => Projection::X(y),
            (ProfileRoiKind::StackVLine, ProfileGeometry::Position(x)) => Projection::Y(x),
            (ProfileRoiKind::StackLine, ProfileGeometry::Segment { start, end }) => {
                Projection::D(start, end)
            }
            _ => return None,
        };
        let frames = item.shape[item.perspective.axis()];
        let ProfileParams {
            method, line_width, ..
        } = self.params;
        let mut first = None;
        let mut values = Vec::new();
        for k in 0..frames {
            let (coords, profile, title, x_label) =
                create_profile(&frame(k)?, &mode, line_width, method)?;
            values.extend_from_slice(&profile);
            first.get_or_insert((coords, profile.len(), title, x_label));
        }
        let (coords, len, title, x_label) = first?;
        Some(ProfileData::Image(ImageProfile {
            coords,
            profile: values,
            shape: (frames, len),
            title: relabel(&title, &labels.x, &labels.y),
            x_label: relabel(&x_label, &labels.x, &labels.y),
            y_label: "Profile".into(),
            colormap: item.colormap.clone(),
        }))
    }
}

/// Index of the first element closest to `value` (silx `argnearest`).
fn argnearest(values: impl Iterator<Item = f64>, value: f64) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, v) in values.enumerate() {
        let d = (v - value).abs();
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

impl ProfileRoi {
    /// silx `_DefaultScatterProfileRoiMixIn.computeProfile` and
    /// `_DefaultScatterProfileSliceRoiMixIn.computeProfile`.
    pub fn compute_scatter(
        &self,
        item: &ScatterItem,
        labels: &AxisLabels,
        limits: &PlotLimits,
    ) -> Option<ProfileData> {
        let relabel_all = |s: &str| relabel(s, &labels.x, &labels.y);
        match (self.kind, self.geometry) {
            (
                ProfileRoiKind::ScatterSliceH | ProfileRoiKind::ScatterSliceV,
                ProfileGeometry::Position(pos),
            ) => {
                let horizontal = self.kind == ProfileRoiKind::ScatterSliceH;
                let (profile, title, x_label) = scatter_slice(item, horizontal, pos)?;
                Some(ProfileData::Curve(CurveProfile {
                    coords: (0..profile.len()).map(|i| i as f64).collect(),
                    profile,
                    title: title.into(),
                    x_label: relabel_all(x_label),
                    y_label: "Profile".into(),
                }))
            }
            (kind, geometry) => {
                let ((mut x0, mut y0), (mut x1, mut y1)) = match (kind, geometry) {
                    (ProfileRoiKind::ScatterLine, ProfileGeometry::Segment { start, end }) => {
                        (start, end)
                    }
                    (ProfileRoiKind::ScatterHLine, ProfileGeometry::Position(y)) => {
                        ((limits.x.0, y), (limits.x.1, y))
                    }
                    (ProfileRoiKind::ScatterVLine, ProfileGeometry::Position(x)) => {
                        ((x, limits.y.0), (x, limits.y.1))
                    }
                    _ => return None,
                };
                if x1 < x0 || (x1 == x0 && y1 < y0) {
                    (x0, y0, x1, y1) = (x1, y1, x0, y0);
                }
                let sampled = scatter_line_profile(
                    &item.x,
                    &item.y,
                    &item.values,
                    (x0, y0),
                    (x1, y1),
                    self.params.n_points,
                );
                if !sampled.values.iter().flatten().any(|v| v.is_finite()) {
                    return None; // silx: no finite value (outside the hull, or NaN values).
                }
                let (coords, _, axis) = sampled.dominant_axis_curve();
                let x_label = match axis {
                    crate::core::scatter_viz::ProfileAxis::X => "{xlabel}",
                    crate::core::scatter_viz::ProfileAxis::Y => "{ylabel}",
                };
                Some(ProfileData::Curve(CurveProfile {
                    coords,
                    profile: sampled
                        .values
                        .iter()
                        .map(|v| v.unwrap_or(f64::NAN))
                        .collect(),
                    title: relabel_all(&line_title_template(x0, y0, x1, y1)),
                    x_label: relabel_all(x_label),
                    y_label: "Profile".into(),
                }))
            }
        }
    }
}

/// silx `_DefaultScatterProfileSliceRoiMixIn._getSlice`: the indices of the
/// scatter points a slice at `position` runs through, or `None` outside the
/// grid bounds.
pub(crate) fn scatter_slice_indices(
    item: &ScatterItem,
    horizontal: bool,
    position: f64,
) -> Option<Vec<usize>> {
    let grid = item.grid?;
    if grid.order != GridMajorOrder::Row {
        return None; // silx asserts `major_order == "row"`.
    }
    let (rows, cols) = grid.shape;
    let axis_values = if horizontal { &item.y } else { &item.x };
    let lo = axis_values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = axis_values
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    if !(lo..=hi).contains(&position) {
        return None;
    }
    let len = axis_values.len();
    if horizontal {
        // One row, picked from the middle column.
        let actual = len / rows;
        let index = argnearest(
            axis_values.iter().skip(actual / 2).step_by(cols).copied(),
            position,
        )?;
        let start = index * cols;
        (start <= len).then(|| (start..(start + cols).min(len)).collect())
    } else {
        // One column, picked from the middle row.
        let actual = len / cols;
        let start = actual / 2 * cols;
        let row = axis_values.get(start..(start + cols).min(len))?;
        let index = argnearest(row.iter().copied(), position)?;
        Some((index..len).step_by(cols).collect())
    }
}

/// The values [`scatter_slice_indices`] picks, with the profile title and
/// x label template, or `None` outside the grid bounds.
fn scatter_slice(
    item: &ScatterItem,
    horizontal: bool,
    position: f64,
) -> Option<(Vec<f64>, &'static str, &'static str)> {
    let picked = scatter_slice_indices(item, horizontal, position)?
        .into_iter()
        .map(|i| item.values[i])
        .collect();
    Some(if horizontal {
        (picked, "Horizontal slice", "{xlabel} index")
    } else {
        (picked, "Vertical slice", "{ylabel} index")
    })
}

/// The item a [`ProfileManager`] profiles (silx `ProfileManager.setPlotItem`).
#[derive(Clone, Debug, PartialEq)]
pub enum ProfileItem {
    /// An image.
    Image(ImageItem),
    /// A scatter.
    Scatter(ScatterItem),
    /// An image stack.
    Stack(StackItem),
}

fn is_stack_kind(kind: ProfileRoiKind) -> bool {
    use ProfileRoiKind::*;
    matches!(kind, StackHLine | StackVLine | StackLine)
}

impl StackItem {
    /// The displayed frame as an image (silx `ImageStack.getData`).
    fn current_frame(&self) -> Option<ImageItem> {
        self.frame_image(self.index)
    }

    fn frame_image(&self, index: usize) -> Option<ImageItem> {
        let (width, height, data) = stack_frame(&self.data, self.shape, self.perspective, index)?;
        Some(ImageItem {
            width,
            height,
            data,
            origin: self.origin,
            scale: self.scale,
            rgba: None,
        })
    }
}

impl ProfileRoiKind {
    fn accepts(self, item: &ProfileItem) -> bool {
        use ProfileRoiKind::*;
        matches!(
            (self, item),
            (
                ImageHLine | ImageVLine | ImageLine | ImageDirectedLine | ImageRect,
                ProfileItem::Image(_) | ProfileItem::Stack(_)
            ) | (
                ScatterHLine | ScatterVLine | ScatterLine | ScatterSliceH | ScatterSliceV,
                ProfileItem::Scatter(_)
            ) | (StackHLine | StackVLine | StackLine, ProfileItem::Stack(_))
        )
    }
}

/// Handle of a ROI in a [`ProfileManager`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProfileRoiId(u64);

/// What a [`ProfileManager`] can add (silx `rois.Profile*ROI`): a plain
/// profile ROI or a cross (silx `_ProfileCrossROI`) owning an horizontal and a
/// vertical line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagedKind {
    /// One profile ROI.
    Roi(ProfileRoiKind),
    /// `ProfileImageCrossROI`.
    ImageCross,
    /// `ProfileScatterCrossROI`.
    ScatterCross,
    /// `ProfileScatterCrossSliceROI`.
    ScatterSliceCross,
    /// `ProfileImageStackCrossROI`.
    StackCross,
}

/// Which remembered parameters a ROI takes part in (silx
/// `_StoreLastParamBehavior.storeProperties`/`restoreProperties`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoreClass {
    /// Method and line width.
    Image,
    /// Method, line width and profile type.
    Stack,
    /// Number of points.
    Scatter,
}

impl StoreClass {
    fn has_method_and_width(self) -> bool {
        matches!(self, StoreClass::Image | StoreClass::Stack)
    }
}

impl ManagedKind {
    /// `None` for the scatter slice ROIs, which silx neither stores nor restores.
    fn store_class(self) -> Option<StoreClass> {
        use ProfileRoiKind::*;
        match self {
            ManagedKind::ImageCross => Some(StoreClass::Image),
            ManagedKind::StackCross => Some(StoreClass::Stack),
            ManagedKind::ScatterCross => Some(StoreClass::Scatter),
            ManagedKind::ScatterSliceCross => None,
            ManagedKind::Roi(k) => match k {
                ImageHLine | ImageVLine | ImageLine | ImageDirectedLine | ImageRect => {
                    Some(StoreClass::Image)
                }
                StackHLine | StackVLine | StackLine => Some(StoreClass::Stack),
                ScatterHLine | ScatterVLine | ScatterLine => Some(StoreClass::Scatter),
                ScatterSliceH | ScatterSliceV => None,
            },
        }
    }

    /// The `(horizontal, vertical)` kinds of a cross.
    fn cross_lines(self) -> Option<(ProfileRoiKind, ProfileRoiKind)> {
        use ProfileRoiKind::*;
        match self {
            ManagedKind::ImageCross => Some((ImageHLine, ImageVLine)),
            ManagedKind::ScatterCross => Some((ScatterHLine, ScatterVLine)),
            ManagedKind::ScatterSliceCross => Some((ScatterSliceH, ScatterSliceV)),
            ManagedKind::StackCross => Some((StackHLine, StackVLine)),
            ManagedKind::Roi(_) => None,
        }
    }
}

/// Where a managed ROI sits. A cross has one position; its lines do not store
/// one, they read it from the cross (so they cannot disagree).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ManagedGeometry {
    /// A line ROI's position, or a cross's `(x, y)`.
    Position(f64),
    /// A segment's end points.
    Segment {
        /// First end point.
        start: (f64, f64),
        /// Second end point.
        end: (f64, f64),
    },
    /// A cross's `(x, y)`.
    Cross(f64, f64),
}

/// Error of the editor setters (silx `setNPoints` raising `ValueError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedNPoints(pub i64);

/// Parameters remembered across ROIs (silx `_StoreLastParamBehavior`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct StoredParams {
    method: Option<ProfileMethod>,
    line_width: Option<u32>,
    n_points: Option<usize>,
    profile_type: Option<StackProfileDimension>,
}

impl StoredParams {
    /// silx `storeProperties`: every parameter of `kind`'s class.
    fn store(&mut self, kind: ManagedKind, params: ProfileParams) {
        let Some(class) = kind.store_class() else {
            return;
        };
        if class.has_method_and_width() {
            self.method = Some(params.method);
            self.line_width = Some(params.line_width);
        }
        match class {
            StoreClass::Image => {}
            StoreClass::Stack => self.profile_type = Some(params.profile_type),
            StoreClass::Scatter => self.n_points = Some(params.n_points),
        }
    }

    /// silx `restoreProperties`: what was stored for `kind`'s class.
    fn restore(&self, kind: ManagedKind, params: &mut ProfileParams) {
        let Some(class) = kind.store_class() else {
            return;
        };
        if class.has_method_and_width() {
            params.method = self.method.unwrap_or(params.method);
            params.line_width = self.line_width.unwrap_or(params.line_width);
        }
        match class {
            StoreClass::Image => {}
            StoreClass::Stack => {
                params.profile_type = self.profile_type.unwrap_or(params.profile_type);
            }
            StoreClass::Scatter => params.n_points = self.n_points.unwrap_or(params.n_points),
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    kind: ManagedKind,
    geometry: ManagedGeometry,
    params: ProfileParams,
    name: String,
    color: [u8; 4],
    focus_proxy: Option<ProfileRoiId>,
    children: Vec<ProfileRoiId>,
    data: Option<ProfileData>,
    incompatible: bool,
}

/// silx `ProfileManager`: the profile ROIs of one plot, what each profiles,
/// and the parameters they share. Windows are the host's: it shows one per
/// ROI that has a [`profile`](Self::profile).
#[derive(Clone, Debug)]
pub struct ProfileManager {
    entries: Vec<(ProfileRoiId, Entry)>,
    next_id: u64,
    item: Option<ProfileItem>,
    labels: AxisLabels,
    limits: PlotLimits,
    single_profile: bool,
    stored: StoredParams,
    /// The one root ROI whose edits are remembered: the last one added (silx
    /// `_StoreLastParamBehavior.setProfileRoi`).
    spied: Option<ProfileRoiId>,
    /// The root ROI the editor edits (silx `getCurrentRoi`).
    current: Option<ProfileRoiId>,
    cursor_color: Option<[u8; 4]>,
    color_from_cursor: bool,
    tracking: bool,
}

impl Default for ProfileManager {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            next_id: 0,
            item: None,
            labels: AxisLabels::default(),
            limits: PlotLimits {
                x: (0.0, 1.0),
                y: (0.0, 1.0),
            },
            single_profile: true,
            stored: StoredParams::default(),
            spied: None,
            current: None,
            cursor_color: None,
            color_from_cursor: true,
            tracking: false,
        }
    }
}

impl ProfileManager {
    /// A manager with silx's defaults (single profile).
    pub fn new() -> Self {
        Self::default()
    }

    fn entry(&self, id: ProfileRoiId) -> Option<&Entry> {
        self.entries.iter().find(|(i, _)| *i == id).map(|(_, e)| e)
    }

    fn entry_mut(&mut self, id: ProfileRoiId) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .find(|(i, _)| *i == id)
            .map(|(_, e)| e)
    }

    /// All ROIs in creation order (silx `getRois`).
    pub fn rois(&self) -> Vec<ProfileRoiId> {
        self.entries.iter().map(|(i, _)| *i).collect()
    }

    /// Only one root ROI at a time (silx `isSingleProfile`).
    pub fn is_single_profile(&self) -> bool {
        self.single_profile
    }

    /// silx `setSingleProfile`.
    pub fn set_single_profile(&mut self, single: bool) {
        self.single_profile = single;
    }

    /// The profiled item.
    pub fn item(&self) -> Option<&ProfileItem> {
        self.item.as_ref()
    }

    /// Set the profiled item (`None` clears it), then recompute every profile.
    /// Setting the item already held does nothing (silx `setPlotItem`
    /// returns early for `previous is item`).
    pub fn set_item(&mut self, item: Option<ProfileItem>) {
        if self.item == item {
            return;
        }
        // silx `_updateRoiColors`: the colour follows the new item's colormap.
        // A stack carries its colormap; an image or scatter has it set by the
        // host through `set_colormap`.
        match &item {
            Some(ProfileItem::Stack(s)) => self.set_colormap(Some(&s.colormap)),
            None => self.set_colormap(None),
            Some(_) => {}
        }
        self.item = item;
        self.update_all();
    }

    /// The item changed in place — data, mask, position or scale (silx
    /// `_pendingRunners` on `ItemChangedType.DATA`/…): always recomputes.
    pub fn item_changed(&mut self, item: ProfileItem) {
        self.item = Some(item);
        self.update_all();
    }

    /// The plot axis labels and limits changed (silx `requestUpdateAllProfile`
    /// on `sigPlotSignal` limits).
    pub fn set_plot(&mut self, labels: AxisLabels, limits: PlotLimits) {
        self.labels = labels;
        self.limits = limits;
        self.update_all();
    }

    /// The colormap of the profiled item, which picks new ROIs' colour (silx
    /// `colors.cursorColorForColormap`); a colormap with no name stays pink.
    /// With the cursor colour enabled, every existing ROI is recoloured (silx
    /// `_updateRoiColors`).
    pub fn set_colormap(&mut self, colormap: Option<&Colormap>) {
        self.cursor_color = colormap
            .filter(|c| c.name().is_some())
            .map(|c| c.cursor_color);
        if self.color_from_cursor {
            let color = self.default_color();
            for (_, entry) in &mut self.entries {
                entry.color = color;
            }
        }
    }

    /// Whether the host points the manager at the active image or scatter
    /// (silx `setActiveItemTracking`, off by default).
    pub fn set_active_item_tracking(&mut self, tracking: bool) {
        self.tracking = tracking;
    }

    /// silx `isActiveItemTracking`.
    pub fn is_active_item_tracking(&self) -> bool {
        self.tracking
    }

    /// Enable or disable colouring ROIs from the item's colormap cursor colour
    /// (silx `setDefaultColorFromCursorColor`, on by default).
    pub fn set_default_color_from_cursor_color(&mut self, enabled: bool) {
        self.color_from_cursor = enabled;
    }

    /// The colour new ROIs take (silx `getDefaultColor`): the colormap's
    /// cursor colour, pink without a named colormap.
    pub fn default_color(&self) -> [u8; 4] {
        const PINK: [u8; 4] = [255, 192, 203, 255];
        // Without the cursor colour silx leaves the ROI's own colour, red.
        const ROI_DEFAULT: [u8; 4] = [255, 0, 0, 255];
        if !self.color_from_cursor {
            return ROI_DEFAULT;
        }
        self.cursor_color.unwrap_or(PINK)
    }

    /// Add a ROI in code (silx `__addProfile`): in single-profile mode this
    /// first clears the other root ROIs. It starts with the default
    /// parameters. Returns the ROI, a cross returning the cross.
    pub fn add_roi(&mut self, kind: ManagedKind, geometry: ManagedGeometry) -> ProfileRoiId {
        self.create_roi(kind, geometry, false)
    }

    /// Add a ROI the user drew: like [`Self::add_roi`], but it takes the
    /// remembered parameters (silx `sigInteractiveRoiCreated` →
    /// `restoreProperties`) and becomes the current one
    /// (tools/roi.py:700-701).
    pub fn add_interactive_roi(
        &mut self,
        kind: ManagedKind,
        geometry: ManagedGeometry,
    ) -> ProfileRoiId {
        let id = self.create_roi(kind, geometry, true);
        self.current = Some(id);
        id
    }

    /// The root ROI the profile editor edits (silx `getCurrentRoi`): the last
    /// one drawn, or the one [`Self::set_current_roi`] chose.
    pub fn current_roi(&self) -> Option<ProfileRoiId> {
        self.current
    }

    /// Choose the ROI the profile editor edits, a line of a cross choosing the
    /// cross (silx `setCurrentRoi`, tools/roi.py:528-550).
    pub fn set_current_roi(&mut self, id: Option<ProfileRoiId>) {
        self.current = id.and_then(|id| self.param_owner(id));
    }

    /// The parameters the next drawn ROI takes.
    pub(crate) fn next_params(&self) -> ProfileParams {
        let d = ProfileParams::default();
        ProfileParams {
            method: self.stored.method.unwrap_or(d.method),
            line_width: self.stored.line_width.unwrap_or(d.line_width),
            n_points: self.stored.n_points.unwrap_or(d.n_points),
            profile_type: self.stored.profile_type.unwrap_or(d.profile_type),
        }
    }

    /// Set the parameters the next drawn ROI takes.
    pub(crate) fn set_next_params(&mut self, p: ProfileParams) {
        self.stored = StoredParams {
            method: Some(p.method),
            line_width: Some(p.line_width),
            n_points: Some(p.n_points),
            profile_type: Some(p.profile_type),
        };
    }

    fn create_roi(
        &mut self,
        kind: ManagedKind,
        geometry: ManagedGeometry,
        restore: bool,
    ) -> ProfileRoiId {
        if self.single_profile {
            self.clear_profile();
        }
        let mut params = ProfileParams::default();
        if restore {
            self.stored.restore(kind, &mut params);
        }
        let color = self.default_color();
        let root = self.push(kind, geometry, params, color, None);
        self.spied = Some(root);
        if let Some((h, v)) = kind.cross_lines() {
            for k in [h, v] {
                let child = self.push(ManagedKind::Roi(k), geometry, params, color, Some(root));
                self.entry_mut(child).expect("just added").name = String::new();
                self.entry_mut(root)
                    .expect("just added")
                    .children
                    .push(child);
            }
        }
        self.update_all();
        root
    }

    fn push(
        &mut self,
        kind: ManagedKind,
        geometry: ManagedGeometry,
        params: ProfileParams,
        color: [u8; 4],
        focus_proxy: Option<ProfileRoiId>,
    ) -> ProfileRoiId {
        let id = ProfileRoiId(self.next_id);
        self.next_id += 1;
        self.entries.push((
            id,
            Entry {
                kind,
                geometry,
                params,
                name: "Profile".into(),
                color,
                focus_proxy,
                children: Vec::new(),
                data: None,
                incompatible: false,
            },
        ));
        id
    }

    /// Remove every root ROI (silx `clearProfile`).
    pub fn clear_profile(&mut self) {
        for id in self.rois() {
            if self.entry(id).is_some_and(|e| e.focus_proxy.is_none()) {
                self.remove_roi(id);
            }
        }
    }

    /// Remove a ROI. Removing a cross removes its lines; removing one line of
    /// a cross removes the cross and leaves the other line as a root ROI with
    /// the cross's name (silx `_ProfileCrossROI.__removeSubRoi`).
    pub fn remove_roi(&mut self, id: ProfileRoiId) {
        self.remove_entries(id);
        if self.current.is_some_and(|c| self.entry(c).is_none()) {
            self.current = None;
        }
    }

    fn remove_entries(&mut self, id: ProfileRoiId) {
        let Some(e) = self.entry(id) else { return };
        let (children, proxy) = (e.children.clone(), e.focus_proxy);
        self.entries.retain(|(i, _)| *i != id);
        for c in children {
            self.entries.retain(|(i, _)| *i != c);
        }
        let Some((cross, c)) = proxy.and_then(|p| Some((p, self.entry(p)?.clone()))) else {
            return;
        };
        let released: Vec<_> = c
            .children
            .iter()
            .filter(|s| **s != id)
            .filter_map(|s| Some((*s, self.params(*s)?, self.geometry(*s)?)))
            .collect();
        self.entries.retain(|(i, _)| *i != cross);
        for (sibling, params, geometry) in released {
            if let Some(s) = self.entry_mut(sibling) {
                s.focus_proxy = None;
                s.name = c.name.clone();
                s.params = params;
                s.geometry = geometry;
            }
        }
    }

    /// A ROI's geometry; a cross's lines read the cross position.
    pub fn geometry(&self, id: ProfileRoiId) -> Option<ManagedGeometry> {
        let e = self.entry(id)?;
        let Some(cross) = e.focus_proxy.and_then(|p| self.entry(p)) else {
            return Some(e.geometry);
        };
        let ManagedGeometry::Cross(x, y) = cross.geometry else {
            return Some(e.geometry);
        };
        let ManagedKind::Roi(kind) = e.kind else {
            return Some(e.geometry);
        };
        let horizontal = matches!(
            kind,
            ProfileRoiKind::ImageHLine
                | ProfileRoiKind::ScatterHLine
                | ProfileRoiKind::ScatterSliceH
                | ProfileRoiKind::StackHLine
        );
        Some(ManagedGeometry::Position(if horizontal { y } else { x }))
    }

    /// A ROI's parameters; a cross's lines share the cross's.
    pub fn params(&self, id: ProfileRoiId) -> Option<ProfileParams> {
        let e = self.entry(id)?;
        Some(
            e.focus_proxy
                .and_then(|p| self.entry(p))
                .map_or(e.params, |c| c.params),
        )
    }

    /// Move a ROI. Moving a cross line moves the cross, so the other line
    /// follows.
    pub fn set_geometry(&mut self, id: ProfileRoiId, geometry: ManagedGeometry) {
        let Some(e) = self.entry(id) else { return };
        let (proxy, kind) = (e.focus_proxy, e.kind);
        match (proxy, geometry, kind) {
            (Some(cross), ManagedGeometry::Position(v), ManagedKind::Roi(k)) => {
                let horizontal = matches!(
                    k,
                    ProfileRoiKind::ImageHLine
                        | ProfileRoiKind::ScatterHLine
                        | ProfileRoiKind::ScatterSliceH
                        | ProfileRoiKind::StackHLine
                );
                if let Some(ManagedGeometry::Cross(x, y)) = self.entry(cross).map(|c| c.geometry) {
                    let g = if horizontal {
                        ManagedGeometry::Cross(x, v)
                    } else {
                        ManagedGeometry::Cross(v, y)
                    };
                    self.entry_mut(cross).expect("cross exists").geometry = g;
                }
            }
            _ => self.entry_mut(id).expect("checked").geometry = geometry,
        }
        self.update_all();
    }

    /// The id whose parameters an edit of `id` changes: the cross for a line
    /// of a cross.
    fn param_owner(&self, id: ProfileRoiId) -> Option<ProfileRoiId> {
        let e = self.entry(id)?;
        Some(e.focus_proxy.unwrap_or(id))
    }

    /// Edit the parameters `id` shares. An edit that changes the spied ROI
    /// remembers all of them (silx `storeProperties` on
    /// `sigProfilePropertyChanged`, tools/profile/manager.py:420-432).
    pub(crate) fn edit_params(&mut self, id: ProfileRoiId, f: impl FnOnce(&mut ProfileParams)) {
        let Some(owner) = self.param_owner(id) else {
            return;
        };
        let Some(e) = self.entry_mut(owner) else {
            return;
        };
        let before = e.params;
        f(&mut e.params);
        let (kind, params) = (e.kind, e.params);
        if self.spied == Some(owner) && params != before {
            self.stored.store(kind, params);
        }
        self.update_all();
    }

    /// silx `setProfileMethod`.
    pub fn set_method(&mut self, id: ProfileRoiId, method: ProfileMethod) {
        self.edit_params(id, |p| p.method = method);
    }

    /// silx `setProfileLineWidth`: the width is kept as given; profiles use
    /// `max(1, width)` (silx `createProfile`).
    pub fn set_line_width(&mut self, id: ProfileRoiId, width: u32) {
        self.edit_params(id, |p| p.line_width = width);
    }

    /// silx `setNPoints`: fewer than one point is an error.
    pub fn set_n_points(&mut self, id: ProfileRoiId, n: i64) -> Result<(), UnsupportedNPoints> {
        if n < 1 {
            return Err(UnsupportedNPoints(n));
        }
        self.edit_params(id, |p| p.n_points = n as usize);
        Ok(())
    }

    /// silx `setProfileType` (stack ROIs).
    pub fn set_profile_type(&mut self, id: ProfileRoiId, kind: StackProfileDimension) {
        self.edit_params(id, |p| p.profile_type = kind);
    }

    /// A ROI's display name (silx `getName`).
    pub fn name(&self, id: ProfileRoiId) -> Option<&str> {
        self.entry(id).map(|e| e.name.as_str())
    }

    /// A ROI's kind.
    pub fn kind(&self, id: ProfileRoiId) -> Option<ManagedKind> {
        self.entry(id).map(|e| e.kind)
    }

    /// A ROI's colour; the lines of a cross share it.
    pub fn color(&self, id: ProfileRoiId) -> Option<[u8; 4]> {
        self.entry(id).map(|e| e.color)
    }

    /// The cross a line belongs to (silx `getFocusProxy`).
    pub fn focus_proxy(&self, id: ProfileRoiId) -> Option<ProfileRoiId> {
        self.entry(id)?.focus_proxy
    }

    /// The lines of a cross.
    pub fn children(&self, id: ProfileRoiId) -> Vec<ProfileRoiId> {
        self.entry(id)
            .map(|e| e.children.clone())
            .unwrap_or_default()
    }

    /// The computed profile of a ROI.
    pub fn profile(&self, id: ProfileRoiId) -> Option<&ProfileData> {
        self.entry(id)?.data.as_ref()
    }

    /// The ROI cannot profile the current item (silx
    /// `setProfileWindowIncompatible`: the window is cleared).
    pub fn is_incompatible(&self, id: ProfileRoiId) -> bool {
        self.entry(id).is_some_and(|e| e.incompatible)
    }

    /// Recompute every ROI's profile (silx `requestUpdateAllProfile`).
    pub fn update_all(&mut self) {
        for id in self.rois() {
            self.update_profile(id);
        }
    }

    /// silx `requestUpdateProfile`.
    fn update_profile(&mut self, id: ProfileRoiId) {
        let (Some(e), Some(geometry), Some(params)) =
            (self.entry(id), self.geometry(id), self.params(id))
        else {
            return;
        };
        let ManagedKind::Roi(kind) = e.kind else {
            return; // A cross profiles through its lines.
        };
        let (incompatible, data) = match &self.item {
            Some(item) if kind.accepts(item) => {
                let g = match geometry {
                    ManagedGeometry::Position(p) => ProfileGeometry::Position(p),
                    ManagedGeometry::Segment { start, end } => {
                        ProfileGeometry::Segment { start, end }
                    }
                    ManagedGeometry::Cross(..) => return,
                };
                let roi = ProfileRoi {
                    kind,
                    geometry: g,
                    params,
                };
                let data = match item {
                    ProfileItem::Image(i) => roi.compute_image(i, &self.labels),
                    ProfileItem::Stack(s) if !is_stack_kind(kind) => s
                        .current_frame()
                        .and_then(|i| roi.compute_image(&i, &self.labels)),
                    ProfileItem::Scatter(s) => roi.compute_scatter(s, &self.labels, &self.limits),
                    ProfileItem::Stack(s) => roi.compute_stack(s, &self.labels),
                };
                // silx `__runnerFinished` returns early on a failed
                // computation: the window keeps the last profile.
                let data = data.or_else(|| self.entry_mut(id).and_then(|e| e.data.take()));
                (false, data)
            }
            Some(_) => (true, None),
            None => (false, None),
        };
        if let Some(e) = self.entry_mut(id) {
            e.incompatible = incompatible;
            e.data = data;
        }
    }
}

/// What a ROI's profile window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    /// A curve (silx `Plot1D` of `ProfileWindow`).
    Curve,
    /// An image (silx `Plot2D`, a stack ROI with profile type "2D").
    Image,
}

/// The windows the manager's ROIs call for: one per ROI that has a profile,
/// an image window for 2D profiles (silx `ProfileWindow.prepareWidget`). The
/// ROI `shown_elsewhere`, and its lines, get none: an embedded view draws that
/// profile in its own side plots.
pub fn wanted_windows(
    manager: &ProfileManager,
    shown_elsewhere: Option<ProfileRoiId>,
) -> std::collections::BTreeMap<ProfileRoiId, WindowKind> {
    let skipped = |id: ProfileRoiId| {
        shown_elsewhere.is_some_and(|root| id == root || manager.children(root).contains(&id))
    };
    manager
        .rois()
        .into_iter()
        .filter(|&id| !skipped(id))
        .filter_map(|id| {
            let kind = match manager.profile(id)? {
                ProfileData::Curve(_) => WindowKind::Curve,
                ProfileData::Image(_) => WindowKind::Image,
                ProfileData::Rgba(_) => WindowKind::Curve,
            };
            Some((id, kind))
        })
        .collect()
}

enum RoiWindow {
    Curve(Box<ProfileWindow>),
    Image(Box<StackProfileWindow>),
}

impl RoiWindow {
    fn kind(&self) -> WindowKind {
        match self {
            RoiWindow::Curve(_) => WindowKind::Curve,
            RoiWindow::Image(_) => WindowKind::Image,
        }
    }

    fn is_open(&self) -> bool {
        match self {
            RoiWindow::Curve(w) => w.is_open(),
            RoiWindow::Image(w) => w.is_open(),
        }
    }

    fn geometry(&self) -> Option<egui::Rect> {
        match self {
            RoiWindow::Curve(w) => w.remembered_geometry(),
            RoiWindow::Image(w) => w.remembered_geometry(),
        }
    }
}

/// One profile window per ROI of a [`ProfileManager`] (silx
/// `ProfileManager._profileWindow` per ROI, `initProfileWindow`).
pub struct ProfileWindows {
    windows: std::collections::BTreeMap<ProfileRoiId, RoiWindow>,
    /// Geometries of closed windows; a new window takes the last (silx
    /// `_previousWindowGeometry`, popped when used).
    previous_geometries: Vec<egui::Rect>,
    next_plot_id: PlotId,
    /// Whether [`Self::show`] pops the windows up (silx `initProfileWindow`'s
    /// `show()`); a host that embeds them with [`Self::ui`] turns it off.
    popup: bool,
}

impl ProfileWindows {
    /// Windows whose plots take ids from `first_plot_id` upward.
    pub fn new(first_plot_id: PlotId) -> Self {
        Self {
            windows: Default::default(),
            previous_geometries: Vec::new(),
            next_plot_id: first_plot_id,
            popup: true,
        }
    }

    /// Open, update and close windows to match the manager's profiles, but for
    /// the ROI `shown_elsewhere` (see [`wanted_windows`]).
    pub fn sync(
        &mut self,
        manager: &ProfileManager,
        render_state: &RenderState,
        shown_elsewhere: Option<ProfileRoiId>,
    ) {
        let wanted = wanted_windows(manager, shown_elsewhere);
        // A window outlives a profile that went away (no item, or an
        // incompatible one): silx `setProfile(None)` empties it. It goes with
        // its ROI.
        let kept = |id: &ProfileRoiId| {
            manager.rois().contains(id)
                && !shown_elsewhere
                    .is_some_and(|root| *id == root || manager.children(root).contains(id))
        };
        let stale: Vec<_> = self
            .windows
            .iter()
            .filter(|(id, w)| match wanted.get(id) {
                Some(kind) => *kind != w.kind(),
                None => !kept(id),
            })
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            self.close(id);
        }
        for (id, window) in &mut self.windows {
            if wanted.contains_key(id) {
                continue;
            }
            match window {
                RoiWindow::Curve(w) => w.clear(),
                RoiWindow::Image(w) => w.clear(),
            }
        }
        for (id, kind) in wanted {
            if !self.windows.contains_key(&id) {
                let plot_id = self.next_plot_id;
                self.next_plot_id += 1;
                let window = match kind {
                    WindowKind::Curve => {
                        let mut w = ProfileWindow::new(render_state, plot_id);
                        w.set_remembered_geometry(self.previous_geometries.pop());
                        w.set_options_shown(false);
                        w.set_open(true);
                        RoiWindow::Curve(Box::new(w))
                    }
                    WindowKind::Image => {
                        let mut w = StackProfileWindow::new(render_state, plot_id);
                        w.set_remembered_geometry(self.previous_geometries.pop());
                        w.set_open(true);
                        RoiWindow::Image(Box::new(w))
                    }
                };
                self.windows.insert(id, window);
            }
            let color = manager
                .color(id)
                .map_or(egui::Color32::WHITE, |[r, g, b, a]| {
                    egui::Color32::from_rgba_unmultiplied(r, g, b, a)
                });
            match (self.windows.get_mut(&id), manager.profile(id)) {
                (Some(RoiWindow::Curve(w)), Some(ProfileData::Curve(c))) => w.set_profile_curve(
                    "profile",
                    color,
                    c.coords.clone(),
                    c.profile.clone(),
                    &ProfileLabels {
                        title: c.title.clone(),
                        x_label: c.x_label.clone(),
                        y_label: c.y_label.clone(),
                    },
                ),
                (Some(RoiWindow::Curve(w)), Some(ProfileData::Rgba(r))) => {
                    let c = &r.curve;
                    let mut curves = vec![
                        // silx's black level; on a dark plot its data foreground.
                        (
                            "level",
                            crate::core::color::ItemColor::UNSET,
                            c.coords.clone(),
                            c.profile.clone(),
                        ),
                        (
                            "red",
                            egui::Color32::RED.into(),
                            c.coords.clone(),
                            r.r.clone(),
                        ),
                        (
                            "green",
                            egui::Color32::GREEN.into(),
                            c.coords.clone(),
                            r.g.clone(),
                        ),
                        (
                            "blue",
                            egui::Color32::BLUE.into(),
                            c.coords.clone(),
                            r.b.clone(),
                        ),
                    ];
                    if let Some(a) = &r.a {
                        curves.push((
                            "alpha",
                            egui::Color32::GRAY.into(),
                            c.coords.clone(),
                            a.clone(),
                        ));
                    }
                    w.set_profile_curves(
                        curves,
                        &ProfileLabels {
                            title: c.title.clone(),
                            x_label: c.x_label.clone(),
                            y_label: c.y_label.clone(),
                        },
                    );
                }
                (Some(RoiWindow::Image(w)), Some(ProfileData::Image(i))) => {
                    w.set_profile_with_coords(
                        &StackProfile {
                            frame_count: i.shape.0,
                            profile_len: i.shape.1,
                            values: i.profile.clone(),
                        },
                        i.colormap.clone(),
                        &i.coords,
                    );
                    w.plot_mut().set_graph_title(i.title.clone());
                    w.plot_mut().set_graph_x_label(i.x_label.clone());
                }
                _ => {}
            }
        }
    }

    fn close(&mut self, id: ProfileRoiId) {
        if let Some(geometry) = self.windows.remove(&id).and_then(|w| w.geometry()) {
            self.previous_geometries.push(geometry);
        }
    }

    /// Where the next window opens (silx `_previousWindowGeometry`): the last
    /// closed window's geometry.
    pub fn previous_geometry(&self) -> Option<egui::Rect> {
        self.previous_geometries.last().copied()
    }

    /// Set where the next window opens; `None` forgets every remembered
    /// geometry.
    pub fn set_previous_geometry(&mut self, geometry: Option<egui::Rect>) {
        match geometry {
            Some(p) => self.previous_geometries.push(p),
            None => self.previous_geometries.clear(),
        }
    }

    /// The profile a stack ROI's 2D window shows, `None` once emptied.
    pub fn stack_profile(&self, id: ProfileRoiId) -> Option<&StackProfile> {
        match self.windows.get(&id)? {
            RoiWindow::Image(w) => w.profile(),
            RoiWindow::Curve(_) => None,
        }
    }

    /// The geometry a ROI's window was last seen with.
    pub fn window_geometry(&self, id: ProfileRoiId) -> Option<egui::Rect> {
        self.windows.get(&id)?.geometry()
    }

    /// ROIs whose window the user closed; the host removes them from the
    /// manager (silx removes the ROI with its window).
    pub fn take_closed(&mut self) -> Vec<ProfileRoiId> {
        let closed: Vec<_> = self
            .windows
            .iter()
            .filter(|(_, w)| !w.is_open())
            .map(|(id, _)| *id)
            .collect();
        for id in &closed {
            self.close(*id);
        }
        closed
    }

    /// Whether [`Self::show`] pops the windows up (the default).
    pub fn popup(&self) -> bool {
        self.popup
    }

    /// Choose whether [`Self::show`] pops the windows up. A host that draws
    /// them itself, in a dock or a tab as a `ProfileManager.createProfileWindow`
    /// override would, turns it off and calls [`Self::ui`] instead.
    pub fn set_popup(&mut self, popup: bool) {
        self.popup = popup;
    }

    /// Draw `roi`'s window content in `ui`, the same content [`Self::show`]
    /// draws in its viewport; `false` when `roi` has no window.
    pub fn ui(&mut self, roi: ProfileRoiId, ui: &mut egui::Ui) -> bool {
        match self.windows.get_mut(&roi) {
            Some(RoiWindow::Curve(w)) => w.ui(ui),
            Some(RoiWindow::Image(w)) => {
                w.plot_mut().show(ui);
            }
            None => return false,
        }
        true
    }

    /// Pop up every open window, unless [`Self::set_popup`] turned that off.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.popup {
            return;
        }
        for w in self.windows.values_mut() {
            match w {
                RoiWindow::Curve(w) => w.show(ctx),
                RoiWindow::Image(w) => w.show(ctx),
            }
        }
    }

    /// The ROIs that currently have a window.
    pub fn rois(&self) -> Vec<ProfileRoiId> {
        self.windows.keys().copied().collect()
    }

    /// The legends of the curves in `roi`'s window (none for an image window).
    pub fn curve_legends(&self, roi: ProfileRoiId) -> Vec<String> {
        match self.windows.get(&roi) {
            Some(RoiWindow::Curve(w)) => w.curve_legends(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile as silx computed it (`ProfileRoi.computeProfile`, silx 2.x in
    /// the `Plot2D` of `tools/profile` with axis labels Columns/Rows).
    struct Exp {
        title: &'static str,
        x_label: &'static str,
        y_label: &'static str,
        shape: Option<(usize, usize)>,
        coords: &'static [f64],
        profile: &'static [f64],
    }

    fn close(a: &[f64], b: &[f64], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: length");
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            let ok = (x.is_nan() && y.is_nan()) || (x - y).abs() <= 1e-4 * (1.0 + y.abs());
            assert!(ok, "{what}[{i}]: got {x}, silx {y}");
        }
    }

    fn check(got: Option<ProfileData>, exp: &Exp) {
        let (title, x_label, y_label, coords, profile, shape) = match got {
            Some(ProfileData::Curve(c)) => {
                (c.title, c.x_label, c.y_label, c.coords, c.profile, None)
            }
            Some(ProfileData::Image(i)) => (
                i.title,
                i.x_label,
                i.y_label,
                i.coords,
                i.profile,
                Some(i.shape),
            ),
            Some(ProfileData::Rgba(_)) => panic!("unexpected rgba profile"),
            None => panic!("no profile"),
        };
        assert_eq!(shape, exp.shape);
        assert_eq!(title, exp.title);
        assert_eq!(x_label, exp.x_label);
        assert_eq!(y_label, exp.y_label);
        close(&coords, exp.coords, "coords");
        close(&profile, exp.profile, "profile");
    }

    fn image() -> ImageItem {
        ImageItem {
            width: 9,
            height: 7,
            data: (0..7)
                .flat_map(|i| (0..9).map(move |j| ((i * 9 + j) * 37 % 23) as f32 + 0.25 * i as f32))
                .collect(),
            origin: (10.0, 20.0),
            scale: (2.0, 3.0),
            rgba: None,
        }
    }

    fn labels() -> AxisLabels {
        AxisLabels {
            x: "Columns".into(),
            y: "Rows".into(),
        }
    }

    fn roi(
        kind: ProfileRoiKind,
        geometry: ProfileGeometry,
        w: u32,
        m: ProfileMethod,
    ) -> ProfileRoi {
        ProfileRoi {
            kind,
            geometry,
            params: ProfileParams {
                method: m,
                line_width: w,
                ..ProfileParams::default()
            },
        }
    }

    fn seg(a: (f64, f64), b: (f64, f64)) -> ProfileGeometry {
        ProfileGeometry::Segment { start: a, end: b }
    }

    use ProfileMethod::{Mean, Sum};
    use ProfileRoiKind::*;

    const IMG_H_W1_MEAN: Exp = Exp {
        title: "Rows = 29; width = 1",
        x_label: "Columns",
        y_label: "Mean",
        shape: None,
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0],
        profile: &[10.75, 1.75, 15.75, 6.75, 20.75, 11.75, 2.75, 16.75, 7.75],
    };
    const IMG_H_W3_SUM: Exp = Exp {
        title: "Rows = [29, 37]; width = 3",
        x_label: "Columns",
        y_label: "Sum",
        shape: None,
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0],
        profile: &[43.0, 16.0, 35.0, 31.0, 50.0, 46.0, 19.0, 38.0, 34.0],
    };
    const IMG_V_W1_MEAN: Exp = Exp {
        title: "Columns = 22; width = 1",
        x_label: "Rows",
        y_label: "Mean",
        shape: None,
        coords: &[20.0, 23.0, 26.0, 29.0, 32.0, 35.0, 38.0],
        profile: &[15.0, 3.25, 14.5, 2.75, 14.0, 2.25, 13.5],
    };
    const IMG_V_W2_SUM: Exp = Exp {
        title: "Columns = [12, 15]; width = 2",
        x_label: "Rows",
        y_label: "Sum",
        shape: None,
        coords: &[20.0, 23.0, 26.0, 29.0, 32.0, 35.0, 38.0],
        profile: &[19.0, 18.5, 18.0, 17.5, 17.0, 16.5, 16.0],
    };
    const IMG_LINE_DIAG_W1_MEAN: Exp = Exp {
        title: "Rows = 0.962963 * Columns +12.963; width = 1",
        x_label: "Columns",
        y_label: "Mean",
        shape: None,
        coords: &[12.5, 14.0, 15.5, 17.0, 18.5, 20.0, 21.5, 23.0, 24.5, 26.0],
        profile: &[
            6.374999523162842,
            9.087963104248047,
            8.712963104248047,
            11.31944465637207,
            16.694442749023438,
            16.106481552124023,
            20.097225189208984,
            7.689816474914551,
            12.638890266418457,
            11.625,
        ],
    };
    const IMG_LINE_DIAG_W2_SUM: Exp = Exp {
        title: "Rows = 0.962963 * Columns +12.963; width = 2",
        x_label: "Columns",
        y_label: "Sum",
        shape: None,
        coords: &[12.5, 14.0, 15.5, 17.0, 18.5, 20.0, 21.5, 23.0, 24.5, 26.0],
        profile: &[
            18.939208984375,
            22.547805786132812,
            22.337970733642578,
            24.356483459472656,
            30.45464324951172,
            26.984905242919922,
            31.552490234375,
            16.102027893066406,
            20.791662216186523,
            18.02193832397461,
        ],
    };
    const IMG_LINE_ROW_W1_MEAN: Exp = Exp {
        title: "Rows = 26; Columns = [12, 24]; width = 1",
        x_label: "Columns",
        y_label: "Mean",
        shape: None,
        coords: &[12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0],
        profile: &[13.5, 4.5, 18.5, 9.5, 0.5, 14.5, 5.5],
    };
    const IMG_LINE_COL_W3_MEAN: Exp = Exp {
        title: "Columns = 14; Rows = [20, 35]; width = 3",
        x_label: "Rows",
        y_label: "Mean",
        shape: None,
        coords: &[20.0, 23.0, 26.0, 29.0, 32.0, 35.0],
        profile: &[
            12.666666984558105,
            8.583333015441895,
            12.166666984558105,
            8.083333015441895,
            11.666666984558105,
            7.583333492279053,
        ],
    };
    const IMG_DIRECTED_W1_MEAN: Exp = Exp {
        title: "Rows = 0.962963 * Columns +12.963; width = 1",
        x_label: "√(Columns²+Rows²)",
        y_label: "Mean",
        shape: None,
        coords: &[
            0.0,
            2.082407236099243,
            4.164814472198486,
            6.24722146987915,
            8.329628944396973,
            10.412035942077637,
            12.4944429397583,
            14.576849937438965,
            16.659257888793945,
            18.74166488647461,
        ],
        profile: &[
            6.374999523162842,
            9.087963104248047,
            8.712963104248047,
            11.31944465637207,
            16.694442749023438,
            16.106481552124023,
            20.097225189208984,
            7.689816474914551,
            12.638890266418457,
            11.625,
        ],
    };
    const IMG_DIRECTED_W2_SUM: Exp = Exp {
        title: "Rows = 0.962963 * Columns +12.963; width = 2",
        x_label: "√(Columns²+Rows²)",
        y_label: "Sum",
        shape: None,
        coords: &[
            0.0,
            2.082407236099243,
            4.164814472198486,
            6.24722146987915,
            8.329628944396973,
            10.412035942077637,
            12.4944429397583,
            14.576849937438965,
            16.659257888793945,
            18.74166488647461,
        ],
        profile: &[
            18.021936416625977,
            20.791656494140625,
            16.10204315185547,
            31.55249786376953,
            26.984901428222656,
            30.45464324951172,
            24.356487274169922,
            22.33796501159668,
            22.547807693481445,
            18.939210891723633,
        ],
    };

    const SC_LINE_X: Exp = Exp {
        title: "Rows = 0.625 * Columns +0.375",
        x_label: "Columns",
        y_label: "Profile",
        shape: None,
        coords: &[
            1.0,
            1.8,
            2.6,
            3.4000000000000004,
            4.2,
            5.0,
            5.800000000000001,
            6.6000000000000005,
            7.4,
            8.2,
            9.0,
        ],
        profile: &[
            1.6898066720463543,
            2.743135095442695,
            3.385015035046157,
            3.694312863577554,
            4.011004704331253,
            4.972288916007132,
            6.513931152122302,
            7.959262185192493,
            9.245063712138363,
            10.045381464606955,
            10.8992867560238,
        ],
    };
    const SC_LINE_Y_INVERTED: Exp = Exp {
        title: "Rows = 6 * Columns -29",
        x_label: "Rows",
        y_label: "Profile",
        shape: None,
        coords: &[1.0, 1.75, 2.5, 3.25, 4.0, 4.75, 5.5, 6.25, 7.0],
        profile: &[
            6.688610172496001,
            5.987625346867739,
            5.796583965139764,
            5.707003832907524,
            5.885395124035865,
            5.6475872236664735,
            5.409779323297082,
            5.185029289091503,
            5.201626828027901,
        ],
    };
    const SC_H: Exp = Exp {
        title: "Rows = 4; Columns = [0, 10]",
        x_label: "Columns",
        y_label: "Profile",
        shape: None,
        coords: &[
            0.0,
            1.6666666666666667,
            3.3333333333333335,
            5.0,
            6.666666666666667,
            8.333333333333334,
            10.0,
        ],
        profile: &[
            f64::NAN,
            1.4619851999802254,
            2.8194950796084948,
            4.837835077225142,
            8.371277110660255,
            11.290583366864277,
            f64::NAN,
        ],
    };
    const SC_V: Exp = Exp {
        title: "Columns = 5; Rows = [0, 8]",
        x_label: "Rows",
        y_label: "Profile",
        shape: None,
        coords: &[
            0.0,
            1.3333333333333333,
            2.6666666666666665,
            4.0,
            5.333333333333333,
            6.666666666666666,
            8.0,
        ],
        profile: &[
            f64::NAN,
            6.169829022141646,
            5.334566541483902,
            4.837835077225142,
            4.0753752554268745,
            3.5319988151844357,
            f64::NAN,
        ],
    };
    const SC_CROSS_H: Exp = Exp {
        title: "Rows = 4; Columns = [0, 10]",
        x_label: "Columns",
        y_label: "Profile",
        shape: None,
        coords: &[0.0, 2.5, 5.0, 7.5, 10.0],
        profile: &[
            f64::NAN,
            2.1617975566294714,
            4.837835077225142,
            10.117631558001488,
            f64::NAN,
        ],
    };
    const SC_CROSS_V: Exp = Exp {
        title: "Columns = 5; Rows = [0, 8]",
        x_label: "Rows",
        y_label: "Profile",
        shape: None,
        coords: &[0.0, 2.0, 4.0, 6.0, 8.0],
        profile: &[
            f64::NAN,
            5.593770654603375,
            4.837835077225142,
            3.7948218572032957,
            f64::NAN,
        ],
    };
    const SLICE_H: Exp = Exp {
        title: "Horizontal slice",
        x_label: "Columns index",
        y_label: "Profile",
        shape: None,
        coords: &[0.0, 1.0, 2.0, 3.0],
        profile: &[6.0, 26.0, 46.0, 66.0],
    };
    const SLICE_V: Exp = Exp {
        title: "Vertical slice",
        x_label: "Rows index",
        y_label: "Profile",
        shape: None,
        coords: &[0.0, 1.0, 2.0, 3.0, 4.0],
        profile: &[40.0, 43.0, 46.0, 49.0, 52.0],
    };
    const SLICE_CROSS_H: Exp = Exp {
        title: "Horizontal slice",
        x_label: "Columns index",
        y_label: "Profile",
        shape: None,
        coords: &[0.0, 1.0, 2.0, 3.0],
        profile: &[9.0, 29.0, 49.0, 69.0],
    };
    const SLICE_CROSS_V: Exp = Exp {
        title: "Vertical slice",
        x_label: "Rows index",
        y_label: "Profile",
        shape: None,
        coords: &[0.0, 1.0, 2.0, 3.0, 4.0],
        profile: &[20.0, 23.0, 26.0, 29.0, 32.0],
    };

    const SCATTER_X: &[f64] = &[
        5.507979025745755,
        7.081478226181048,
        2.9090473891294435,
        5.10827605197663,
        8.929469543476547,
        8.96293088933438,
        1.2558531046383625,
        2.0724287813818676,
        0.5146720330082988,
        4.408098436506364,
        0.29876210878566956,
        4.568332243947111,
        6.491440476147607,
        2.784872826479753,
        6.7625490198013125,
        5.908628174163509,
        0.23981882377165364,
        5.58854087990882,
        2.592524469074654,
        4.151011970100696,
        2.835250817713187,
        6.931379183129963,
        4.404537176707395,
        1.5686773847496327,
        5.446490180318447,
        7.80314764511367,
        3.0636353237617975,
        2.219578839321814,
        3.8797125755564874,
        9.363836498604304,
        9.759954224729338,
        6.723836759128137,
        9.02834108538398,
        8.457508712931793,
        3.7799404132888914,
        0.9221700887172424,
        6.534109025235361,
        5.578407623884509,
        3.615647630625781,
        2.250545048398319,
    ];
    const SCATTER_Y: &[f64] = &[
        3.252159331009989,
        3.7515219895933525,
        2.15388462600849,
        2.3343421938034608,
        3.6614911945838235,
        6.884271303575412,
        4.690023235742571,
        2.2679028994576784,
        2.2238200529888106,
        3.6369766041755742,
        1.6432827568399002,
        1.6110296883445852,
        4.112280478539535,
        0.6978349502464374,
        3.868684258812692,
        2.897409699102667,
        5.661492974525369,
        5.9739697848160365,
        5.5287433748461146,
        5.513443310039313,
        2.9888009931914263,
        5.34507843788214,
        2.718789311654543,
        4.582350958951,
        2.606457264518996,
        3.5611603941082564,
        0.4922314466395141,
        1.941403377474705,
        7.772820849388541,
        1.8446736348405919,
        5.531820087578642,
        5.203814865709917,
        5.791513115499857,
        3.8007088850754505,
        4.7733101968149025,
        0.5357553914626108,
        0.5804971025778674,
        1.5918082103766267,
        1.2148879760683284,
        0.8008347566515575,
    ];

    fn scatter() -> ScatterItem {
        // numpy RandomState(3): uniform(0,10) x, uniform(0,8) y, then
        // v = 1.5 x - 0.5 y + sin x (see the silx generator).
        ScatterItem {
            x: SCATTER_X.into(),
            y: SCATTER_Y.into(),
            values: SCATTER_X
                .iter()
                .zip(SCATTER_Y)
                .map(|(x, y)| x * 1.5 - y * 0.5 + x.sin())
                .collect(),
            grid: None,
        }
    }

    fn plot_limits() -> PlotLimits {
        PlotLimits {
            x: (0.0, 10.0),
            y: (0.0, 8.0),
        }
    }

    fn sroi(kind: ProfileRoiKind, geometry: ProfileGeometry, n: usize) -> ProfileRoi {
        ProfileRoi {
            params: ProfileParams {
                n_points: n,
                ..ProfileParams::default()
            },
            ..roi(kind, geometry, 1, Mean)
        }
    }

    #[test]
    fn scatter_lines_match_silx() {
        let sc = scatter();
        let run = |r: ProfileRoi| r.compute_scatter(&sc, &labels(), &plot_limits());
        let p = ProfileGeometry::Position;
        check(
            run(sroi(ScatterLine, seg((1.0, 1.0), (9.0, 6.0)), 11)),
            &SC_LINE_X,
        );
        check(
            run(sroi(ScatterLine, seg((6.0, 7.0), (5.0, 1.0)), 9)),
            &SC_LINE_Y_INVERTED,
        );
        check(run(sroi(ScatterHLine, p(4.0), 7)), &SC_H);
        check(run(sroi(ScatterVLine, p(5.0), 7)), &SC_V);
        check(run(sroi(ScatterHLine, p(4.0), 5)), &SC_CROSS_H);
        check(run(sroi(ScatterVLine, p(5.0), 5)), &SC_CROSS_V);
    }

    #[test]
    fn scatter_profile_outside_the_hull_is_none() {
        let sc = scatter();
        let r = sroi(ScatterHLine, ProfileGeometry::Position(100.0), 7);
        assert_eq!(r.compute_scatter(&sc, &labels(), &plot_limits()), None);
    }

    #[test]
    fn scatter_profile_with_no_finite_value_is_none() {
        // silx `_computeProfile`: `not numpy.any(numpy.isfinite(values))`
        // covers NaN values inside the hull, not only samples outside it.
        let mut sc = scatter();
        sc.values = vec![f64::NAN; sc.x.len()].into();
        let r = sroi(ScatterHLine, ProfileGeometry::Position(4.0), 7);
        assert_eq!(r.compute_scatter(&sc, &labels(), &plot_limits()), None);
    }

    fn grid() -> ScatterItem {
        // 5 rows x 4 columns, x = 2 * col, y = 3 * row, v = 10 x + y.
        let (mut x, mut y, mut v) = (vec![], vec![], vec![]);
        for r in 0..5 {
            for c in 0..4 {
                x.push(2.0 * c as f64);
                y.push(3.0 * r as f64);
                v.push(20.0 * c as f64 + 3.0 * r as f64);
            }
        }
        ScatterItem {
            x: x.into(),
            y: y.into(),
            values: v.into(),
            grid: Some(RegularGrid {
                shape: (5, 4),
                order: GridMajorOrder::Row,
            }),
        }
    }

    #[test]
    fn scatter_slices_match_silx() {
        let g = grid();
        let run = |k, pos| {
            sroi(k, ProfileGeometry::Position(pos), 1).compute_scatter(
                &g,
                &labels(),
                &plot_limits(),
            )
        };
        check(run(ScatterSliceH, 6.0), &SLICE_H);
        check(run(ScatterSliceV, 4.0), &SLICE_V);
        check(run(ScatterSliceH, 9.0), &SLICE_CROSS_H);
        check(run(ScatterSliceV, 2.0), &SLICE_CROSS_V);
        assert_eq!(run(ScatterSliceH, 100.0), None);
    }

    const STK_H_1D: Exp = Exp {
        title: "Rows = 29; width = 1",
        x_label: "Columns",
        y_label: "Mean",
        shape: None,
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0],
        profile: &[
            110.0, 101.0, 115.0, 106.0, 120.0, 111.0, 102.0, 116.0, 107.0,
        ],
    };
    const STK_H_2D: Exp = Exp {
        title: "Rows = [26, 31]",
        x_label: "Columns",
        y_label: "Profile",
        shape: Some((3, 9)),
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0],
        profile: &[
            32.0, 14.0, 19.0, 24.0, 29.0, 11.0, 16.0, 21.0, 26.0, 232.0, 214.0, 219.0, 224.0,
            229.0, 211.0, 216.0, 221.0, 226.0, 432.0, 414.0, 419.0, 424.0, 429.0, 411.0, 416.0,
            421.0, 426.0,
        ],
    };
    const STK_V_2D: Exp = Exp {
        title: "Columns = 22",
        x_label: "Rows",
        y_label: "Profile",
        shape: Some((3, 7)),
        coords: &[20.0, 23.0, 26.0, 29.0, 32.0, 35.0, 38.0],
        profile: &[
            15.0, 3.0, 14.0, 2.0, 13.0, 1.0, 12.0, 115.0, 103.0, 114.0, 102.0, 113.0, 101.0, 112.0,
            215.0, 203.0, 214.0, 202.0, 213.0, 201.0, 212.0,
        ],
    };
    const STK_LINE_2D: Exp = Exp {
        title: "Rows = 0.962963 * Columns +12.963",
        x_label: "Columns",
        y_label: "Profile",
        shape: Some((3, 10)),
        coords: &[12.5, 14.0, 15.5, 17.0, 18.5, 20.0, 21.5, 23.0, 24.5, 26.0],
        profile: &[
            6.083332538604736,
            8.675926208496094,
            8.18055534362793,
            10.666666030883789,
            15.921295166015625,
            15.212963104248047,
            19.083335876464844,
            6.5555572509765625,
            11.384260177612305,
            10.25,
            106.08334350585938,
            108.6759262084961,
            108.1805648803711,
            110.66667175292969,
            115.92129516601562,
            115.21296691894531,
            119.08332824707031,
            106.55555725097656,
            111.38426208496094,
            110.25,
            206.08334350585938,
            208.67591857910156,
            208.1805419921875,
            210.66665649414062,
            215.92129516601562,
            215.2129669189453,
            219.08334350585938,
            206.55555725097656,
            211.38424682617188,
            210.25,
        ],
    };
    const STK_LINE_1D: Exp = Exp {
        title: "Rows = 0.962963 * Columns +12.963; width = 1",
        x_label: "Columns",
        y_label: "Mean",
        shape: None,
        coords: &[12.5, 14.0, 15.5, 17.0, 18.5, 20.0, 21.5, 23.0, 24.5, 26.0],
        profile: &[
            106.08334350585938,
            108.6759262084961,
            108.1805648803711,
            110.66667175292969,
            115.92129516601562,
            115.21296691894531,
            119.08332824707031,
            106.55555725097656,
            111.38426208496094,
            110.25,
        ],
    };

    fn stack() -> StackItem {
        StackItem {
            data: (0..3)
                .flat_map(|k| (0..63).map(move |n| (k * 100 + (n * 37 % 23)) as f32))
                .collect(),
            shape: [3, 7, 9],
            perspective: StackPerspective::Axis0,
            index: 1,
            origin: (10.0, 20.0),
            scale: (2.0, 3.0),
            colormap: Colormap::viridis(0.0, 300.0),
        }
    }

    #[test]
    fn stack_profiles_match_silx() {
        let st = stack();
        let run = |k, g, w, m, t| {
            let mut r = roi(k, g, w, m);
            r.params.profile_type = t;
            r.compute_stack(&st, &labels())
        };
        let p = ProfileGeometry::Position;
        let (one, two) = (StackProfileDimension::OneD, StackProfileDimension::TwoD);
        check(run(StackHLine, p(29.0), 1, Mean, one), &STK_H_1D);
        check(run(StackHLine, p(29.0), 2, Sum, two), &STK_H_2D);
        check(run(StackVLine, p(22.0), 1, Mean, two), &STK_V_2D);
        let diag = seg((12.5, 25.0), (26.0, 38.0));
        check(run(StackLine, diag, 1, Mean, two), &STK_LINE_2D);
        check(run(StackLine, diag, 1, Mean, one), &STK_LINE_1D);
    }

    const IMG_CROSS_H: Exp = Exp {
        title: "Rows = [26, 31]; width = 2",
        x_label: "Columns",
        y_label: "Sum",
        shape: None,
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0],
        profile: &[
            33.25, 15.25, 20.25, 25.25, 30.25, 12.25, 17.25, 22.25, 27.25,
        ],
    };
    const IMG_CROSS_V: Exp = Exp {
        title: "Columns = [20, 23]; width = 2",
        x_label: "Rows",
        y_label: "Sum",
        shape: None,
        coords: &[20.0, 23.0, 26.0, 29.0, 32.0, 35.0, 38.0],
        profile: &[16.0, 15.5, 15.0, 14.5, 37.0, 13.5, 36.0],
    };

    fn image_manager() -> ProfileManager {
        let mut m = ProfileManager::new();
        m.set_plot(labels(), plot_limits());
        m.set_item(Some(ProfileItem::Image(image())));
        m
    }

    #[test]
    fn an_image_rect_profiles_the_mean_of_its_rows_per_column() {
        let mut m = image_manager();
        // Plot (12,23)-(16,29) is pixels (1,1)-(3,3) of the origin-(10,20),
        // scale-(2,3) image.
        let id = m.add_roi(
            ManagedKind::Roi(ImageRect),
            ManagedGeometry::Segment {
                start: (16.0, 29.0),
                end: (12.0, 23.0),
            },
        );
        let img = image();
        let (cols, mean) = rect_profile_values(
            img.width,
            img.height,
            &img.data,
            (1.0, 3.0, 1.0, 3.0),
            true,
            ProfileMethod::Mean,
        )
        .unwrap();
        let Some(ProfileData::Curve(c)) = m.profile(id) else {
            panic!("a rectangle on an image profiles to a curve");
        };
        let want: Vec<f64> = cols.iter().map(|i| i * 2.0 + 10.0).collect();
        assert_eq!(c.coords, want);
        assert_eq!(c.profile, mean);
        assert_eq!(c.y_label, "Mean");
        m.set_method(id, ProfileMethod::Sum);
        let Some(ProfileData::Curve(c)) = m.profile(id) else {
            panic!("still a curve");
        };
        assert_ne!(c.profile, mean);
    }

    #[test]
    fn single_profile_replaces_the_previous_root_roi() {
        let mut m = image_manager();
        let a = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        let b = m.add_roi(
            ManagedKind::Roi(ImageVLine),
            ManagedGeometry::Position(22.0),
        );
        assert_eq!(m.rois(), vec![b]);
        assert!(m.profile(a).is_none());
        m.set_single_profile(false);
        let c = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert_eq!(m.rois(), vec![b, c]);
    }

    #[test]
    fn a_colormap_change_recolors_the_existing_rois() {
        use crate::core::colormap::ColormapName;
        let mut m = image_manager();
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        assert_eq!(m.color(cross), Some([255, 192, 203, 255]));
        m.set_colormap(Some(&Colormap::new(ColormapName::Viridis, 0.0, 1.0)));
        let want = Some(ColormapName::Viridis.cursor_color());
        assert_eq!(m.color(cross), want);
        for line in m.children(cross) {
            assert_eq!(m.color(line), want);
        }
        m.set_default_color_from_cursor_color(false);
        m.set_colormap(Some(&Colormap::new(ColormapName::Magma, 0.0, 1.0)));
        assert_eq!(m.color(cross), want);
    }

    #[test]
    fn setting_the_item_recolors_the_rois_from_it() {
        use crate::core::colormap::ColormapName;
        let mut m = image_manager();
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        // silx `setPlotItem` -> `_updateRoiColors`: a stack takes its own
        // colormap's cursor colour, no item gives pink.
        let mut st = stack();
        st.colormap = Colormap::new(ColormapName::Magma, 0.0, 1.0);
        m.set_item(Some(ProfileItem::Stack(st)));
        assert_eq!(m.color(cross), Some(ColormapName::Magma.cursor_color()));
        m.set_item(None);
        assert_eq!(m.color(cross), Some([255, 192, 203, 255]));
    }

    #[test]
    fn a_colormap_without_a_name_keeps_the_pink_default() {
        let mut m = image_manager();
        let lut = vec![[0, 0, 0, 255], [10, 20, 30, 255], [255, 255, 255, 255]];
        let custom = Colormap::from_colors(&lut, 0.0, 1.0).unwrap();
        assert_eq!(custom.name(), None);
        m.set_colormap(Some(&custom));
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        assert_eq!(m.color(cross), Some([255, 192, 203, 255]));
    }

    #[test]
    fn a_cross_profiles_through_its_two_lines_at_one_position() {
        let mut m = image_manager();
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        m.set_line_width(cross, 2);
        m.set_method(cross, Sum);
        let [h, v] = m.children(cross)[..] else {
            panic!("a cross has two lines");
        };
        check(m.profile(h).cloned(), &IMG_CROSS_H);
        check(m.profile(v).cloned(), &IMG_CROSS_V);
        // Moving a line moves the cross, and the other line follows.
        m.set_geometry(h, ManagedGeometry::Position(33.5));
        assert_eq!(m.geometry(v), Some(ManagedGeometry::Position(22.0)));
        assert_eq!(m.geometry(cross), Some(ManagedGeometry::Cross(22.0, 33.5)));
        m.set_geometry(cross, ManagedGeometry::Cross(15.0, 29.0));
        assert_eq!(m.geometry(v), Some(ManagedGeometry::Position(15.0)));
        assert_eq!(m.geometry(h), Some(ManagedGeometry::Position(29.0)));
    }

    #[test]
    fn removing_a_cross_line_removes_the_cross_and_releases_the_other() {
        let mut m = image_manager();
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        m.set_line_width(cross, 3);
        let [h, v] = m.children(cross)[..] else {
            panic!("a cross has two lines");
        };
        m.remove_roi(h);
        assert_eq!(m.rois(), vec![v]);
        assert_eq!(m.focus_proxy(v), None);
        assert_eq!(m.geometry(v), Some(ManagedGeometry::Position(22.0)));
        assert_eq!(m.params(v).map(|p| p.line_width), Some(3));
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        m.remove_roi(cross);
        assert!(m.rois().is_empty());
    }

    #[test]
    fn an_roi_on_the_wrong_kind_of_item_is_incompatible_and_cleared() {
        let mut m = image_manager();
        let id = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert!(m.profile(id).is_some());
        m.set_item(Some(ProfileItem::Scatter(scatter())));
        assert!(m.is_incompatible(id));
        assert!(m.profile(id).is_none());
        m.set_item(Some(ProfileItem::Image(image())));
        assert!(!m.is_incompatible(id) && m.profile(id).is_some());
    }

    #[test]
    fn profiles_follow_the_item_and_the_plot_limits() {
        let mut m = ProfileManager::new();
        m.set_plot(labels(), plot_limits());
        m.set_item(Some(ProfileItem::Scatter(scatter())));
        let id = m.add_roi(
            ManagedKind::Roi(ScatterHLine),
            ManagedGeometry::Position(4.0),
        );
        m.set_n_points(id, 7).unwrap();
        check(m.profile(id).cloned(), &SC_H);
        let mut wider = plot_limits();
        wider.x = (0.0, 20.0);
        m.set_plot(labels(), wider);
        let Some(ProfileData::Curve(c)) = m.profile(id) else {
            panic!("no profile");
        };
        assert_eq!(c.title, "Rows = 4; Columns = [0, 20]");
    }

    #[test]
    fn setting_the_same_item_again_recomputes_nothing_but_item_changed_does() {
        // silx `setPlotItem` returns early for the item it already has;
        // an item that changed in place still refreshes every profile.
        let mut m = image_manager();
        let id = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        m.entry_mut(id).expect("added").data = None;
        m.set_item(Some(ProfileItem::Image(image())));
        assert!(m.profile(id).is_none(), "same item: no recompute");
        m.item_changed(ProfileItem::Image(image()));
        assert!(m.profile(id).is_some(), "item changed: recompute");
    }

    #[test]
    fn a_line_width_below_one_is_kept_and_profiles_as_one_pixel() {
        // silx `setProfileLineWidth` stores the value as given (run at width 0:
        // `getProfileLineWidth()` is 0, the title reads "width = 0"); only
        // `createProfile` uses `max(1, width)`.
        let mut m = image_manager();
        let a = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        let one = m.profile(a).cloned();
        m.set_line_width(a, 0);
        assert_eq!(m.params(a).map(|p| p.line_width), Some(0));
        let zero = m.profile(a).cloned();
        let (Some(ProfileData::Curve(one)), Some(ProfileData::Curve(zero))) = (one, zero) else {
            panic!("no curve profile");
        };
        assert_eq!(zero.profile, one.profile);
        assert_eq!(zero.title, one.title.replace("width = 1", "width = 0"));
        let b = m.add_interactive_roi(
            ManagedKind::Roi(ImageVLine),
            ManagedGeometry::Position(22.0),
        );
        assert_eq!(m.params(b).map(|p| p.line_width), Some(0));
    }

    #[test]
    fn a_roi_added_in_code_keeps_the_default_parameters() {
        // silx restores the stored parameters on `sigInteractiveRoiCreated` only.
        let mut m = ProfileManager::new();
        let a = m.add_roi(
            ManagedKind::Roi(ProfileRoiKind::ImageHLine),
            ManagedGeometry::Position(1.0),
        );
        m.set_method(a, ProfileMethod::Sum);
        m.set_line_width(a, 4);
        let b = m.add_roi(
            ManagedKind::Roi(ProfileRoiKind::ImageVLine),
            ManagedGeometry::Position(2.0),
        );
        assert_eq!(m.params(b), Some(ProfileParams::default()));
    }

    #[test]
    fn each_roi_class_remembers_and_restores_only_its_own_parameters() {
        // silx `_StoreLastParamBehavior`: image ROIs keep method and width,
        // stack ROIs also the profile type, scatter ROIs only npoints; slice
        // ROIs keep nothing.
        use ProfileRoiKind::*;
        let mut m = ProfileManager::new();
        let a = m.add_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(1.0));
        m.set_method(a, Sum);
        m.set_line_width(a, 4);
        m.set_n_points(a, 33).unwrap();
        m.set_profile_type(a, StackProfileDimension::TwoD);
        let b = m.add_interactive_roi(ManagedKind::Roi(ImageVLine), ManagedGeometry::Position(2.0));
        assert_eq!(
            m.params(b),
            Some(ProfileParams {
                method: Sum,
                line_width: 4,
                ..ProfileParams::default()
            })
        );
        // A stack ROI takes the shared method and width, and keeps the type it
        // is given itself.
        let c = m.add_interactive_roi(ManagedKind::Roi(StackHLine), ManagedGeometry::Position(1.0));
        assert_eq!(
            m.params(c),
            Some(ProfileParams {
                method: Sum,
                line_width: 4,
                ..ProfileParams::default()
            })
        );
        m.set_profile_type(c, StackProfileDimension::TwoD);
        let d = m.add_interactive_roi(ManagedKind::StackCross, ManagedGeometry::Cross(1.0, 1.0));
        assert_eq!(
            m.params(d).map(|p| p.profile_type),
            Some(StackProfileDimension::TwoD)
        );
        // A scatter ROI takes only npoints.
        let e = m.add_roi(
            ManagedKind::Roi(ScatterHLine),
            ManagedGeometry::Position(1.0),
        );
        m.set_n_points(e, 77).unwrap();
        let f = m.add_interactive_roi(
            ManagedKind::Roi(ScatterVLine),
            ManagedGeometry::Position(1.0),
        );
        assert_eq!(
            m.params(f),
            Some(ProfileParams {
                n_points: 77,
                ..ProfileParams::default()
            })
        );
        // An image ROI does not take npoints; a slice ROI takes nothing.
        let g = m.add_interactive_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(1.0));
        assert_eq!(m.params(g).map(|p| p.n_points), Some(1024));
        let h = m.add_interactive_roi(
            ManagedKind::Roi(ScatterSliceH),
            ManagedGeometry::Position(1.0),
        );
        assert_eq!(m.params(h), Some(ProfileParams::default()));
    }

    #[test]
    fn without_the_cursor_colour_a_new_roi_keeps_silx_roi_default_red() {
        // silx `_updateRoiColor` returns early when the cursor colour is off, so
        // the ROI keeps `RegionOfInterest._color = rgba("red")`.
        let mut m = image_manager();
        m.set_default_color_from_cursor_color(false);
        let a = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert_eq!(m.color(a), Some([255, 0, 0, 255]));
    }

    #[test]
    fn roi_names_follow_silx_profile_roi_and_cross_lines() {
        // silx `ProfileRoiMixIn.__init__` names every profile ROI "Profile";
        // `_createSubRois` blanks the cross lines' names, and a surviving line
        // takes the cross's name back (`__releaseLine`).
        let mut m = image_manager();
        let line = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert_eq!(m.name(line), Some("Profile"));
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        assert_eq!(m.name(cross), Some("Profile"));
        let [h, v] = m.children(cross)[..] else {
            panic!("a cross has two lines");
        };
        assert_eq!(m.name(h), Some(""));
        assert_eq!(m.name(v), Some(""));
        m.remove_roi(h);
        assert_eq!(m.name(v), Some("Profile"));
    }

    #[test]
    fn only_the_most_recently_added_roi_feeds_the_remembered_parameters() {
        // silx `_StoreLastParamBehavior.setProfileRoi` spies one root ROI at a
        // time, the last one added.
        let mut m = image_manager();
        m.set_single_profile(false);
        let a = m.add_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(1.0));
        let b = m.add_interactive_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(2.0));
        m.set_line_width(a, 5);
        let c = m.add_interactive_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(3.0));
        assert_eq!(m.params(c).map(|p| p.line_width), Some(1));
        m.set_line_width(c, 3);
        m.set_line_width(b, 7);
        let d = m.add_interactive_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(4.0));
        assert_eq!(m.params(d).map(|p| p.line_width), Some(3));
    }

    /// An edit remembers the ROI's other parameters too, as they are, not as
    /// last edited on another ROI.
    #[test]
    fn an_edit_remembers_every_parameter_of_the_roi() {
        let mut m = image_manager();
        let a = m.add_interactive_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(1.0));
        m.set_line_width(a, 5);
        // Added in code, so it keeps the defaults: width 1.
        let b = m.add_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(2.0));
        m.set_method(b, ProfileMethod::Sum);
        let c = m.add_interactive_roi(ManagedKind::Roi(ImageHLine), ManagedGeometry::Position(3.0));
        assert_eq!(
            m.params(c).map(|p| (p.method, p.line_width)),
            Some((ProfileMethod::Sum, 1))
        );
    }

    #[test]
    fn fewer_than_one_point_is_rejected() {
        let mut m = image_manager();
        let a = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert_eq!(m.set_n_points(a, 0), Err(UnsupportedNPoints(0)));
        assert_eq!(m.params(a).map(|p| p.n_points), Some(1024));
    }

    #[test]
    fn new_rois_take_the_cursor_colour_of_the_item_colormap() {
        use crate::core::colormap::ColormapName;
        let mut m = image_manager();
        let a = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert_eq!(m.color(a), Some([255, 192, 203, 255]));
        m.set_colormap(Some(&Colormap::new(ColormapName::Magma, 0.0, 1.0)));
        let b = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert_eq!(m.color(b), Some([0, 255, 0, 255]));
    }

    #[test]
    fn each_cross_line_and_each_2d_profile_gets_its_own_window() {
        let mut m = image_manager();
        let cross = m.add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
        let [h, v] = m.children(cross)[..] else {
            panic!("a cross has two lines");
        };
        let want = wanted_windows(&m, None);
        assert!(
            wanted_windows(&m, Some(cross)).is_empty(),
            "the ROI an embedded view shows takes no window, nor do its lines"
        );
        assert_eq!(
            want.into_iter().collect::<Vec<_>>(),
            vec![(h, WindowKind::Curve), (v, WindowKind::Curve)]
        );
        m.set_item(Some(ProfileItem::Stack(stack())));
        m.remove_roi(cross);
        let id = m.add_roi(
            ManagedKind::Roi(StackHLine),
            ManagedGeometry::Position(29.0),
        );
        m.set_profile_type(id, StackProfileDimension::TwoD);
        assert_eq!(wanted_windows(&m, None).get(&id), Some(&WindowKind::Image));
        m.set_profile_type(id, StackProfileDimension::OneD);
        assert_eq!(wanted_windows(&m, None).get(&id), Some(&WindowKind::Curve));
        m.set_item(None);
        assert!(wanted_windows(&m, None).is_empty());
    }

    #[test]
    fn image_rois_profile_the_current_frame_of_a_stack_and_stack_rois_reject_an_image() {
        // silx: `ImageStack` is an `ImageBase`, so the image ROIs accept it;
        // the stack ROIs need an `ImageStack`.
        let mut m = ProfileManager::new();
        m.set_plot(labels(), plot_limits());
        m.set_item(Some(ProfileItem::Stack(stack())));
        let id = m.add_roi(
            ManagedKind::Roi(ImageHLine),
            ManagedGeometry::Position(29.0),
        );
        assert!(!m.is_incompatible(id));
        check(m.profile(id).cloned(), &STK_H_1D);
        m.set_item(Some(ProfileItem::Image(image())));
        let st = m.add_roi(
            ManagedKind::Roi(StackHLine),
            ManagedGeometry::Position(29.0),
        );
        assert!(m.is_incompatible(st) && m.profile(st).is_none());
    }

    const RGBA_H: RgbaExp = RgbaExp {
        title: "Rows = [26, 31]; width = 2",
        x_label: "Columns",
        y_label: "Mean",
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0],
        profile: &[
            16.905324935913086,
            24.992597579956055,
            34.405364990234375,
            45.14361572265625,
            57.207366943359375,
            70.59660339355469,
        ],
        r: &[17.5, 30.5, 43.5, 56.5, 69.5, 82.5],
        g: &[46.5, 59.5, 72.5, 85.5, 98.5, 111.5],
        b: &[75.5, 88.5, 101.5, 114.5, 127.5, 140.5],
        a: Some(&[104.5, 117.5, 130.5, 143.5, 156.5, 169.5]),
    };
    const RGBA_LINE: RgbaExp = RgbaExp {
        title: "Rows = 1 * Columns +11; width = 1",
        x_label: "Columns",
        y_label: "Sum",
        coords: &[
            11.0,
            12.428571701049805,
            13.857142448425293,
            15.285714149475098,
            16.714284896850586,
            18.14285659790039,
            19.571428298950195,
            21.0,
        ],
        profile: &[
            8.601905822753906,
            14.969465255737305,
            22.436368942260742,
            31.0941219329834,
            41.02228546142578,
            52.34894561767578,
            64.73834991455078,
            78.35520935058594,
        ],
        r: &[
            1.1666667461395264,
            13.785715103149414,
            26.404762268066406,
            39.02381134033203,
            51.642860412597656,
            64.26190948486328,
            76.8809585571289,
            89.5,
        ],
        g: &[
            30.16666603088379,
            42.78571319580078,
            55.404762268066406,
            68.0238037109375,
            80.64285278320312,
            93.26190948486328,
            105.88094329833984,
            118.5,
        ],
        b: &[
            59.166664123535156,
            71.78571319580078,
            84.4047622680664,
            97.0238037109375,
            109.64285278320312,
            122.26190948486328,
            134.88096618652344,
            147.5,
        ],
        a: Some(&[
            88.16666412353516,
            100.78571319580078,
            113.4047622680664,
            126.0238037109375,
            138.64285278320312,
            151.2619171142578,
            163.88096618652344,
            176.5,
        ]),
    };
    const RGB_H: RgbaExp = RgbaExp {
        title: "Rows = [26, 31]; width = 2",
        x_label: "Columns",
        y_label: "Mean",
        coords: &[10.0, 12.0, 14.0, 16.0, 18.0, 20.0],
        profile: &[
            41.13500213623047,
            54.1349983215332,
            67.13500213623047,
            80.13499450683594,
            93.13500213623047,
            106.13499450683594,
        ],
        r: &[17.5, 30.5, 43.5, 56.5, 69.5, 82.5],
        g: &[46.5, 59.5, 72.5, 85.5, 98.5, 111.5],
        b: &[75.5, 88.5, 101.5, 114.5, 127.5, 140.5],
        a: None,
    };
    const RGB_LINE: RgbaExp = RgbaExp {
        title: "Rows = 1 * Columns +11; width = 1",
        x_label: "Columns",
        y_label: "Sum",
        coords: &[
            11.0,
            12.428571701049805,
            13.857142448425293,
            15.285714149475098,
            16.714284896850586,
            18.14285659790039,
            19.571428298950195,
            21.0,
        ],
        profile: &[
            24.801666259765625,
            37.42071533203125,
            50.03976821899414,
            62.658809661865234,
            75.27786254882812,
            87.89691162109375,
            100.51596069335938,
            113.13499450683594,
        ],
        r: &[
            1.1666667461395264,
            13.785715103149414,
            26.404762268066406,
            39.02381134033203,
            51.642860412597656,
            64.26190948486328,
            76.8809585571289,
            89.5,
        ],
        g: &[
            30.16666603088379,
            42.78571319580078,
            55.404762268066406,
            68.0238037109375,
            80.64285278320312,
            93.26190948486328,
            105.88094329833984,
            118.5,
        ],
        b: &[
            59.166664123535156,
            71.78571319580078,
            84.4047622680664,
            97.0238037109375,
            109.64285278320312,
            122.26190948486328,
            134.88096618652344,
            147.5,
        ],
        a: None,
    };

    struct RgbaExp {
        title: &'static str,
        x_label: &'static str,
        y_label: &'static str,
        coords: &'static [f64],
        profile: &'static [f64],
        r: &'static [f64],
        g: &'static [f64],
        b: &'static [f64],
        a: Option<&'static [f64]>,
    }

    fn rgba_image(channels: usize) -> ImageItem {
        let px: Vec<u8> = (0..5)
            .flat_map(|i| {
                (0..6).flat_map(move |j| {
                    (0..channels).map(move |c| ((i * 7 + j * 13 + c * 29) % 256) as u8)
                })
            })
            .collect();
        ImageItem::from_rgba(6, 5, &px, channels, (10.0, 20.0), (2.0, 3.0)).unwrap()
    }

    fn check_rgba(got: Option<ProfileData>, exp: &RgbaExp) {
        let Some(ProfileData::Rgba(r)) = got else {
            panic!("no rgba profile");
        };
        assert_eq!(r.curve.title, exp.title);
        assert_eq!(r.curve.x_label, exp.x_label);
        assert_eq!(r.curve.y_label, exp.y_label);
        close(&r.curve.coords, exp.coords, "coords");
        close(&r.curve.profile, exp.profile, "luminosity");
        close(&r.r, exp.r, "r");
        close(&r.g, exp.g, "g");
        close(&r.b, exp.b, "b");
        match (&r.a, exp.a) {
            (Some(a), Some(e)) => close(a, e, "a"),
            (None, None) => {}
            _ => panic!("alpha presence differs from silx"),
        }
    }

    #[test]
    fn rgba_image_profiles_have_luminosity_and_channels_as_silx() {
        let (rgba, rgb) = (rgba_image(4), rgba_image(3));
        let h = roi(ImageHLine, ProfileGeometry::Position(31.0), 2, Mean);
        let line = roi(ImageLine, seg((11.0, 22.0), (21.0, 32.0)), 1, Sum);
        check_rgba(h.compute_image(&rgba, &labels()), &RGBA_H);
        check_rgba(line.compute_image(&rgba, &labels()), &RGBA_LINE);
        check_rgba(h.compute_image(&rgb, &labels()), &RGB_H);
        check_rgba(line.compute_image(&rgb, &labels()), &RGB_LINE);
    }

    #[test]
    fn a_2d_stack_profile_carries_the_stack_colormap() {
        let mut st = stack();
        st.colormap = Colormap::viridis(0.0, 300.0);
        let mut r = roi(StackHLine, ProfileGeometry::Position(29.0), 1, Mean);
        r.params.profile_type = StackProfileDimension::TwoD;
        let Some(ProfileData::Image(i)) = r.compute_stack(&st, &labels()) else {
            panic!("no image profile");
        };
        assert_eq!(i.colormap, st.colormap);
    }

    #[test]
    fn image_aligned_lines_match_silx() {
        let img = image();
        let p = ProfileGeometry::Position;
        check(
            roi(ImageHLine, p(29.0), 1, Mean).compute_image(&img, &labels()),
            &IMG_H_W1_MEAN,
        );
        check(
            roi(ImageHLine, p(33.5), 3, Sum).compute_image(&img, &labels()),
            &IMG_H_W3_SUM,
        );
        check(
            roi(ImageVLine, p(22.0), 1, Mean).compute_image(&img, &labels()),
            &IMG_V_W1_MEAN,
        );
        check(
            roi(ImageVLine, p(15.0), 2, Sum).compute_image(&img, &labels()),
            &IMG_V_W2_SUM,
        );
    }

    #[test]
    fn image_free_lines_match_silx() {
        let img = image();
        let run = |a, b, w, m| roi(ImageLine, seg(a, b), w, m).compute_image(&img, &labels());
        check(
            run((12.5, 25.0), (26.0, 38.0), 1, Mean),
            &IMG_LINE_DIAG_W1_MEAN,
        );
        check(
            run((26.0, 38.0), (12.5, 25.0), 2, Sum),
            &IMG_LINE_DIAG_W2_SUM,
        );
        check(
            run((12.0, 26.0), (24.0, 26.0), 1, Mean),
            &IMG_LINE_ROW_W1_MEAN,
        );
        check(
            run((15.0, 22.0), (15.0, 36.0), 3, Mean),
            &IMG_LINE_COL_W3_MEAN,
        );
    }

    #[test]
    fn image_directed_line_matches_silx() {
        let img = image();
        let run =
            |a, b, w, m| roi(ImageDirectedLine, seg(a, b), w, m).compute_image(&img, &labels());
        check(
            run((12.5, 25.0), (26.0, 38.0), 1, Mean),
            &IMG_DIRECTED_W1_MEAN,
        );
        check(
            run((26.0, 38.0), (12.5, 25.0), 2, Sum),
            &IMG_DIRECTED_W2_SUM,
        );
    }
}
