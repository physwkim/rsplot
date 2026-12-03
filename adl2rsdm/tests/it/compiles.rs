//! Fidelity gate: the converter's output must compile against the real `rsdm`.
//!
//! `adl2pydm` can only check that it emits well-formed XML; because `adl2rsdm`
//! emits Rust, we can do far better — *compile* a generated screen against the
//! actual `rsdm`/`rsplot`/`eframe` APIs. This file does exactly that:
//!
//! 1. It `include!`s a committed generated module
//!    (`tests/fixtures/sample_screen.rs`, produced by the converter from
//!    `tests/fixtures/sample.adl`). Because this test crate carries `rsdm`,
//!    `rsplot`, and `eframe` as dev-dependencies, *building this test compiles
//!    the generated `Screen` against the real widget APIs* — if any rsdm
//!    signature drifts, this fails to build. That is the fidelity gate.
//! 2. A drift test re-runs the converter on the same fixture and asserts the
//!    output still matches the committed module byte-for-byte, so the compiled
//!    artifact can never silently fall out of date with the emitter.
//!
//! The fixture exercises a broad widget surface (label / line edit / push button
//! / combo / slider / byte / scale indicator / drawing×3 incl. an arc / time plot
//! / waveform plot / frame, plus a wired CALC visibility gate).

use adl2rsdm::adl_parser::parse;
use adl2rsdm::codegen::{Options, generate};
use adl2rsdm::convert::convert_file;

// Compiling this module IS the gate: the generated `Screen` is type-checked
// against the real rsdm/rsplot/eframe APIs. It is never instantiated here (no
// GPU/window in a unit test), only compiled.
#[allow(dead_code)]
mod sample_screen {
    include!("../fixtures/sample_screen.rs");
}

// The recursive related-display output: root screen + a child `pub mod` per
// target file + the shared open-display runtime, all in one file. Compiling it
// gates the whole related-display emission surface; `tests/it/opens.rs` then
// drives it (click → child opens).
#[allow(dead_code)]
mod rd_screen {
    include!("../fixtures/rd_screen.rs");
}

// R2-64: the related-display `visual` variants that diverge from the default
// menu — a row of buttons, a column of buttons, and an invisible hotspot.
// Compiling this module type-checks the emitted `ui.put`/`allocate_rect` cell
// layout against the real egui APIs, the same fidelity gate as `rd_screen`.
#[allow(dead_code)]
mod rd_visuals_screen {
    include!("../fixtures/rd_visuals_screen.rs");
}

/// The exact options the committed `sample_screen.rs` was generated with; the
/// drift test must match them or it will compare against differently-rendered
/// output.
fn sample_options() -> Options {
    Options {
        macros: vec![("P".to_string(), "DMM1:".to_string())],
        // The sample is committed in absolute mode (CLI `--absolute`) so the
        // compile gate covers the fixed-pixel emission path; the example below
        // covers the default responsive path.
        use_layout: false,
        ..Options::default()
    }
}

#[test]
fn converter_output_matches_the_committed_module() {
    let adl = include_str!("../fixtures/sample.adl");
    let generated = generate(&parse(adl), &sample_options());
    let committed = include_str!("../fixtures/sample_screen.rs");
    assert_eq!(
        generated.source, committed,
        "converter output drifted from tests/fixtures/sample_screen.rs — \
         regenerate it with: cargo run -p adl2rsdm -- \
         adl2rsdm/tests/fixtures/sample.adl -o \
         adl2rsdm/tests/fixtures/sample_screen.rs -m P=DMM1: --absolute"
    );
}

#[test]
fn example_screen_matches_the_committed_module() {
    // The runnable example (`examples/local_panel.rs`) `include!`s
    // `examples/local_panel_screen.rs`; guard it against drift the same way as
    // the fixture above. The example's channels already carry their
    // `loc://`/`fake://` scheme, so it is generated with an empty protocol.
    let adl = include_str!("../../examples/local_panel.adl");
    let options = Options {
        protocol: String::new(),
        // The panel embeds `embed_child.adl`; resolve it from the examples dir so
        // the embedded display inlines exactly as the CLI produced the committed
        // module (the CLI sets `source_dir` to the input's directory).
        source_dir: Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples")),
        // The example uses the default responsive layout, so the runnable panel
        // reflows to fill its window; this also compile-gates the layout-mode
        // emission path against the real rsdm APIs.
        ..Options::default()
    };
    let generated = generate(&parse(adl), &options);
    let committed = include_str!("../../examples/local_panel_screen.rs");
    assert_eq!(
        generated.source, committed,
        "example output drifted from adl2rsdm/examples/local_panel_screen.rs — \
         regenerate it with: cargo run -p adl2rsdm -- \
         adl2rsdm/examples/local_panel.adl -o \
         adl2rsdm/examples/local_panel_screen.rs --protocol \"\""
    );
}

