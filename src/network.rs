use local_ip_address::local_ip;

pub fn get_lan_ip() -> std::net::IpAddr {
    let local_ip = local_ip();

    if let Ok(local_ip_address) = local_ip {
        local_ip_address
    } else {
        panic!("Couldn't get local ip!")
    }
}
