//! Walk through your filesystem as a 3D world.
//!
//! This program is strictly read-only: it lists directories, reads metadata
//! and reads the first few KiB of files for previews (all of an image or
//! audio file, to show or play it, and of a glTF model with the buffers and
//! textures it refers to). It never writes,
//! creates, moves or deletes anything, except its own config file (see
//! `config.rs`), which it writes when a setting is changed. For git repositories it runs `git`
//! to list and show their history, which only reads too. In `/proc` it reads
//! the processes' `stat` files once a second while they are in view.
//!
//! Usage: museum-file-explorer [DIRECTORY]

// On Windows, release builds start without a console window next to the game
// window (which also means no log output); debug builds keep it for logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audioview;
mod config;
mod debug;
mod flagstone;
mod fsread;
mod gitlog;
mod hud;
mod imageview;
mod layout;
mod marble;
mod markdown;
mod noise;
mod pcb;
mod pdfview;
mod perf;
mod pile;
mod plant;
mod player;
mod procfs;
mod videoview;
mod world;

use std::path::PathBuf;

use bevy::prelude::*;

use world::Explorer;

fn main() {
    let start = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"));
    let start = start.canonicalize().unwrap_or(start);
    let config = config::Config::load();
    fsread::set_excluded(config.exclude.clone());
    let mut explorer = Explorer::new(start);
    explorer.show_hidden = config.show_hidden;

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Museum File Explorer".into(),
                        present_mode: player::present_mode(config.vsync),
                        ..default()
                    }),
                    ..default()
                })
                // The only assets read from disk are the glTF models the
                // world shows (see `world/models.rs`), which are wherever
                // the folders walked through are, not in a folder of the
                // program's own, and have no `.meta` files to look for.
                .set(bevy::asset::AssetPlugin {
                    unapproved_path_mode: bevy::asset::UnapprovedPathMode::Allow,
                    meta_check: bevy::asset::AssetMetaCheck::Never,
                    ..default()
                }),
        )
        .insert_resource(explorer)
        .insert_resource(config)
        .add_plugins((
            world::WorldPlugin,
            player::PlayerPlugin,
            hud::HudPlugin,
            audioview::AudioViewPlugin,
            imageview::ImageViewPlugin,
            videoview::VideoViewPlugin,
            pdfview::PdfViewPlugin,
            noise::NoisePlugin,
            debug::DebugPlugin,
        ))
        .run();
}
