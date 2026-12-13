# rsplot

**silx-style scientific plotting for [egui](https://github.com/emilk/egui), rendered with [wgpu](https://github.com/gfx-rs/wgpu).**

`rsplot` ports [silx](https://www.silx.org/)'s `silx.gui.plot` (and its plot3d
scene widgets) to Rust: GPU-rendered data items (images, curves, scatters,
meshes, volumes) under egui-drawn chrome (axes, grid, colorbar, legend,
toolbars, dialogs), following silx's behaviour closely. Parity is tracked in
[`doc/parity-roadmap.md`](doc/parity-roadmap.md).

The workspace also holds [`rsdm`](rsdm/), PyDM-style EPICS display widgets
built on rsplot, and [`adl2rsdm`](adl2rsdm/), which converts MEDM `.adl`
screens to rsdm code.

## Gallery

| | |
| :---: | :---: |
| ![PlotWidget](doc/images/plot_widget.png) | ![Plot2D](doc/images/plot2d.png) |
| **PlotWidget** — image, curve overlay, legend, stats | **Plot2D** — image with a mask overlay |
| ![ImageView](doc/images/image_view.png) | ![ScatterView](doc/images/scatter_view.png) |
| **ImageView** — image with side profiles | **ScatterView** — value-coloured scatter |
| ![StackView](doc/images/stack_view.png) | ![CompareImages](doc/images/compare_images.png) |
| **StackView** — volume browsed as frames | **CompareImages** — A / B split |
| ![FitWidget](doc/images/fit_widget.png) | ![ROI manager](doc/images/roi_manager.png) |
| **FitWidget** — iterative curve fit | **ROI manager** — styled, named ROIs |
| ![ScalarFieldView](doc/images/scalar_field_view.png) | ![3D mesh & volumes](doc/images/scene3d_mesh.png) |
| **ScalarFieldView** — iso-surface | **3D mesh & volumes** |
| ![3D scatter](doc/images/scene3d_scatter.png) | |
| **3D scatter** | |

The images are captured headlessly by `cargo run --example gallery`.

## Requirements

- Rust 1.95 or later.
- egui / egui-wgpu **0.38** on the wgpu renderer (rsplot draws through an
  `egui_wgpu` paint callback). `rsplot::egui` and `rsplot::egui_wgpu`
  re-export the matching versions.
- A few labels use glyphs egui's bundled fonts lack (`→`, `─ ╌ ┈`, `═`).
  eframe's default `system_fonts` feature finds them on native; elsewhere add
  a broad-coverage font such as DejaVu Sans as the last font of each family.

## Quick start

```rust
use eframe::egui;
use rsplot::Plot1D;

struct DemoApp {
    plot: Plot1D,
}

impl eframe::App for DemoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            self.plot.show_toolbar(ui);
            self.plot.show(ui);
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "rsplot demo",
        options,
        Box::new(|cc| {
            let rs = cc.wgpu_render_state.as_ref().expect("wgpu renderer");
            let mut plot = Plot1D::new(rs, 0);
            let x: Vec<f64> = (0..400).map(|i| i as f64 * 0.025).collect();
            let y: Vec<f64> = x.iter().map(|v| v.sin()).collect();
            plot.add_curve_with_legend(&x, &y, egui::Color32::LIGHT_BLUE, "sin");
            Ok(Box::new(DemoApp { plot }))
        }),
    )
}
```

## Widgets

| Widget | Use it for |
| ------ | ---------- |
| `PlotWidget` / `PlotWindow` | The silx item API: curves, images, markers, shapes, ROIs. |
| `Plot1D` / `Plot2D` | Curve-first / image-first views. |
| `ImageView` | An image with side profiles and a radar overview. |
| `ScatterView` | Value-coloured scatter with a mask and position readout. |
| `StackView` / `ImageStack` | Volumes and image stacks browsed frame by frame. |
| `CompareImages` / `ComplexImageView` | Two-image comparison; complex-valued images. |
| `SceneWidget` / `SceneWindow` / `ScalarFieldView` | 3D scenes, iso-surfaces and cut planes. |

`PlotView` gives direct control over GPU uploads around a bare `Plot` model.

## Examples

`cargo run --example <name>` runs any of the examples in
[`examples/`](examples/); the `high_level_*` ones mirror silx's own examples
(mapping in [`doc/high-level-api.md`](doc/high-level-api.md)). Design notes
are in [`doc/design.md`](doc/design.md).

## License

MIT OR Apache-2.0, at your option.
