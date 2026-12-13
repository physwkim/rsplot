//! Plot I/O actions, mirroring silx `silx.gui.plot.actions.io`.
//!
//! The figure-save (PNG) and data-save (CSV) behaviors here mirror silx
//! `SaveAction` (`actions/io.py`). The load-bearing logic — mapping a chosen
//! file extension to a [`SaveTarget`] and serializing a curve's `(x, y)` to CSV
//! — is pure and unit-tested; the native `rfd` file dialog and the GPU figure
//! readback are thin untestable shims around it.

#[cfg(not(target_arch = "wasm32"))]
use std::borrow::Cow;
use std::path::Path;

use crate::core::items::ErrorBars;
use crate::render::save::SaveFormat;

/// Digits after the decimal point in the CSV float format: 18, matching silx
/// `SaveAction`'s `","`-CSV filter `fmt="%.18e"` (itself `numpy.savetxt`'s
/// default). See [`format_csv_float`].
const CSV_FLOAT_PRECISION: usize = 18;

/// The kind of data a save filter writes (silx `SaveAction` `dataKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    All,
    Curve,
    Curves,
    Image,
    Scatter,
}

impl FilterKind {
    const COUNT: usize = 5;

    fn index(self) -> usize {
        self as usize
    }
}

/// silx `NEXUS_HDF5_EXT` (io/utils.py:54), without the dot.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const NEXUS_HDF5_EXT: &[&str] = &["h5", "nx5", "nxs", "hdf", "hdf5", "cxi"];

/// What a built-in save filter writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinFilter {
    /// The figure as a raster or vector image.
    Figure(SaveFormat),
    /// The active curve or image as a data file.
    Data,
    /// The active curve or image as an NXdata group.
    #[cfg(not(target_arch = "wasm32"))]
    NxData,
}

/// The built-in name filters, in dialog order: the single table of which
/// extension saves what, read by the dialog ([`FileFilters::dialog_filters`])
/// and by `PlotWidget::save_to_path` ([`FileFilters::builtin_for_extension`]).
const BUILTIN_FILTERS: &[(&str, &[&str], BuiltinFilter)] = &[
    (
        "View Snapshot as PNG (*.png)",
        &["png"],
        BuiltinFilter::Figure(SaveFormat::Png),
    ),
    (
        "PPM figure",
        &["ppm"],
        BuiltinFilter::Figure(SaveFormat::Ppm),
    ),
    (
        "Plot Snapshot as SVG (*.svg)",
        &["svg"],
        BuiltinFilter::Figure(SaveFormat::Svg),
    ),
    (
        "TIFF figure",
        &["tif", "tiff"],
        BuiltinFilter::Figure(SaveFormat::Tiff),
    ),
    (
        "JPEG figure",
        &["jpg", "jpeg"],
        BuiltinFilter::Figure(SaveFormat::Jpeg),
    ),
    (
        "EPS figure",
        &["eps"],
        BuiltinFilter::Figure(SaveFormat::Eps),
    ),
    ("PS figure", &["ps"], BuiltinFilter::Figure(SaveFormat::Ps)),
    (
        "PDF figure",
        &["pdf"],
        BuiltinFilter::Figure(SaveFormat::Pdf),
    ),
    (
        "Curve or image data",
        &["csv", "txt", "dat", "npy", "edf"],
        BuiltinFilter::Data,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    ("NXdata (HDF5)", NEXUS_HDF5_EXT, BuiltinFilter::NxData),
];

/// What a silx default name filter writes (`SaveAction.DEFAULT_*_FILTERS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultFilter {
    /// The active curve in a text, SpecFile or NumPy format.
    Curve(CurveFormat),
    #[cfg(not(target_arch = "wasm32"))]
    CurveNxData,
    /// Every curve as one scan of a SpecFile (`DEFAULT_ALL_CURVES_FILTERS`).
    AllCurvesSpec,
    /// The active image as text.
    ImageText(ImageTextFormat),
    ImageEdf,
    ImageTiff,
    ImageNpy,
    ImagePng,
    #[cfg(not(target_arch = "wasm32"))]
    ImageNxData,
    #[cfg(not(target_arch = "wasm32"))]
    ScatterNxData,
}

/// silx's default name filters in dialog order (io.py:100-161), the single
/// table behind [`default_filters`] and `PlotWidget::save_with_filter`.
const DEFAULT_FILTERS: &[(FilterKind, &str, DefaultFilter)] = &[
    (
        FilterKind::Curve,
        "Curve as Raw ASCII (*.txt)",
        DefaultFilter::Curve(CurveFormat::Txt),
    ),
    (
        FilterKind::Curve,
        "Curve as \";\"-separated CSV (*.csv)",
        DefaultFilter::Curve(CurveFormat::Csv(';')),
    ),
    (
        FilterKind::Curve,
        "Curve as \",\"-separated CSV (*.csv)",
        DefaultFilter::Curve(CurveFormat::Csv(',')),
    ),
    (
        FilterKind::Curve,
        "Curve as tab-separated CSV (*.csv)",
        DefaultFilter::Curve(CurveFormat::Csv('\t')),
    ),
    (
        FilterKind::Curve,
        "Curve as OMNIC CSV (*.csv)",
        DefaultFilter::Curve(CurveFormat::CsvNoHeader),
    ),
    (
        FilterKind::Curve,
        "Curve as SpecFile (*.dat)",
        DefaultFilter::Curve(CurveFormat::Spec),
    ),
    (
        FilterKind::Curve,
        "Curve as NumPy binary file (*.npy)",
        DefaultFilter::Curve(CurveFormat::Npy),
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        FilterKind::Curve,
        "Curve as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)",
        DefaultFilter::CurveNxData,
    ),
    (
        FilterKind::Curves,
        "All curves as SpecFile (*.dat)",
        DefaultFilter::AllCurvesSpec,
    ),
    (
        FilterKind::Image,
        "Image data as TIFF (*.tif)",
        DefaultFilter::ImageTiff,
    ),
    (
        FilterKind::Image,
        "Image data as EDF (*.edf)",
        DefaultFilter::ImageEdf,
    ),
    (
        FilterKind::Image,
        "Image data as NumPy binary file (*.npy)",
        DefaultFilter::ImageNpy,
    ),
    (
        FilterKind::Image,
        "Image data as ASCII (*.dat)",
        DefaultFilter::ImageText(ImageTextFormat::Ascii),
    ),
    (
        FilterKind::Image,
        "Image data as ,-separated CSV (*.csv)",
        DefaultFilter::ImageText(ImageTextFormat::CsvComma),
    ),
    (
        FilterKind::Image,
        "Image data as ;-separated CSV (*.csv)",
        DefaultFilter::ImageText(ImageTextFormat::CsvSemicolon),
    ),
    (
        FilterKind::Image,
        "Image data as tab-separated CSV (*.csv)",
        DefaultFilter::ImageText(ImageTextFormat::CsvTab),
    ),
    (
        FilterKind::Image,
        "Image as PNG (*.png)",
        DefaultFilter::ImagePng,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        FilterKind::Image,
        "Image as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)",
        DefaultFilter::ImageNxData,
    ),
    #[cfg(not(target_arch = "wasm32"))]
    (
        FilterKind::Scatter,
        "Scatter as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)",
        DefaultFilter::ScatterNxData,
    ),
];

/// silx's default name filters of `kind`, in order.
pub fn default_filters(kind: FilterKind) -> impl Iterator<Item = (&'static str, DefaultFilter)> {
    DEFAULT_FILTERS
        .iter()
        .filter(move |(k, _, _)| *k == kind)
        .map(|(_, name, filter)| (*name, *filter))
}

/// The default filter named `name_filter`, if it is one of silx's.
pub fn default_filter_named(name_filter: &str) -> Option<DefaultFilter> {
    DEFAULT_FILTERS
        .iter()
        .find(|(_, name, _)| *name == name_filter)
        .map(|(_, _, filter)| *filter)
}

/// Saves the plot to `path` for the chosen name filter; `true` on success
/// (silx `func(plot, filename, nameFilter)`).
pub type SaveFunc = std::rc::Rc<dyn Fn(&Path, &str) -> bool>;

/// The name filters of the save dialog, per kind of data and in dialog order
/// (silx `SaveAction._filters`, `setFileFilter`, `getFileFilters`).
#[derive(Clone, Default)]
pub struct FileFilters {
    filters: [Vec<(String, SaveFunc)>; FilterKind::COUNT],
    append: Vec<String>,
}

