//! 无复杂持久状态的独立工具命令集合。

pub(crate) mod archive_guard;
mod beatmap_preview;
mod file_associations;
mod gamma;
mod lazer_dedupe;
mod lazer_disk_usage;
mod mania_converter;
mod mania_lanes;
mod models;
mod pp_calc;
mod video_fix;

pub use beatmap_preview::{
    generate_beatmap_preview, inspect_beatmap_preview, open_beatmap_preview_output,
    read_beatmap_preview_output, save_beatmap_preview_output,
};
pub use file_associations::{
    get_default_file_clients, open_local_resource_in_explorer, set_default_file_client,
};
pub use gamma::set_display_gamma;
pub use lazer_dedupe::{cancel_lazer_dedupe, dedupe_lazer_files};
pub use lazer_disk_usage::get_lazer_disk_usage;
pub use mania_converter::{convert_mania_beatmaps, inspect_mania_lanes, reduce_mania_lanes};
pub use pp_calc::calculate_beatmap_pp;
pub use video_fix::{cancel_video_fix, fix_osu_videos, scan_osu_videos};
