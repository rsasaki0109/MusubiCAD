mod agent;
mod animate;
mod bom;
mod commands;
mod curve_edit;
mod diff;
mod drawing;
mod dxf_import;
mod export;
mod git_driver;
mod git_workflow;
mod import;
mod joint_animation;
mod library_cmd;
mod material_diff;
mod mcp;
mod mesh;
mod mesh_formats;
mod new;
mod patch;
mod pick;
mod plugin;
mod policy_check;
mod preview;
mod reach;
mod regen;
mod review;
mod review_gif;
mod robot_api;
mod scene_query;
mod stl_import;
mod sweep_animation;
mod topo_sync;
mod urdf;
mod view;
mod web_viewer;

fn main() {
    if let Err(err) = commands::run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

mod offset;

mod articulation;
mod joint_pose;
mod projected_sketch;