impl FileFilters {
    /// Add or replace `name_filter` for `kind` (silx `setFileFilter`). A
    /// replaced filter keeps its place unless `index` moves it; a negative
    /// `index` counts from the end and one past the end leaves it where it is.
    /// `append_to_file` marks filters that add to an existing file, which the
    /// dialog must not ask to overwrite.
    pub fn set_file_filter(
        &mut self,
        kind: FilterKind,
        name_filter: &str,
        func: SaveFunc,
        index: Option<i64>,
        append_to_file: bool,
    ) {
        if append_to_file {
            self.append.push(name_filter.to_owned());
        }
        let list = &mut self.filters[kind.index()];
        match list.iter_mut().find(|(n, _)| n == name_filter) {
            Some(entry) => entry.1 = func,
            None => list.push((name_filter.to_owned(), func)),
        }
        let Some(index) = index else {
            return;
        };
        let len = list.len() as i64;
        let index = if index < 0 {
            (len + index).max(0)
        } else {
            index
        };
        if index >= len {
            return;
        }
        let at = list.iter().position(|(n, _)| n == name_filter).unwrap();
        let entry = list.remove(at);
        list.insert(index as usize, entry);
    }

    /// The name filters of `kind` with their functions, in order (silx
    /// `getFileFilters`).
    pub fn file_filters(&self, kind: FilterKind) -> &[(String, SaveFunc)] {
        &self.filters[kind.index()]
    }

    /// The filters a dialog offers for `kinds`, in silx's order (one list per
    /// kind, later kinds replacing a same-named earlier filter in place), each
    /// with the extensions its `(*.ext ...)` suffix names, for `rfd`'s
    /// `add_filter`.
    pub fn dialog_filters(&self, kinds: &[FilterKind]) -> Vec<(String, Vec<String>)> {
        let mut names: Vec<&str> = Vec::new();
        let figures = BUILTIN_FILTERS
            .iter()
            .filter(|(_, _, filter)| matches!(filter, BuiltinFilter::Figure(_)))
            .map(|(name, exts, _)| {
                (
                    (*name).to_owned(),
                    exts.iter().map(|e| (*e).to_owned()).collect(),
                )
            });
        for kind in kinds {
            let defaults = default_filters(*kind).map(|(name, _)| name);
            let registered = self.file_filters(*kind).iter().map(|(n, _)| n.as_str());
            for name in defaults.chain(registered) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        figures
            .chain(
                names
                    .into_iter()
                    .map(|n| (n.to_owned(), filter_extensions(n))),
            )
            .collect()
    }

    /// The figure format of the built-in filter named `name`.
    pub fn figure_format_named(name: &str) -> Option<SaveFormat> {
        BUILTIN_FILTERS
            .iter()
            .find_map(|(n, _, filter)| match filter {
                BuiltinFilter::Figure(format) if *n == name => Some(*format),
                _ => None,
            })
    }

    /// The built-in filter that saves files with extension `ext`
    /// (case-insensitive, no dot), `None` when no built-in claims it.
    pub fn builtin_for_extension(ext: &str) -> Option<BuiltinFilter> {
        BUILTIN_FILTERS
            .iter()
            .find(|(_, exts, _)| exts.iter().any(|e| e.eq_ignore_ascii_case(ext)))
            .map(|(_, _, filter)| *filter)
    }

    /// Save to `path` with the function registered for `name_filter` under
    /// `kinds` (the last kind listing it wins, as in silx's merged dict);
    /// `None` when no such filter is registered.
    pub fn save(&self, kinds: &[FilterKind], name_filter: &str, path: &Path) -> Option<bool> {
        kinds
            .iter()
            .rev()
            .flat_map(|k| self.file_filters(*k))
            .find(|(n, _)| n == name_filter)
            .map(|(_, f)| f(path, name_filter))
    }

    /// Whether saving with `name_filter` appends to the chosen file.
    pub fn appends_to_file(&self, name_filter: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let nxdata = matches!(
            default_filter_named(name_filter),
            Some(
                DefaultFilter::CurveNxData
                    | DefaultFilter::ImageNxData
                    | DefaultFilter::ScatterNxData
            )
        );
        #[cfg(target_arch = "wasm32")]
        let nxdata = false;
        self.append.iter().any(|n| n == name_filter) || nxdata
    }
}

/// The extensions of a Qt name filter such as `"Curve data (*.csv *.txt)"`.
fn filter_extensions(name_filter: &str) -> Vec<String> {
    let inner = name_filter
        .rfind('(')
        .map_or("", |i| name_filter[i + 1..].trim_end_matches(')'));
    inner
        .split_whitespace()
        .filter_map(|w| w.strip_prefix("*."))
        .map(str::to_owned)
        .collect()
}

/// What a chosen save path resolves to, mirroring silx `SaveAction` splitting
/// its name-filters into figure snapshots and curve-data exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveTarget {
    /// Save the figure as a raster image in the given [`SaveFormat`] (silx
    /// `SNAPSHOT_FILTER_*`). The GPU figure readback is the untestable shim.
    Figure(SaveFormat),
    /// Save the active curve's `(x, y)` data as CSV (silx `","`-separated
    /// `DEFAULT_CURVE_FILTERS` CSV).
    CurveCsv,
}

impl SaveTarget {
    /// Resolve a file extension (case-insensitive, no leading dot) to a save
    /// target. `csv` saves curve data; the extensions recognized by
    /// [`SaveFormat::from_extension`] (`png`, `ppm`, `svg`, `tif`/`tiff`,
    /// `eps`, `pdf`) save the figure. Returns `None` for unknown extensions.
    pub fn from_extension(ext: &str) -> Option<Self> {
        if ext.eq_ignore_ascii_case("csv") {
            return Some(SaveTarget::CurveCsv);
        }
        SaveFormat::from_extension(ext).map(SaveTarget::Figure)
    }

    /// Resolve a path's extension to a save target via [`Self::from_extension`].
    pub fn from_path(path: &Path) -> Option<Self> {
        crate::render::save::path_extension(path).and_then(Self::from_extension)
    }
}

/// Format a single `f64` byte-for-byte as C/Python `%.18e` (what
/// `numpy.savetxt`, and therefore silx `SaveAction`, writes):
/// [`CSV_FLOAT_PRECISION`] digits after the decimal point and a signed,
/// at-least-two-digit exponent (e.g. `1.500000000000000000e+00`).
///
/// Rust's `{:.18e}` produces the right mantissa but a sign-less, zero-pad-less
/// exponent (`...e0`, `...e-3`), so the exponent is reformatted to match.
fn format_csv_float(v: f64) -> String {
    let s = format!("{v:.*e}", CSV_FLOAT_PRECISION);
    match s.split_once('e') {
        Some((mantissa, exp)) => {
            let exp: i32 = exp.parse().unwrap_or(0);
            let sign = if exp < 0 { '-' } else { '+' };
            format!("{mantissa}e{sign}{:02}", exp.unsigned_abs())
        }
        // `{:e}` always yields an exponent; this is just a defensive fallback.
        None => s,
    }
}

/// One CSV data column: a slice of per-point values, or a scalar broadcast to
/// every row (silx `_get1dData` turns a scalar error into
/// `numpy.zeros_like(y_data) + err`).
enum CsvColumn<'a> {
    Values(&'a [f64]),
    Broadcast(f64),
}

/// Append the CSV column(s) and label(s) for one error-bar set, exactly as
/// silx `SaveAction._get1dData` (`actions/io.py:264-289`): a scalar error
/// broadcasts to a full `<label>_errors` column, a 1-D error is a
/// `<label>_errors` column as-is, and a `(2, N)` asymmetric error splits into
/// `<label>_errors_below` (row 0) then `<label>_errors_above` (row 1).
fn push_error_columns<'a>(
    error: &'a ErrorBars,
    label: &str,
    labels: &mut Vec<String>,
    columns: &mut Vec<CsvColumn<'a>>,
) {
    match error {
        ErrorBars::Symmetric(e) => {
            labels.push(format!("{label}_errors"));
            columns.push(CsvColumn::Broadcast(*e));
        }
        ErrorBars::PerPoint(es) => {
            labels.push(format!("{label}_errors"));
            columns.push(CsvColumn::Values(es));
        }
        ErrorBars::Asymmetric { lower, upper } => {
            labels.push(format!("{label}_errors_below"));
            columns.push(CsvColumn::Values(lower));
            labels.push(format!("{label}_errors_above"));
            columns.push(CsvColumn::Values(upper));
        }
    }
}

/// Serialize a curve to silx-style `,`-separated CSV (silx
/// `SaveAction._saveCurve` → `_get1dData` → `save1D` with the default
/// `","`-CSV filter: `header=True`, `delimiter=","`, `fmt="%.18e"`).
///
/// The header is the real labels — `xlabel + "," + ",".join(ylabels)`
/// (`silx/io/utils.py:279`), where the y-label list starts with `ylabel` and
/// grows one entry per error column: the x-error column(s) first, then the
/// y-error column(s), scalar errors broadcast and `(2, N)` asymmetric errors
/// split into `_errors_below`/`_errors_above` (silx `_get1dData`,
/// `actions/io.py:254-289`). silx writes whatever the labels resolve to —
/// empty labels stay empty in the header.
///
/// All per-point columns must have equal length; on a mismatch the shortest is
/// followed (every row needs all its columns), matching a zipped write. Pure,
/// so the exact byte output is unit-testable without touching the filesystem.
pub fn curve_to_csv(
    x: &[f64],
    y: &[f64],
    xlabel: &str,
    ylabel: &str,
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
) -> String {
    let bytes = encode_curve(
        CurveFormat::Csv(','),
        x,
        y,
        xlabel,
        ylabel,
        x_error,
        y_error,
    );
    String::from_utf8(bytes).expect("csv output is ASCII plus the caller's labels")
}

