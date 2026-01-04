use std::path::PathBuf;

use clap::Parser;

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

    let web_url = format!("http://{}:8080", ip);
    let iptv_url = format!("http://{}:8080/playlist.m3u", ip);
    
    println!();
    println!("  🍿 RUNAMI - Local Anime Server");
    println!("  ─────────────────────────────────────────");
    println!("  Web Player:  {}", web_url);
    println!("  IPTV:        {}", iptv_url);
    println!();

    server::start(args.path, ip).await;
}
