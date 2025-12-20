use std::path::PathBuf;

use clap::Parser;
use tokio;

mod anilist;
mod network;
mod server;

#[derive(Parser)]
#[command(version, about = "A mini file server that plays videos in your browser written in Rust, held by ductape.", long_about = None)]
struct Cli {
    path: PathBuf,
}

#[tokio::main]
async fn main() {
    let args = Cli::parse();
    let ip = network::get_lan_ip();

    println!("Watch at: {}:8080", ip);

    server::start(args.path).await;
}