/// The curve file formats of silx `SaveAction` (`CURVE_FILTERS_TXT` +
/// `CURVE_FILTER_NPY`), as `save1D` resolves them from the file extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveFormat {
    /// `.txt` "Raw ASCII": space-separated, no header.
    Txt,
    /// `.csv` with the given delimiter (`;`, `,` or tab) and a label header.
    Csv(char),
    /// "OMNIC CSV": `,`-separated without header.
    CsvNoHeader,
    /// `.dat` SpecFile scan.
    Spec,
    /// `.npy` record array labelled by the column names.
    Npy,
}

impl CurveFormat {
    /// silx `save1D` extension table (`.dat/.csv/.txt/.npy`); `.csv` defaults
    /// to the `","` filter.
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "txt" => Some(Self::Txt),
            "csv" => Some(Self::Csv(',')),
            "dat" => Some(Self::Spec),
            "npy" => Some(Self::Npy),
            _ => None,
        }
    }
}

/// The columns of a curve file as silx `_get1dData` orders them: x, y, the
/// x-error column(s), then the y-error column(s), with their labels. All
/// per-point columns must have equal length; the shortest is followed.
fn curve_table(
    x: &[f64],
    y: &[f64],
    xlabel: &str,
    ylabel: &str,
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
) -> (Vec<String>, Vec<Vec<f64>>) {
    let mut labels: Vec<String> = vec![ylabel.to_string()];
    let mut columns: Vec<CsvColumn<'_>> = vec![CsvColumn::Values(y)];
    if let Some(error) = x_error {
        push_error_columns(error, xlabel, &mut labels, &mut columns);
    }
    if let Some(error) = y_error {
        push_error_columns(error, ylabel, &mut labels, &mut columns);
    }
    let rows = columns
        .iter()
        .filter_map(|c| match c {
            CsvColumn::Values(v) => Some(v.len()),
            CsvColumn::Broadcast(_) => None,
        })
        .fold(x.len(), usize::min);
    let cell = |c: &CsvColumn<'_>, i: usize| match c {
        CsvColumn::Values(vals) => vals[i],
        CsvColumn::Broadcast(e) => *e,
    };
    let table = (0..rows)
        .map(|i| {
            std::iter::once(x[i])
                .chain(columns.iter().map(|c| cell(c, i)))
                .collect()
        })
        .collect();
    let all = std::iter::once(xlabel.to_string()).chain(labels).collect();
    (all, table)
}

/// One curve of [`encode_curves_spec`].
#[derive(Clone, Copy, Debug)]
pub struct SpecCurve<'a> {
    pub x: &'a [f64],
    pub y: &'a [f64],
    pub xlabel: &'a str,
    pub ylabel: &'a str,
    pub x_error: Option<&'a ErrorBars>,
    pub y_error: Option<&'a ErrorBars>,
}

/// silx `SaveAction._saveCurves`: every curve as one scan of a SpecFile, the
/// first with the `#F`/`#D` file header, written with `savespec(fmt="%.7g")`.
pub fn encode_curves_spec(file_name: &str, curves: &[SpecCurve<'_>]) -> Vec<u8> {
    let date = ctime_now();
    let mut lines: Vec<String> = Vec::new();
    for (i, c) in curves.iter().enumerate() {
        let (labels, table) = curve_table(c.x, c.y, c.xlabel, c.ylabel, c.x_error, c.y_error);
        if i == 0 {
            lines.extend([format!("#F {file_name}"), format!("#D {date}")]);
        }
        lines.extend([
            String::new(),
            format!("#S {} {}", i + 1, labels[1]),
            format!("#D {date}"),
            format!("#N {}", labels.len()),
            format!("#L {}", labels.join("  ")),
        ]);
        lines.extend(table.iter().map(|row| {
            row.iter()
                .map(|v| format_g7(*v))
                .collect::<Vec<_>>()
                .join("  ")
        }));
    }
    lines.push(String::new());
    lines.join("\n").into_bytes()
}

/// Serialize a curve in any silx curve format (`SaveAction._saveCurve` →
/// `save1D`, `fmt="%.18e"`). Columns and labels are those of
/// [`curve_to_csv`]; the bytes are what the file holds.
pub fn encode_curve(
    format: CurveFormat,
    x: &[f64],
    y: &[f64],
    xlabel: &str,
    ylabel: &str,
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
) -> Vec<u8> {
    let (all_labels, table) = curve_table(x, y, xlabel, ylabel, x_error, y_error);
    let labels = &all_labels[1..];
    let rows = table.len();
    let row = |i: usize| -> Vec<f64> { table[i].clone() };
    let all_labels = || all_labels.iter().cloned();

    match format {
        CurveFormat::Txt | CurveFormat::Csv(_) | CurveFormat::CsvNoHeader => {
            let (delim, header) = match format {
                CurveFormat::Txt => (' ', false),
                CurveFormat::Csv(d) => (d, true),
                _ => (',', false),
            };
            let mut out = String::new();
            if header {
                out.push_str(&all_labels().collect::<Vec<_>>().join(&delim.to_string()));
                out.push('\n');
            }
            for i in 0..rows {
                let cells: Vec<String> = row(i).into_iter().map(format_csv_float).collect();
                out.push_str(&cells.join(&delim.to_string()));
                out.push('\n');
            }
            out.into_bytes()
        }
        CurveFormat::Spec => {
            // silx `savespec`: "#F name / #D date / blank / #S / #D / #N / #L"
            // then rows joined by two spaces, ending with a blank line.
            let date = ctime_now();
            let mut lines = vec![
                "#F ".to_string(),
                format!("#D {date}"),
                String::new(),
                format!("#S 1 {}", labels[0]),
                format!("#D {date}"),
                format!("#N {}", labels.len() + 1),
                format!("#L {}", all_labels().collect::<Vec<_>>().join("  ")),
            ];
            lines.extend((0..rows).map(|i| {
                row(i)
                    .into_iter()
                    .map(format_csv_float)
                    .collect::<Vec<_>>()
                    .join("  ")
            }));
            lines.push(String::new());
            lines.join("\n").into_bytes()
        }
        CurveFormat::Npy => {
            // `numpy.rec.fromrecords(..., names=labels)`: one `<f8` field per column.
            let descr: Vec<String> = all_labels()
                .map(|l| format!("({}, '<f8')", python_str(&l)))
                .collect();
            let header = format!(
                "{{'descr': [{}], 'fortran_order': False, 'shape': ({},), }}",
                descr.join(", "),
                rows
            );
            let mut out = crate::render::save::npy_preamble_v1(&header, rows);
            for i in 0..rows {
                for v in row(i) {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            out
        }
    }
}

/// Python `repr` of a string, enough for numpy field names.
fn python_str(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// `time.ctime()` for the current UTC time ("Thu Jan  1 00:00:00 1970"),
/// the stamp `savespec` writes after `#D`.
fn ctime_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86400, secs % 86400);
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    // civil-from-days (Howard Hinnant)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    const WD: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{} {} {:2} {:02}:{:02}:{:02} {}",
        WD[(days % 7) as usize],
        MN[(mo - 1) as usize],
        d,
        h,
        m,
        s,
        y
    )
}

/// `%.7g` (C `printf`, what `numpy.savetxt` writes with silx's default
/// `fmt`): 7 significant digits, trailing zeros dropped, exponent form below
/// 1e-4 or from 1e7 up.
fn format_g7(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf" } else { "inf" }.into();
    }
    if v == 0.0 {
        return "0".into();
    }
    const P: i32 = 7;
    let sci = format!("{:.*e}", (P - 1) as usize, v);
    let (mant, exp) = sci.split_once('e').expect("exponent form");
    let exp: i32 = exp.parse().expect("integer exponent");
    let trim = |s: &str| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if !(-4..P).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mant), exp.unsigned_abs())
    } else {
        trim(&format!("{:.*}", (P - 1 - exp).max(0) as usize, v))
    }
}

/// The text image formats of silx `SaveAction` (`IMAGE_FILTER_ASCII`,
/// `IMAGE_FILTER_CSV_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageTextFormat {
    /// `.dat` ASCII, space-separated.
    Ascii,
    CsvComma,
    CsvSemicolon,
    CsvTab,
}

