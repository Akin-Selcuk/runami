use std::path::PathBuf;

use clap::Parser;

mod anilist;
mod api;
mod client;
mod config;
mod discovery;
mod guard;
mod mpv;
mod network;
mod pages;
mod peers;
mod server;
mod titles;
mod transcode;

#[derive(Parser)]
#[command(version, about = "A mini file server that plays videos in your browser written in Rust, held by ductape.", long_about = None)]
struct Cli {
    /// Anime library folder [default: ~/Anime]
    path: Option<PathBuf>,
    #[arg(short, long, default_value_t = 8080)]
    port: u16,
    #[arg(long, default_value_t = false)]
    cors_any: bool,
    /// Transcode playlist streams to H.264 with burned-in subtitles (needs ffmpeg)
    #[arg(long, default_value_t = false)]
    transcode: bool,
    /// Don't announce this server on the network or look for others
    #[arg(long, default_value_t = false)]
    no_discovery: bool,
}

#[tokio::main]
async fn main() {
    let args = Cli::parse();
    let path = match args.path.clone().or_else(default_library) {
        Some(path) => path,
        None => {
            eprintln!("❌ No home directory found. Usage: runami <PATH>");
            std::process::exit(1);
        }
    };
    let ip = network::get_lan_ip();

    let web_url = format!("http://{}:{}", ip, args.port);
    let iptv_url = format!("http://{}:{}/playlist.m3u", ip, args.port);
    
    println!();
    println!("  🍿 RUNAMI - Local Anime Server");
    println!("  ─────────────────────────────────────────");
    println!("  On this PC:  http://localhost:{}", args.port);
    println!("  Web Player:  {}", web_url);
    println!("  IPTV:        {}", iptv_url);
    println!();

    server::start(args, path, ip).await;
}

fn default_library() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join("Anime"))
}
