//! egui widgets.
//!
//! [`plot_widget::PlotView`] hosts a plot inside an egui `Ui`: it draws the
//! chrome, handles interaction, and registers the wgpu paint callback for the
//! data area. Chrome drawing and interaction land in later milestones
//! (`doc/design.md` §8).

pub mod actions;
pub mod alpha_slider;
pub mod background_widget;
pub mod chrome;
pub mod colorbar;
pub mod colormap_dialog;
pub mod complex_image_view;
pub mod curve_legends_widget;
pub mod curves_roi_widget;
pub mod detached;
pub mod dock;
pub mod fit_widget;
pub mod form;
pub mod fusion_slider;
pub mod high_level;
pub mod histogram_colorbar;
pub(crate) mod icons;
pub mod image_stack;
pub mod interaction;
pub(crate) mod item_view;
pub mod items_selection_dialog;
pub mod legend_selector;
pub(crate) mod legend_symbol;
pub mod limits_widget;
pub mod mask_tools;
pub(crate) mod memo;
pub mod palette;
pub(crate) mod plot_font;
pub use plot_font::BOLD_FAMILY_NAME;
pub mod plot_widget;
pub mod position_info;
pub mod print_dialog;
pub mod print_preview;
pub(crate) mod print_setup;
pub mod profile_manager;
pub mod profile_window;
#[doc(hidden)]
pub mod qt_color;
#[doc(hidden)]
pub mod qt_font_metrics;
pub mod radar_view;
pub mod range_slider;
pub mod roi_manager;
pub mod roi_stats;
pub mod roi_stats_widget;
pub mod scalar_field_properties;
pub mod scalar_field_view;
pub mod scatter_mask;
pub mod scene_param_tree;
pub mod scene_position_info;
pub mod scene_video;
pub mod scene_widget;
pub mod scene_window;
pub mod stack_profile_window;
pub mod stats_widget;
pub mod sync;
pub mod tool_buttons;
pub mod toolbars;
pub mod volume_raycaster;