#[test]
fn recursive_conversion_matches_the_committed_module() {
    // The committed `rd_screen.rs` is the recursive driver's output for
    // `rd_parent.adl` (which opens `rd_child.adl`, which cycles back to the
    // parent, plus one missing target): root `Screen` at the top level, the
    // child as `pub mod __rd_rd_child`, the shared `RsdmDisplay`/`OpenDisplay`
    // runtime once, and a report-only fallback for the missing file.
    let input =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rd_parent.adl");
    let options = Options {
        macros: vec![("P".to_string(), "X:".to_string())],
        ..Options::default()
    };
    let converted = convert_file(&input, &options).expect("recursive conversion");
    let committed = include_str!("../fixtures/rd_screen.rs");
    assert_eq!(
        converted.source, committed,
        "recursive output drifted from tests/fixtures/rd_screen.rs — \
         regenerate it with: cargo run -p adl2rsdm -- \
         adl2rsdm/tests/fixtures/rd_parent.adl -o \
         adl2rsdm/tests/fixtures/rd_screen.rs -m P=X:"
    );
    // The one unresolvable target is warned about twice, with complementary
    // detail: by the driver (search locations) and by the emitter (the line,
    // and that the click only logs). Never a silent drop.
    assert_eq!(
        converted.warnings.len(),
        2,
        "unexpected warnings: {:?}",
        converted.warnings
    );
    assert!(
        converted
            .warnings
            .iter()
            .any(|w| w.contains("rd_missing_fixture.adl not found")),
        "{:?}",
        converted.warnings
    );
    assert!(
        converted
            .warnings
            .iter()
            .any(|w| w.contains("no runtime display loader")),
        "{:?}",
        converted.warnings
    );
}

#[test]
fn rd_visuals_matches_the_committed_module() {
    // The committed `rd_visuals_screen.rs` is the converter's output for the
    // row/column/invisible related-display visuals (R2-64); keep it from
    // drifting from the emitter, the same way as the fixtures above. Generated
    // non-recursively (targets left as report-only buttons) so the module is
    // self-contained: it exists only to compile-gate the new cell layout.
    let adl = include_str!("../fixtures/rd_visuals.adl");
    let options = Options {
        protocol: String::new(),
        ..Options::default()
    };
    let generated = generate(&parse(adl), &options);
    let committed = include_str!("../fixtures/rd_visuals_screen.rs");
    assert_eq!(
        generated.source, committed,
        "converter output drifted from tests/fixtures/rd_visuals_screen.rs — \
         regenerate it with: cargo run -p adl2rsdm -- \
         adl2rsdm/tests/fixtures/rd_visuals.adl -o \
         adl2rsdm/tests/fixtures/rd_visuals_screen.rs --protocol \"\""
    );
}

#[test]
fn sample_conversion_warns_only_with_the_informational_visibility_note() {
    let adl = include_str!("../fixtures/sample.adl");
    let generated = generate(&parse(adl), &sample_options());
    // Every widget converts to a real RsDM widget. Three warnings, all
    // informational rather than unsupported gaps: the rectangle's CALC visibility
    // rule wired as a calc:// gate, plus the cartesian plot's two MEDM-default
    // divergences that R3-19 now surfaces — its absent `style` is a POINT_PLOT
    // (MEDM omits the key at that default) and its absent `erase_oldest` is
    // stop-at-n, both rendered by rsdm as a connected-line, full-array plot.
    assert_eq!(
        generated.warnings.len(),
        3,
        "unexpected warnings: {:?}",
        generated.warnings
    );
    assert!(
        generated
            .warnings
            .iter()
            .any(|w| w.contains("dynamic visibility wired"))
    );
    assert!(
        generated
            .warnings
            .iter()
            .any(|w| w.contains("style \"point plot\"")),
        "missing absent-style point-plot warning: {:?}",
        generated.warnings
    );
    assert!(
        generated
            .warnings
            .iter()
            .any(|w| w.contains("erase_oldest stop-at-n")),
        "missing absent-erase_oldest stop-at-n warning: {:?}",
        generated.warnings
    );
}
