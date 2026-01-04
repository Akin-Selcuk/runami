use local_ip_address::local_ip;
use std::net::IpAddr;

pub fn get_lan_ip() -> IpAddr {
    match local_ip() {
        Ok(ip) => ip,
        Err(e) => {
            eprintln!("\n❌ Failed to detect LAN IP address: {}", e);
            eprintln!("Falling back to localhost (127.0.0.1)");
            eprintln!("Other devices on your network won't be able to connect.\n");
            IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1))
        }
    }
}