impl ImageTextFormat {
    fn delimiter(self) -> char {
        match self {
            Self::Ascii => ' ',
            Self::CsvComma => ',',
            Self::CsvSemicolon => ';',
            Self::CsvTab => '\t',
        }
    }
}

/// An image as `row column value` lines under a `row<d>column<d>value` header
/// (silx `_saveImage`: `save1D(rows, (cols, data), autoheader=True)`, `%.7g`).
/// `data` is row-major `height * width`.
pub fn encode_image_text(
    format: ImageTextFormat,
    data: &[f32],
    width: usize,
    height: usize,
) -> String {
    let d = format.delimiter();
    let mut out = format!("row{d}column{d}value\n");
    for r in 0..height {
        for c in 0..width {
            let v = data.get(r * width + c).copied().unwrap_or(f32::NAN);
            out.push_str(&format!("{r}{d}{c}{d}{}\n", format_g7(f64::from(v))));
        }
    }
    out
}

/// An image as a 2D `float32` `.npy` (silx `numpy.save(filename, data)`).
pub fn encode_image_npy(data: &[f32], width: usize, height: usize) -> Vec<u8> {
    let header =
        format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({height}, {width}), }}");
    let mut out = crate::render::save::npy_preamble_v1(&header, height);
    for v in data.iter().take(width * height) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// An image as an EDF file (silx `EdfImage(data=data, header={}).write(...)`):
/// a 512-byte `{ ... }` header of `key = value ;` lines, then the little-endian
/// `float32` pixels row-major. Byte-identical to silx for `float32` data.
pub fn encode_image_edf(data: &[f32], width: usize, height: usize) -> Vec<u8> {
    let size = width * height * 4;
    let mut header = format!(
        "{{\nEDF_DataBlockID = 0.Image.Psd ;\nEDF_BinarySize = {size} ;\n\
         EDF_HeaderSize =   512 ;\nByteOrder = LowByteFirst ;\nDataType = FloatValue ;\n\
         Dim_1 = {width} ;\nDim_2 = {height} ;\nImage = 0 ;\n\
         HeaderID = EH:000000:000000:000000 ;\nSize = {size} ;\n"
    );
    // Pad with spaces so the closing "}\n" ends the header on a 512 boundary.
    let pad = 512usize.saturating_sub(header.len() + 2);
    header.push_str(&" ".repeat(pad));
    header.push_str("}\n");
    let mut out = header.into_bytes();
    out.reserve(size);
    for v in data.iter().take(width * height) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// An image as a single-strip little-endian TIFF (silx
/// `TiffIO(filename, mode="w").writeImage(data, software="silx")`): ten IFD
/// entries, `float32` samples (`SampleFormat` 3), uncompressed, one strip.
/// Byte-identical to silx for `float32` data.
pub fn encode_image_tiff(data: &[f32], width: usize, height: usize) -> Vec<u8> {
    let samples: Vec<u8> = data
        .iter()
        .take(width * height)
        .flat_map(|v| v.to_le_bytes())
        .collect();
    crate::render::save::silx_tiff(width, height, 32, 3, &samples)
}

/// The displayed image as an 8-bit RGB PNG (silx `IMAGE_FILTER_RGB_PNG`:
/// `convertArrayToQImage(rgba[:, :, :3]).save(filename, "PNG")` — the colormapped
/// RGBA with its alpha dropped). `rgba` is tightly packed `width * height`.
pub fn encode_image_png(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, png::EncodingError> {
    let rgb = crate::render::save::rgba_to_rgb(rgba, width, height);
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&rgb)?;
    }
    Ok(out)
}

/// The samples of an NXdata signal, in the dtype silx would write.
#[derive(Clone, Copy, Debug)]
pub enum NxArray<'a> {
    F32(&'a [f32]),
    F64(&'a [f64]),
    U8(&'a [u8]),
}

/// An NXdata error array in the shapes silx writes as given from
/// `getYErrorData()` / `getXErrorData()`.
#[derive(Clone, Copy, Debug)]
pub enum NxErrors<'a> {
    /// A scalar error, shape `()`.
    Scalar(f64),
    /// One error per point, shape `(N,)`.
    Symmetric(&'a [f64]),
    /// One `float32` error per point: the `numpy.ones(shape, float32) * scalar`
    /// silx's scatter save broadcasts a scalar error into.
    Symmetric32(&'a [f32]),
    /// Row-major `(2, N)`: below then above.
    Asymmetric(&'a [f64]),
}

impl NxErrors<'_> {
    #[cfg(not(target_arch = "wasm32"))]
    fn shape_and_values(&self) -> std::io::Result<(Vec<usize>, Vec<f64>)> {
        match *self {
            NxErrors::Scalar(v) => Ok((vec![], vec![v])),
            NxErrors::Symmetric(v) => Ok((vec![v.len()], v.to_vec())),
            NxErrors::Symmetric32(v) => {
                Ok((vec![v.len()], v.iter().map(|&e| f64::from(e)).collect()))
            }
            NxErrors::Asymmetric(v) if v.len() % 2 == 0 => Ok((vec![2, v.len() / 2], v.to_vec())),
            NxErrors::Asymmetric(_) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "asymmetric errors need an even number of values (2, N)",
            )),
        }
    }
}

/// One NXdata axis (silx `axes` / `axes_names` / `axes_long_names` /
/// `axes_errors`).
#[derive(Clone, Copy, Debug)]
pub struct NxAxis<'a> {
    pub name: &'a str,
    pub data: &'a [f64],
    pub long_name: Option<&'a str>,
    /// Written as `<name>_errors`.
    pub errors: Option<NxErrors<'a>>,
}

/// What silx `save_NXdata` takes (`silx/io/nxdata/write.py`), restricted to the
/// arrays rsplot has: a signal of `shape`, 1-D `f64` axes and `f64` errors of any shape.
#[derive(Clone, Copy, Debug)]
pub struct NxData<'a> {
    pub signal_name: &'a str,
    pub signal: NxArray<'a>,
    pub shape: &'a [usize],
    pub signal_long_name: Option<&'a str>,
    /// Written as the `errors` dataset.
    pub signal_errors: Option<NxErrors<'a>>,
    pub axes: &'a [NxAxis<'a>],
    pub title: Option<&'a str>,
    /// `@interpretation` of the signal (`image`, `rgba-image`).
    pub interpretation: Option<&'a str>,
}

