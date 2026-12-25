use std::path::PathBuf;

use clap::Parser;

mod anilist;
mod network;
mod server;
mod transcode;

#[derive(Parser)]
#[command(version, about = "A mini file server that plays videos in your browser written in Rust, held by ductape.", long_about = None)]
struct Cli {
    path: PathBuf,
    #[arg(short, long, default_value_t = 8080)]
    port: u16,
    #[arg(long, default_value_t = false)]
    cors_any: bool,
    /// Transcode playlist streams to H.264 with burned-in subtitles (needs ffmpeg)
    #[arg(long, default_value_t = false)]
    transcode: bool,
}

#[tokio::main]
async fn main() {
    let args = Cli::parse();
    let ip = network::get_lan_ip();

    let web_url = format!("http://{}:{}", ip, args.port);
    let iptv_url = format!("http://{}:{}/playlist.m3u", ip, args.port);
    
    println!();
    println!("  🍿 RUNAMI - Local Anime Server");
    println!("  ─────────────────────────────────────────");
    println!("  Web Player:  {}", web_url);
    println!("  IPTV:        {}", iptv_url);
    println!();

    server::start(args.path, ip, args.port, args.cors_any, args.transcode).await;
}
