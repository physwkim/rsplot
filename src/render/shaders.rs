//! Headless WGSL validation for the render shaders.
//!
//! wgpu compiles `shaders/*.wgsl` at runtime via `create_shader_module`, which
//! needs a GPU device. To gate shader correctness *without* a GPU, these tests
//! parse and validate every shader with `naga` (re-exported by `wgpu`, so no
//! extra dependency): [`naga::front::wgsl::parse_str`] then
//! [`naga::valid::Validator`]. A malformed shader — a syntax error, a type
//! mismatch, a bad `@group`/`@binding`, a broken struct layout — fails
//! `cargo nextest` headlessly.
//!
//! naga's uniformity analysis is not Chrome's: an implicit-derivative op after
//! an early `return` in non-uniform control flow passes naga and makes Chrome
//! refuse the pipeline. [`every_module_compiles_in_chrome`] compiles the same
//! modules with headless Chrome's WebGPU; it is ignored by default because it
//! needs a GPU and Playwright.
//!
//! Scope: this proves the WGSL is *well-formed and statically valid*. It does
//! NOT prove draw correctness (pixels, blending, buffer binding offsets) — that
//! is GPU-only. Every `shaders/*.wgsl` file must belong to a module in
//! [`MODULES`]; [`every_shader_file_is_in_a_module`] enforces it.
//!
//! This module is compiled only under `#[cfg(test)]` (see `render/mod.rs`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use egui_wgpu::wgpu::naga;

/// Every shader module the renderers compile, as the files they concatenate,
/// in order (`gpu_curve.rs`, `gpu_image.rs`, `gpu_scene3d.rs`, ...).
const MODULES: &[(&str, &[&str])] = &[
    ("clear", &["clear.wgsl"]),
    ("curve", &["gl_line.wgsl", "curve.wgsl"]),
    ("errorbars", &["gl_line.wgsl", "errorbars.wgsl"]),
    ("fill", &["fill.wgsl"]),
    ("image", &["axis_scale.wgsl", "image.wgsl"]),
    ("image_rgba", &["axis_scale.wgsl", "image_rgba.wgsl"]),
    ("markers", &["markers.wgsl"]),
    ("scene3d", &["scene3d.wgsl"]),
    ("scene3d_blit", &["scene3d_blit.wgsl"]),
    ("scene3d_image", &["scene3d_image.wgsl"]),
    ("scene3d_mesh", &["scene3d_mesh.wgsl"]),
    ("scene3d_points", &["scene3d_points.wgsl"]),
    ("scene3d_slice", &["scene3d_slice.wgsl"]),
    ("scene3d_text", &["scene3d_text.wgsl"]),
    ("scene3d_wide_lines", &["scene3d_wide_lines.wgsl"]),
    ("volume_raycaster", &["volume_raycaster.wgsl"]),
];

fn shader_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/render/shaders")
}

/// The modules' assembled sources, as `create_shader_module` receives them.
fn sources() -> Vec<(&'static str, String)> {
    MODULES
        .iter()
        .map(|(name, files)| {
            let source = files
                .iter()
                .map(|f| {
                    std::fs::read_to_string(shader_dir().join(f))
                        .unwrap_or_else(|e| panic!("{name}: cannot read {f}: {e}"))
                })
                .collect();
            (*name, source)
        })
        .collect()
}

/// Parse + validate one WGSL module; the error carries naga's span-annotated
/// diagnostic so the failing line is named.
fn validate_wgsl(name: &str, source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|e| format!("{name}: WGSL parse failed:\n{}", e.emit_to_string(source)))?;
    let mut validator = naga::valid::Validator::new(
        // Validate everything naga can check statically (expressions, blocks,
        // control-flow uniformity, struct layouts, constants, bindings).
        naga::valid::ValidationFlags::all(),
        // Most permissive capability set: accept anything any backend could
        // support, so a legal shader is never false-rejected.
        naga::valid::Capabilities::all(),
    );
    validator.validate(&module).map(drop).map_err(|e| {
        format!(
            "{name}: WGSL validation failed:\n{}",
            e.emit_to_string(source)
        )
    })
}

#[test]
fn every_module_passes_naga() {
    let failures: Vec<String> = sources()
        .iter()
        .filter_map(|(name, source)| validate_wgsl(name, source).err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn every_shader_file_is_in_a_module() {
    let listed: BTreeSet<&str> = MODULES
        .iter()
        .flat_map(|(_, f)| f.iter().copied())
        .collect();
    let on_disk: BTreeSet<String> = std::fs::read_dir(shader_dir())
        .expect("read the shader directory")
        .map(|e| {
            e.expect("a directory entry")
                .file_name()
                .into_string()
                .unwrap()
        })
        .filter(|f| f.ends_with(".wgsl"))
        .collect();
    let missing: Vec<&String> = on_disk
        .iter()
        .filter(|f| !listed.contains(f.as_str()))
        .collect();
    assert!(missing.is_empty(), "not in MODULES: {missing:?}");
}

/// Run with `RSPLOT_WEBGPU_PYTHON=<a python with playwright> cargo nextest run
/// --run-ignored only -E 'test(every_module_compiles_in_chrome)'`.
#[test]
#[ignore = "needs headless Chrome with WebGPU: set RSPLOT_WEBGPU_PYTHON"]
fn every_module_compiles_in_chrome() {
    let python = std::env::var("RSPLOT_WEBGPU_PYTHON")
        .expect("RSPLOT_WEBGPU_PYTHON names a python that has playwright");
    let dir = std::env::temp_dir().join(format!("rsplot-wgsl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the module directory");
    for (name, source) in sources() {
        std::fs::write(dir.join(format!("{name}.wgsl")), source).expect("write a module");
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/wgsl_chrome_check.py");
    let out = std::process::Command::new(python)
        .arg(script)
        .arg(&dir)
        .output()
        .expect("run the Chrome check");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
