// SPDX-License-Identifier: GPL-3.0-or-later
//! `stabilis` command line.

use anyhow::Result;
use clap::{Parser, Subcommand};

mod plan;
mod probe;
mod render;

#[derive(Parser)]
#[command(
    name = "stabilis",
    version,
    about = "Gyro-metadata video stabilization tools"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Summarize the motion metadata recorded in Sony clips.
    Probe(probe::Args),
    /// Show the crop and smoothing clips would get, without rendering them.
    Plan(plan::Args),
    /// Stabilize a clip on the CPU and write ProRes 422 HQ (reference renderer).
    Render(render::Args),
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Probe(args) => probe::run(args),
        Command::Plan(args) => plan::run(args),
        Command::Render(args) => render::run(args),
    }
}