/// silx `save_NXdata(filename, nxentry_name=entry, ...)`: create `filename` or
/// append to it, put the data in a new `data<N>` NXdata group of `entry`, and
/// set the `default` attributes only where they are missing. Returns the name
/// of the group written.
#[cfg(not(target_arch = "wasm32"))]
pub fn save_nxdata(path: &Path, entry: &str, data: &NxData<'_>) -> std::io::Result<String> {
    use rust_hdf5::H5File;
    let to_io = |e: rust_hdf5::Hdf5Error| std::io::Error::other(e.to_string());

    // Existing state is read first: a writer handle cannot list attributes.
    let existing = if path.exists() {
        let f = H5File::open(path).map_err(to_io)?;
        let root = f.root_group();
        let entry_name = entry.trim_matches('/');
        let has_entry = root
            .group_names()
            .map_err(to_io)?
            .iter()
            .any(|g| g == entry_name);
        let (entry_attrs, children) = if has_entry {
            let g = root.group(entry_name).map_err(to_io)?;
            (
                g.attr_names().map_err(to_io)?,
                g.group_names().map_err(to_io)?,
            )
        } else {
            (Vec::new(), Vec::new())
        };
        Some((
            f.attr_names().map_err(to_io)?,
            has_entry,
            entry_attrs,
            children,
        ))
    } else {
        None
    };
    let (root_attrs, has_entry, entry_attrs, children) = existing.unwrap_or_default();

    let file = if path.exists() {
        H5File::open_rw(path).map_err(to_io)?
    } else {
        H5File::create(path).map_err(to_io)?
    };
    if !root_attrs.iter().any(|a| a == "default") {
        file.set_attr_string("default", entry).map_err(to_io)?;
    }
    let entry_group = if has_entry {
        file.root_group()
            .group(entry.trim_matches('/'))
            .map_err(to_io)?
    } else {
        file.create_group(entry.trim_matches('/')).map_err(to_io)?
    };
    if !entry_attrs.iter().any(|a| a == "NX_class") {
        entry_group
            .set_attr_string("NX_class", "NXentry")
            .map_err(to_io)?;
    }

    // First free `data<N>` (silx: "data0", "data1", ...).
    let name = (0..)
        .map(|i| format!("data{i}"))
        .find(|n| !children.contains(n))
        .expect("unbounded range");
    let group = entry_group.create_group(&name).map_err(to_io)?;
    group.set_attr_string("NX_class", "NXdata").map_err(to_io)?;
    group
        .set_attr_string("signal", data.signal_name)
        .map_err(to_io)?;
    if !data.axes.is_empty() {
        let names: Vec<&str> = data.axes.iter().map(|a| a.name).collect();
        group.set_attr_string_array("axes", &names).map_err(to_io)?;
    }
    if let Some(title) = data.title.filter(|t| !t.is_empty()) {
        group
            .write_vlen_strings_nd("title", &[title], &[])
            .map_err(to_io)?;
        group.set_attr_string("title", title).map_err(to_io)?;
    }

    let dims = |shape: &[usize]| shape.iter().map(|&d| d as u64).collect::<Vec<_>>();
    let signal = match data.signal {
        NxArray::F32(v) => {
            let ds = group
                .new_dataset::<f32>()
                .shape(dims(data.shape))
                .create(data.signal_name)
                .map_err(to_io)?;
            ds.write_raw(v).map_err(to_io)?;
            ds
        }
        NxArray::F64(v) => {
            let ds = group
                .new_dataset::<f64>()
                .shape(dims(data.shape))
                .create(data.signal_name)
                .map_err(to_io)?;
            ds.write_raw(v).map_err(to_io)?;
            ds
        }
        NxArray::U8(v) => {
            let ds = group
                .new_dataset::<u8>()
                .shape(dims(data.shape))
                .create(data.signal_name)
                .map_err(to_io)?;
            ds.write_raw(v).map_err(to_io)?;
            ds
        }
    };
    let set_str_attr = |ds: &rust_hdf5::H5Dataset, key: &str, value: &str| {
        ds.new_attr::<rust_hdf5::VarLenUnicode>()
            .shape(())
            .create(key)
            .and_then(|a| a.write_string(value))
            .map_err(to_io)
    };
    if let Some(long) = data.signal_long_name.filter(|s| !s.is_empty()) {
        set_str_attr(&signal, "long_name", long)?;
    }
    if let Some(interpretation) = data.interpretation {
        set_str_attr(&signal, "interpretation", interpretation)?;
    }
    let write_f64 = |name: &str, values: &[f64], shape: &[usize]| {
        let ds = group
            .new_dataset::<f64>()
            .shape(dims(shape))
            .create(name)
            .map_err(to_io)?;
        ds.write_raw(values).map_err(to_io)?;
        Ok::<_, std::io::Error>(ds)
    };
    for axis in data.axes {
        let ds = write_f64(axis.name, axis.data, &[axis.data.len()])?;
        if let Some(long) = axis.long_name {
            set_str_attr(&ds, "long_name", long)?;
        }
    }
    let write_errors = |name: &str, errors: NxErrors<'_>| {
        if let NxErrors::Symmetric32(v) = errors {
            let ds = group
                .new_dataset::<f32>()
                .shape([v.len() as u64])
                .create(name)
                .map_err(to_io)?;
            return ds.write_raw(v).map_err(to_io);
        }
        let (shape, values) = errors.shape_and_values()?;
        write_f64(name, &values, &shape).map(|_| ())
    };
    if let Some(errors) = data.signal_errors {
        write_errors("errors", errors)?;
    }
    for axis in data.axes {
        if let Some(errors) = axis.errors {
            write_errors(&format!("{}_errors", axis.name), errors)?;
        }
    }
    if !entry_attrs.iter().any(|a| a == "default") {
        entry_group
            .set_attr_string("default", &name)
            .map_err(to_io)?;
    }
    file.close().map_err(to_io)?;
    Ok(name)
}

/// Decode an 8-bit RGBA PNG into a tightly packed, row-major `width * height`
/// RGBA8 buffer, returning `(width, height, rgba)`. Used by the clipboard-copy
/// shim to turn the figure PNG (the only in-memory figure encoding available
/// here) back into the RGBA the clipboard expects; the figure encoder
/// ([`encode_png`](crate::render::save::encode_png)) always writes 8-bit RGBA,
/// so no channel expansion is needed. Returns an error for a non-RGBA8 PNG. Pure
/// (no GPU/clipboard), so the decode is testable via an `encode_png` round-trip.
pub fn decode_png_to_rgba(png_bytes: &[u8]) -> std::io::Result<(u32, u32, Vec<u8>)> {
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let buf_size = reader.output_buffer_size().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "PNG output size overflow")
    })?;
    let mut buf = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected 8-bit RGBA PNG",
        ));
    }
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}

