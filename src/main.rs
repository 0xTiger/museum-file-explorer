//! Walk through your filesystem as a 3D world.
//!
//! This program is strictly read-only: it lists directories, reads metadata
//! and reads the first few KiB of files for previews (all of an image or
//! audio file, to show or play it). It never writes,
//! creates, moves or deletes anything.
//!
//! Usage: file-viewer-3d [DIRECTORY]

mod audioview;
mod debug;
mod fsread;
mod hud;
mod imageview;
mod layout;
mod noise;
mod pcb;
mod player;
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


    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "File Viewer 3D".into(),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(Explorer::new(start))
        .add_plugins((
            world::WorldPlugin,
            player::PlayerPlugin,
            hud::HudPlugin,
            audioview::AudioViewPlugin,
            imageview::ImageViewPlugin,
            noise::NoisePlugin,
            debug::DebugPlugin,
        ))
        .run();
}
