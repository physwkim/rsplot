//! Port of silx `plot/tools/profile` (`manager.py`, `rois.py`, `core.py`,
//! `editors.py`): the profile ROIs, what each computes from a plot item, and
//! the manager that owns the ROI list and a profile window per ROI.
//!
//! The model is plain data: a host feeds it the active item and the plot axis
//! labels/limits and reads back [`ProfileData`] per ROI. The profile maths are
//! the ones in [`crate::widget::high_level`] (`aligned_profile_values`,
//! `free_line_profile`, `line_profile_band`, ...); this module adds silx's
//! origin/scale handling, titles and labels around them.

use crate::widget::high_level::{
    ProfileMethod, aligned_profile_values, free_line_profile, line_profile_band,
};
use crate::widget::profile_window::{
    aligned_band, format_g, line_profile_desc_in, line_title_template, method_label, relabel,
};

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
}

impl Default for ProfileParams {
    fn default() -> Self {
        Self {
            method: ProfileMethod::Mean,
            line_width: 1,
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
            let (y_min, y_max) = (lo as f64 * sy + oy, (hi + 1) as f64 * sy + oy - 1.0);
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
            let (x_min, x_max) = (lo as f64 * sx + ox, (hi + 1) as f64 * sx + ox - 1.0);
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

impl ProfileRoi {
    /// silx `_DefaultImageProfileRoiMixIn.computeProfile` /
    /// `ProfileImageDirectedLineROI.computeProfile`.
    pub fn compute_image(&self, img: &ImageItem, labels: &AxisLabels) -> Option<ProfileData> {
        let ProfileParams { method, line_width } = self.params;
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
            _ => None,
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
        let Some(ProfileData::Curve(c)) = got else {
            panic!("no curve profile");
        };
        assert_eq!(exp.shape, None, "a curve has no 2D shape");
        assert_eq!(c.title, exp.title);
        assert_eq!(c.x_label, exp.x_label);
        assert_eq!(c.y_label, exp.y_label);
        close(&c.coords, exp.coords, "coords");
        close(&c.profile, exp.profile, "profile");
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