#[cfg(not(target_arch = "wasm32"))]
/// Shape a tightly packed, row-major `width * height` RGBA8 buffer into an
/// owned [`arboard::ImageData`] for the clipboard (silx `CopyAction` puts a
/// figure bitmap on the clipboard via `QApplication.clipboard().setImage`).
///
/// arboard expects `width * height * 4` bytes, top-to-bottom rows, RGBA channel
/// order — the same layout the GPU figure readback produces — so the bytes are
/// taken verbatim. Returns `None` when `rgba.len()` does not equal
/// `width * height * 4` (the only shaping invariant), so a malformed buffer is
/// rejected before the clipboard shim. Pure and unit-testable without touching
/// the clipboard.
pub fn rgba_to_clipboard_image(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Option<arboard::ImageData<'static>> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }
    Some(arboard::ImageData {
        width: width as usize,
        height: height as usize,
        bytes: Cow::Owned(rgba.to_vec()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_h5(tag: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("rsplot_nx_{tag}_{}.h5", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn image_nx<'a>(axes: &'a [NxAxis<'a>]) -> NxData<'a> {
        NxData {
            signal_name: "image",
            signal: NxArray::F32(&[0.0, 1.5, -2.0, 3.0, 4.0, 5.0]),
            shape: &[2, 3],
            signal_long_name: None,
            signal_errors: None,
            axes,
            title: Some("T"),
            interpretation: Some("image"),
        }
    }

    #[test]
    fn nxdata_image_layout_matches_silx_save_nxdata() {
        let path = temp_h5("img");
        let axes = [
            NxAxis {
                name: "y",
                data: &[10.0, 12.0],
                long_name: Some("Y"),
                errors: None,
            },
            NxAxis {
                name: "x",
                data: &[1.0, 2.0, 3.0],
                long_name: Some("X"),
                errors: None,
            },
        ];
        let name = save_nxdata(&path, "/entry", &image_nx(&axes)).unwrap();
        assert_eq!(name, "data0");
        let f = rust_hdf5::H5File::open(&path).unwrap();
        assert_eq!(f.attr_string("default").unwrap(), "/entry");
        let entry = f.root_group().group("entry").unwrap();
        assert_eq!(entry.attr_string("NX_class").unwrap(), "NXentry");
        assert_eq!(entry.attr_string("default").unwrap(), "data0");
        let g = entry.group("data0").unwrap();
        assert_eq!(g.attr_string("NX_class").unwrap(), "NXdata");
        assert_eq!(g.attr_string("signal").unwrap(), "image");
        assert_eq!(g.attr_string("title").unwrap(), "T");
        // silx `save_NXdata` writes `title` as a scalar string dataset.
        let title = f.dataset("entry/data0/title").unwrap();
        assert_eq!(title.shape().unwrap(), Vec::<u64>::new());
        assert_eq!(title.read_vlen_strings().unwrap(), vec!["T".to_string()]);
        let image = f.dataset("entry/data0/image").unwrap();
        assert_eq!(image.shape().unwrap(), vec![2, 3]);
        assert_eq!(
            image.read_raw::<f32>().unwrap(),
            vec![0.0, 1.5, -2.0, 3.0, 4.0, 5.0]
        );
        assert_eq!(
            f.dataset("entry/data0/x")
                .unwrap()
                .read_raw::<f64>()
                .unwrap(),
            vec![1.0, 2.0, 3.0]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn nxdata_appends_to_an_existing_entry_without_touching_defaults() {
        let path = temp_h5("append");
        let axes = [NxAxis {
            name: "x",
            data: &[1.0],
            long_name: None,
            errors: None,
        }];
        assert_eq!(
            save_nxdata(&path, "/entry", &image_nx(&axes)).unwrap(),
            "data0"
        );
        assert_eq!(
            save_nxdata(&path, "/entry", &image_nx(&axes)).unwrap(),
            "data1"
        );
        let f = rust_hdf5::H5File::open(&path).unwrap();
        let entry = f.root_group().group("entry").unwrap();
        assert_eq!(entry.attr_string("default").unwrap(), "data0");
        assert_eq!(entry.group_names().unwrap(), vec!["data0", "data1"]);
        assert!(f.dataset("entry/data1/image").is_ok());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn nxdata_curve_writes_errors_and_long_names() {
        let path = temp_h5("curve");
        let axes = [NxAxis {
            name: "x",
            data: &[1.0, 2.0, 3.0],
            long_name: Some("X"),
            errors: Some(NxErrors::Symmetric(&[0.5, 0.5, 0.5])),
        }];
        let d = NxData {
            signal_name: "y",
            signal: NxArray::F64(&[4.0, 5.0, 7.0]),
            shape: &[3],
            signal_long_name: Some("Y"),
            signal_errors: Some(NxErrors::Symmetric(&[0.1, 0.2, 0.3])),
            axes: &axes,
            title: None,
            interpretation: None,
        };
        save_nxdata(&path, "/entry", &d).unwrap();
        let f = rust_hdf5::H5File::open(&path).unwrap();
        let g = f.root_group().group("entry/data0").unwrap();
        assert!(g.attr_string("title").is_err(), "no title when empty");
        for n in ["y", "x", "errors", "x_errors"] {
            assert!(f.dataset(&format!("entry/data0/{n}")).is_ok(), "{n}");
        }
        assert_eq!(
            f.dataset("entry/data0/errors")
                .unwrap()
                .read_raw::<f64>()
                .unwrap(),
            vec![0.1, 0.2, 0.3]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn nxdata_writes_asymmetric_errors_with_their_shape() {
        // silx `save_NXdata(signal_errors=(2,3), axes_errors=[(2,3)])` writes
        // `errors` and `x_errors` as float64 (2, 3), rows as given.
        let path = temp_h5("asym");
        let ye = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        let xe = [0.7, 0.8, 0.9, 1.0, 1.1, 1.2];
        let axes = [NxAxis {
            name: "x",
            data: &[1.0, 2.0, 3.0],
            long_name: None,
            errors: Some(NxErrors::Asymmetric(&xe)),
        }];
        let d = NxData {
            signal_name: "y",
            signal: NxArray::F64(&[4.0, 5.0, 7.0]),
            shape: &[3],
            signal_long_name: None,
            signal_errors: Some(NxErrors::Asymmetric(&ye)),
            axes: &axes,
            title: None,
            interpretation: None,
        };
        save_nxdata(&path, "/entry", &d).unwrap();
        let f = rust_hdf5::H5File::open(&path).unwrap();
        for (n, want) in [("errors", ye), ("x_errors", xe)] {
            let ds = f.dataset(&format!("entry/data0/{n}")).unwrap();
            assert_eq!(ds.shape().unwrap(), vec![2, 3], "{n}");
            assert_eq!(ds.read_raw::<f64>().unwrap(), want, "{n}");
        }
        drop(f);
        // An odd asymmetric length cannot be (2, N): an error.
        let bad = NxData {
            signal_errors: Some(NxErrors::Asymmetric(&ye[..5])),
            ..d
        };
        assert!(save_nxdata(&path, "/entry", &bad).is_err());
        // silx writes a scalar error as a shape-() dataset.
        let scalar = NxData {
            signal_errors: Some(NxErrors::Scalar(0.25)),
            ..d
        };
        let name = save_nxdata(&path, "/entry", &scalar).unwrap();
        let f = rust_hdf5::H5File::open(&path).unwrap();
        let ds = f.dataset(&format!("entry/{name}/errors")).unwrap();
        assert_eq!(ds.shape().unwrap(), Vec::<u64>::new());
        assert_eq!(ds.read_raw::<f64>().unwrap(), vec![0.25]);
        let _ = std::fs::remove_file(&path);
    }

    const IMG: [f32; 6] = [0.0, 1.5, -2.0, f32::NAN, 4.0, 1e10];

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn image_edf_matches_silx_edfimage_bytes() {
        // Fixture: silx `EdfImage(data=float32 (2,3), header={}).write(...)`.
        let head = "{\nEDF_DataBlockID = 0.Image.Psd ;\nEDF_BinarySize = 24 ;\n\
            EDF_HeaderSize =   512 ;\nByteOrder = LowByteFirst ;\nDataType = FloatValue ;\n\
            Dim_1 = 3 ;\nDim_2 = 2 ;\nImage = 0 ;\nHeaderID = EH:000000:000000:000000 ;\n\
            Size = 24 ;\n";
        let mut expected = head.as_bytes().to_vec();
        expected.resize(510, b' ');
        expected.extend_from_slice(b"}\n");
        expected.extend(hex("000000000000c03f000000c00000c07f00008040f9021550"));
        assert_eq!(encode_image_edf(&IMG, 3, 2), expected);
    }

    #[test]
    fn image_tiff_matches_silx_tiffio_bytes() {
        // Fixture: silx `TiffIO(f, mode="w").writeImage(float32 (2,3), software="silx")`.
        let expected = hex(concat!(
            "49492a00080000000a00000104000100000003000000010104000100000002000000",
            "020103000100000020000000030103000100000001000000060103000100000001000000",
            "110104000100000086000000160104000100000002000000170104000100000018000000",
            "310102000400000073696c7853010300010000000300000000000000000000000000c03f",
            "000000c00000c07f00008040f9021550"
        ));
        assert_eq!(encode_image_tiff(&IMG, 3, 2), expected);
    }

    #[test]
    fn image_png_is_the_rgb_of_the_displayed_rgba() {
        let rgba = [255, 0, 0, 9, 0, 255, 0, 255, 0, 0, 255, 0, 1, 2, 3, 4];
        let bytes = encode_image_png(&rgba, 2, 2).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(
            (info.width, info.height, info.color_type, info.bit_depth),
            (2, 2, png::ColorType::Rgb, png::BitDepth::Eight)
        );
        assert_eq!(
            &buf[..info.buffer_size()],
            [255, 0, 0, 0, 255, 0, 0, 0, 255, 1, 2, 3]
        );
    }

    #[test]
    fn save_target_from_extension_maps_csv_and_raster() {
        assert_eq!(
            SaveTarget::from_extension("csv"),
            Some(SaveTarget::CurveCsv)
        );
        assert_eq!(
            SaveTarget::from_extension("CSV"),
            Some(SaveTarget::CurveCsv)
        );
        assert_eq!(
            SaveTarget::from_extension("png"),
            Some(SaveTarget::Figure(SaveFormat::Png))
        );
        assert_eq!(
            SaveTarget::from_extension("PNG"),
            Some(SaveTarget::Figure(SaveFormat::Png))
        );
        assert_eq!(
            SaveTarget::from_extension("svg"),
            Some(SaveTarget::Figure(SaveFormat::Svg))
        );
        // The raster-embedding vector formats now resolve through SaveFormat.
        assert_eq!(
            SaveTarget::from_extension("eps"),
            Some(SaveTarget::Figure(SaveFormat::Eps))
        );
        assert_eq!(
            SaveTarget::from_extension("pdf"),
            Some(SaveTarget::Figure(SaveFormat::Pdf))
        );
        assert_eq!(
            SaveTarget::from_extension("jpeg"),
            Some(SaveTarget::Figure(SaveFormat::Jpeg))
        );
        assert_eq!(
            SaveTarget::from_extension("ps"),
            Some(SaveTarget::Figure(SaveFormat::Ps))
        );
        // Unknown extensions are rejected.
        assert_eq!(SaveTarget::from_extension("xyz"), None);
    }

    #[test]
    fn save_target_from_path_uses_extension() {
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/curve.csv")),
            Some(SaveTarget::CurveCsv)
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/plot.png")),
            Some(SaveTarget::Figure(SaveFormat::Png))
        );
        assert_eq!(SaveTarget::from_path(Path::new("/tmp/noext")), None);
    }

    #[test]
    fn curve_to_csv_produces_exact_silx_style_output() {
        let x = [0.0, 1.5];
        let y = [-2.0, 3.25];
        let csv = curve_to_csv(&x, &y, "x", "y", None, None);
        // These rows are byte-for-byte what silx writes: numpy.savetxt with
        // fmt="%.18e", which is C/Python `'%.18e' % v` — signed, two-digit
        // exponent (`e+00`), 18 fractional digits. (Cross-checked against
        // `python3 -c "print('%.18e' % 1.5)"` → 1.500000000000000000e+00.)
        let expected = "x,y\n\
             0.000000000000000000e+00,-2.000000000000000000e+00\n\
             1.500000000000000000e+00,3.250000000000000000e+00\n";
        assert_eq!(csv, expected);
    }

    #[test]
    fn curve_to_csv_header_uses_the_real_labels() {
        // silx save1D: header = xlabel + "," + ",".join(ylabels)
        // (io/utils.py:279) — the resolved axis labels, not literal "x,y".
        let csv = curve_to_csv(&[1.0], &[2.0], "Energy [keV]", "Counts", None, None);
        assert!(
            csv.starts_with("Energy [keV],Counts\n"),
            "header must carry the real labels, got {csv:?}"
        );
        // Empty labels stay empty (a bare silx PlotWidget has "" axis labels).
        let csv = curve_to_csv(&[1.0], &[2.0], "", "", None, None);
        assert!(csv.starts_with(",\n"));
    }

    #[test]
    fn curve_to_csv_error_columns_follow_silx_get1ddata() {
        // silx _get1dData (actions/io.py:254-289): columns y, then x-errors,
        // then y-errors; a scalar broadcasts to a full column; a (2,N) error
        // splits into _errors_below (row 0) then _errors_above (row 1).
        let x = [1.0, 2.0];
        let y = [10.0, 20.0];
        let x_err = ErrorBars::Symmetric(0.5);
        let y_err = ErrorBars::Asymmetric {
            lower: vec![3.0, 4.0],
            upper: vec![5.0, 6.0],
        };
        let csv = curve_to_csv(&x, &y, "x", "y", Some(&x_err), Some(&y_err));
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("x,y,x_errors,y_errors_below,y_errors_above")
        );
        assert_eq!(
            lines.next(),
            Some(
                "1.000000000000000000e+00,1.000000000000000000e+01,\
                 5.000000000000000000e-01,3.000000000000000000e+00,\
                 5.000000000000000000e+00"
            )
        );
        assert_eq!(
            lines.next(),
            Some(
                "2.000000000000000000e+00,2.000000000000000000e+01,\
                 5.000000000000000000e-01,4.000000000000000000e+00,\
                 6.000000000000000000e+00"
            )
        );
        assert_eq!(lines.next(), None);

        // A 1-D per-point error is a single `<label>_errors` column.
        // (`'%.18e' % 0.1` == 1.000000000000000056e-01 — the f64 tail shows.)
        let y_err = ErrorBars::PerPoint(vec![0.1, 0.2]);
        let csv = curve_to_csv(&x, &y, "x", "y", None, Some(&y_err));
        assert!(csv.starts_with("x,y,y_errors\n"));
        assert!(csv.contains(",1.000000000000000056e-01\n"));
    }

    #[test]
    fn format_csv_float_matches_c_printf_exponent() {
        // Byte-for-byte equal to `python3 -c "print('%.18e' % v)"` (verified),
        // including the f64 representation tail of 0.001 (...021e-03) — proving
        // the format is faithful to numpy.savetxt's `%.18e`, not Rust's `{:e}`.
        assert_eq!(format_csv_float(0.0), "0.000000000000000000e+00");
        assert_eq!(format_csv_float(1000.0), "1.000000000000000000e+03");
        assert_eq!(format_csv_float(0.001), "1.000000000000000021e-03");
        assert_eq!(format_csv_float(-3.25), "-3.250000000000000000e+00");
    }

    #[test]
    fn curve_to_csv_empty_is_header_only() {
        assert_eq!(curve_to_csv(&[], &[], "x", "y", None, None), "x,y\n");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn rgba_to_clipboard_image_shapes_a_valid_buffer() {
        // 2x1 image: two RGBA pixels (8 bytes).
        let rgba: Vec<u8> = vec![10, 20, 30, 255, 40, 50, 60, 128];
        let image = rgba_to_clipboard_image(&rgba, 2, 1).expect("valid buffer");
        assert_eq!(image.width, 2);
        assert_eq!(image.height, 1);
        assert_eq!(image.bytes.len(), 8);
        // Bytes are taken verbatim in row order.
        assert_eq!(image.bytes.as_ref(), rgba.as_slice());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn rgba_to_clipboard_image_rejects_wrong_length() {
        // 7 bytes for a 2x1 (needs 8) is rejected.
        assert!(rgba_to_clipboard_image(&[0; 7], 2, 1).is_none());
        // 9 bytes is also rejected.
        assert!(rgba_to_clipboard_image(&[0; 9], 2, 1).is_none());
    }

    #[test]
    fn decode_png_to_rgba_round_trips_encode_png() {
        use crate::render::save::encode_png;

        // 2x2 RGBA image.
        let rgba: Vec<u8> = vec![
            1, 2, 3, 255, 4, 5, 6, 255, // row 0
            7, 8, 9, 255, 10, 11, 12, 255, // row 1
        ];
        let png = encode_png(&rgba, 2, 2).expect("encode");
        let (w, h, decoded) = decode_png_to_rgba(&png).expect("decode");
        assert_eq!((w, h), (2, 2));
        assert_eq!(decoded, rgba);
    }

    fn sample() -> (Vec<f64>, Vec<f64>) {
        (vec![1.0, 2.0], vec![0.5, -3.0])
    }

    #[test]
    fn curve_format_follows_the_extension_like_save1d() {
        // silx `save1D` infers the file type from `.dat/.csv/.txt/.npy`.
        assert_eq!(CurveFormat::from_extension("txt"), Some(CurveFormat::Txt));
        assert_eq!(CurveFormat::from_extension("dat"), Some(CurveFormat::Spec));
        assert_eq!(CurveFormat::from_extension("NPY"), Some(CurveFormat::Npy));
        assert_eq!(
            CurveFormat::from_extension("csv"),
            Some(CurveFormat::Csv(','))
        );
        assert_eq!(CurveFormat::from_extension("png"), None);
    }

    #[test]
    fn raw_ascii_has_no_header_and_space_delimiter() {
        let (x, y) = sample();
        let out = encode_curve(CurveFormat::Txt, &x, &y, "x", "y", None, None);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "1.000000000000000000e+00 5.000000000000000000e-01\n\
             2.000000000000000000e+00 -3.000000000000000000e+00\n"
        );
    }

    #[test]
    fn csv_delimiters_and_omnic_header() {
        let (x, y) = sample();
        let semi = encode_curve(CurveFormat::Csv(';'), &x, &y, "x", "y", None, None);
        assert!(
            String::from_utf8(semi)
                .unwrap()
                .starts_with("x;y\n1.000000000000000000e+00;5.")
        );
        let tab = encode_curve(CurveFormat::Csv('\t'), &x, &y, "x", "y", None, None);
        assert!(String::from_utf8(tab).unwrap().starts_with("x\ty\n"));
        let omnic = encode_curve(CurveFormat::CsvNoHeader, &x, &y, "x", "y", None, None);
        assert!(
            String::from_utf8(omnic)
                .unwrap()
                .starts_with("1.000000000000000000e+00,5.")
        );
    }

    #[test]
    fn spec_scan_layout() {
        let (x, y) = sample();
        let out = String::from_utf8(encode_curve(
            CurveFormat::Spec,
            &x,
            &y,
            "x",
            "y",
            None,
            None,
        ))
        .unwrap();
        let lines: Vec<&str> = out.split('\n').collect();
        assert!(lines[0].starts_with("#F "));
        assert!(lines[1].starts_with("#D "));
        assert_eq!(lines[2], "");
        assert_eq!(lines[3], "#S 1 y");
        assert!(lines[4].starts_with("#D "));
        assert_eq!(lines[5], "#N 2");
        assert_eq!(lines[6], "#L x  y");
        assert_eq!(
            lines[7],
            "1.000000000000000000e+00  5.000000000000000000e-01"
        );
        assert_eq!(lines.last(), Some(&""));
    }

    #[test]
    fn npy_header_of_an_already_aligned_preamble_gets_a_full_extra_block() {
        // numpy pads `64 - total % 64`, i.e. 64 bytes when `10 + len + 1` is
        // already a multiple of 64. silx `save1D` of this curve (labels
        // "X lab" / "Y lab" with both error kinds) writes a 456-byte file:
        // 256-byte preamble + 5 rows of 5 doubles.
        let x = [0.1, 0.25, 3.0, 1e-7, 12345.678];
        let y = [1.5, -2.25, 1e10, 0.0, 7.0];
        let xe = ErrorBars::PerPoint(vec![0.1, 0.2, 0.3, 0.4, 0.5]);
        let ye = ErrorBars::Asymmetric {
            lower: vec![0.1, 0.2, 0.3, 0.4, 0.5],
            upper: vec![0.5, 0.4, 0.3, 0.2, 0.1],
        };
        let out = encode_curve(
            CurveFormat::Npy,
            &x,
            &y,
            "X lab",
            "Y lab",
            Some(&xe),
            Some(&ye),
        );
        assert_eq!(out.len(), 456);
        assert_eq!(u16::from_le_bytes([out[8], out[9]]), 246);
    }

    #[test]
    fn npy_is_a_labelled_record_array() {
        let (x, y) = sample();
        let out = encode_curve(CurveFormat::Npy, &x, &y, "x", "y", None, None);
        assert_eq!(&out[..8], b"\x93NUMPY\x01\x00");
        let hl = u16::from_le_bytes([out[8], out[9]]) as usize;
        assert_eq!((10 + hl) % 64, 0);
        let header = std::str::from_utf8(&out[10..10 + hl]).unwrap();
        assert!(header.starts_with(
            "{'descr': [('x', '<f8'), ('y', '<f8')], 'fortran_order': False, 'shape': (2,), }"
        ));
        assert!(header.ends_with('\n'));
        assert_eq!(out.len(), 10 + hl + 2 * 16);
        assert_eq!(&out[10 + hl..10 + hl + 8], &1.0f64.to_le_bytes());
        assert_eq!(&out[10 + hl + 8..10 + hl + 16], &0.5f64.to_le_bytes());
    }

    #[test]
    fn format_g_matches_c_printf_g7() {
        assert_eq!(format_g7(0.0), "0");
        assert_eq!(format_g7(1.0), "1");
        assert_eq!(format_g7(0.5), "0.5");
        assert_eq!(format_g7(123456.7), "123456.7");
        assert_eq!(format_g7(1234567.8), "1234568");
        assert_eq!(format_g7(12345678.0), "1.234568e+07");
        assert_eq!(format_g7(0.0001), "0.0001");
        assert_eq!(format_g7(0.00001), "1e-05");
        assert_eq!(format_g7(-2.5), "-2.5");
        assert_eq!(format_g7(f64::NAN), "nan");
        assert_eq!(format_g7(f64::INFINITY), "inf");
    }

    #[test]
    fn built_in_figure_filters_agree_with_the_figure_formats() {
        for (name, exts, filter) in BUILTIN_FILTERS {
            if let BuiltinFilter::Figure(format) = filter {
                for ext in *exts {
                    assert_eq!(SaveFormat::from_extension(ext), Some(*format), "{name}");
                    assert_eq!(FileFilters::builtin_for_extension(ext), Some(*filter));
                }
            }
        }
        assert_eq!(
            FileFilters::builtin_for_extension("NPY"),
            Some(BuiltinFilter::Data)
        );
        assert_eq!(FileFilters::builtin_for_extension("xyz"), None);
    }

    #[test]
    fn file_filters_follow_silx_set_file_filter_ordering() {
        let ok: SaveFunc = std::rc::Rc::new(|_, _| true);
        let mut f = FileFilters::default();
        for n in ["a", "b", "c"] {
            f.set_file_filter(FilterKind::Curve, n, ok.clone(), None, false);
        }
        let names = |f: &FileFilters, k| -> Vec<String> {
            f.file_filters(k).iter().map(|(n, _)| n.clone()).collect()
        };
        assert_eq!(names(&f, FilterKind::Curve), ["a", "b", "c"]);
        // Kinds are independent.
        assert!(f.file_filters(FilterKind::Image).is_empty());

        f.set_file_filter(FilterKind::Curve, "c", ok.clone(), Some(0), false);
        assert_eq!(names(&f, FilterKind::Curve), ["c", "a", "b"]);
        // Negative index counts from the end.
        f.set_file_filter(FilterKind::Curve, "c", ok.clone(), Some(-1), true);
        assert_eq!(names(&f, FilterKind::Curve), ["a", "b", "c"]);
        // Past the end: unchanged.
        f.set_file_filter(FilterKind::Curve, "a", ok.clone(), Some(9), false);
        assert_eq!(names(&f, FilterKind::Curve), ["a", "b", "c"]);
        // Replacing keeps the place and swaps the function.
        let no: SaveFunc = std::rc::Rc::new(|_, _| false);
        f.set_file_filter(FilterKind::Curve, "b", no, None, false);
        assert_eq!(names(&f, FilterKind::Curve), ["a", "b", "c"]);
        assert!(!(f.file_filters(FilterKind::Curve)[1].1)(
            Path::new("x"),
            "b"
        ));
        assert!(f.appends_to_file("c") && !f.appends_to_file("a"));
    }

    #[test]
    fn file_filters_feed_the_dialog_and_run_the_chosen_function() {
        let mut f = FileFilters::default();
        let hit = |tag: bool| -> SaveFunc { std::rc::Rc::new(move |_, _| tag) };
        f.set_file_filter(
            FilterKind::Curve,
            "Curve CSV (*.csv *.txt)",
            hit(true),
            None,
            false,
        );
        f.set_file_filter(FilterKind::All, "Figure (*.png)", hit(true), None, false);
        f.set_file_filter(FilterKind::Image, "Image (*.npy)", hit(true), None, false);
        let kinds = [FilterKind::Curve, FilterKind::All];
        let dialog = f.dialog_filters(&kinds);
        let figures = BUILTIN_FILTERS
            .iter()
            .filter(|(_, _, f)| matches!(f, BuiltinFilter::Figure(_)))
            .count();
        let (builtin, rest) = dialog.split_at(figures);
        assert_eq!(
            builtin[0].0, "View Snapshot as PNG (*.png)",
            "built-ins come first"
        );
        // silx's own curve filters precede the registered ones of that kind.
        let (defaults, registered) = rest.split_at(default_filters(FilterKind::Curve).count());
        assert_eq!(defaults[0].0, "Curve as Raw ASCII (*.txt)");
        assert_eq!(
            registered,
            [
                (
                    "Curve CSV (*.csv *.txt)".to_owned(),
                    vec!["csv".to_owned(), "txt".to_owned()]
                ),
                ("Figure (*.png)".to_owned(), vec!["png".to_owned()]),
            ]
        );
        assert_eq!(
            f.save(&kinds, "Figure (*.png)", Path::new("a.png")),
            Some(true)
        );
        assert_eq!(f.save(&kinds, "Image (*.npy)", Path::new("a.npy")), None);
        f.set_file_filter(FilterKind::All, "Figure (*.png)", hit(false), None, false);
        assert_eq!(
            f.save(&kinds, "Figure (*.png)", Path::new("a.png")),
            Some(false)
        );
    }

    #[test]
    fn image_text_is_row_column_value_triples_with_a_header() {
        // silx `_saveImage`: save1D(rows, (cols, data), xlabel="row",
        // ylabels=["column","value"], autoheader=True), default fmt "%.7g".
        let data = [1.5f32, 2.0, 3.0, 4.0];
        let csv = encode_image_text(ImageTextFormat::CsvSemicolon, &data, 2, 2);
        assert_eq!(csv, "row;column;value\n0;0;1.5\n0;1;2\n1;0;3\n1;1;4\n");
        let txt = encode_image_text(ImageTextFormat::Ascii, &data, 2, 2);
        assert!(txt.starts_with("row column value\n0 0 1.5\n"));
        let tab = encode_image_text(ImageTextFormat::CsvTab, &data, 2, 2);
        assert!(tab.starts_with("row\tcolumn\tvalue\n0\t0\t1.5\n"));
    }

    #[test]
    fn image_npy_is_a_2d_float32_array() {
        let out = encode_image_npy(&[1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0], 3, 2);
        let hl = u16::from_le_bytes([out[8], out[9]]) as usize;
        let header = std::str::from_utf8(&out[10..10 + hl]).unwrap();
        assert!(header.starts_with("{'descr': '<f4', 'fortran_order': False, 'shape': (2, 3), }"));
        assert_eq!((10 + hl) % 64, 0);
        assert_eq!(&out[10 + hl..10 + hl + 4], &1.0f32.to_le_bytes());
        assert_eq!(out.len(), 10 + hl + 24);
    }
    #[test]
    fn default_filters_are_silx_names_in_silx_order() {
        let names = |k| default_filters(k).map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(
            names(FilterKind::Curve),
            [
                "Curve as Raw ASCII (*.txt)",
                "Curve as \";\"-separated CSV (*.csv)",
                "Curve as \",\"-separated CSV (*.csv)",
                "Curve as tab-separated CSV (*.csv)",
                "Curve as OMNIC CSV (*.csv)",
                "Curve as SpecFile (*.dat)",
                "Curve as NumPy binary file (*.npy)",
                "Curve as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)",
            ]
        );
        assert_eq!(
            names(FilterKind::Curves),
            ["All curves as SpecFile (*.dat)"]
        );
        assert_eq!(
            names(FilterKind::Scatter),
            ["Scatter as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)"]
        );
        assert_eq!(names(FilterKind::Image).len(), 9);
        assert!(names(FilterKind::All).is_empty());
        let f = FileFilters::default();
        assert!(f.appends_to_file("Scatter as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)"));
        assert!(!f.appends_to_file("Curve as SpecFile (*.dat)"));
    }

    #[test]
    fn all_curves_spec_is_one_scan_per_curve_with_one_file_header() {
        let (x, y) = sample();
        let curve = |ylabel| SpecCurve {
            x: &x,
            y: &y,
            xlabel: "x",
            ylabel,
            x_error: None,
            y_error: None,
        };
        let out =
            String::from_utf8(encode_curves_spec("f.dat", &[curve("a"), curve("b")])).unwrap();
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines[0], "#F f.dat");
        assert_eq!(lines.iter().filter(|l| l.starts_with("#F")).count(), 1);
        let scans: Vec<&&str> = lines.iter().filter(|l| l.starts_with("#S")).collect();
        assert_eq!(scans, [&"#S 1 a", &"#S 2 b"]);
        let second = lines.iter().position(|l| *l == "#S 2 b").unwrap();
        assert_eq!(lines[second - 1], "", "a blank line separates scans");
        assert_eq!(
            lines[second + 4],
            format!("{}  {}", format_g7(x[0]), format_g7(y[0]))
        );
        assert_eq!(lines.last(), Some(&""));
    }
}
