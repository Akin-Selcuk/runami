//! Other Runami servers on the network: the ones found by discovery and the ones the user
//! added by address. Everything they send is untrusted.

use std::collections::HashMap;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::{redirect, Client, Response, StatusCode, Url};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::task::JoinSet;
use tracing::{debug, info, warn};
use urlencoding::encode;

use crate::api::{Anime, AnimeDetail, Info, Library, API_VERSION, APP_NAME};
use crate::config;

pub const DEFAULT_PORT: u16 = 8080;
const DEVICES_FILE: &str = "devices.json";
const MAX_DEVICES: usize = 64;
const MAX_ADDRESSES_PER_DEVICE: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const INFO_TIMEOUT: Duration = Duration::from_secs(4);
/// Phones can take a while to scan a folder.
const LIBRARY_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_INFO_BYTES: usize = 64 * 1024;
const MAX_LIBRARY_BYTES: usize = 8 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

impl Address {
    /// Reads what a user would type or paste: "192.168.1.9", "phone.local:9090" or
    /// "http://192.168.1.9:8080/". `port` is the separate port field, if filled in.
    pub fn parse(input: &str, port: Option<u16>) -> Option<Self> {
        let text = input.trim();
        let text = text.strip_prefix("http://").unwrap_or(text);
        let text = text.strip_suffix('/').unwrap_or(text);

        let (host, typed_port) = if text.parse::<Ipv6Addr>().is_ok() {
            (format!("[{text}]"), None)
        } else {
            match text.rsplit_once(':') {
                Some((host, port)) if !text.ends_with(']') => {
                    (host.to_string(), Some(port.parse().ok()?))
                }
                _ => (text.to_string(), None),
            }
        };
        let port = port.or(typed_port).unwrap_or(DEFAULT_PORT);

        let is_ipv6 = host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .is_some_and(|ip| ip.parse::<Ipv6Addr>().is_ok());
        let is_name = !host.is_empty()
            && host.len() <= 253
            && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if port == 0 || !(is_ipv6 || is_name) {
            return None;
        }

        let address = Self { host: host.to_ascii_lowercase(), port };
        address.base_url().map(|_| address)
    }

    fn base_url(&self) -> Option<Url> {
        Url::parse(&format!("http://{self}/")).ok()
    }
}

/// A server found by mDNS.
struct Found {
    id: String,
    addresses: Vec<Address>,
}

#[derive(Debug, PartialEq)]
pub enum PeerError {
    UnknownDevice,
    Offline,
    TimedOut,
    NotRunami,
    OtherVersion,
    AnimeNotFound,
    Failed(u16),
    TooLarge,
    Unreadable,
}

impl fmt::Display for PeerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDevice => write!(
                f,
                "This device isn't on the network right now. If it has a fixed address, you can add it by hand."
            ),
            Self::Offline => write!(
                f,
                "Offline. Check that Runami is running there and that both devices are on the same network."
            ),
            Self::TimedOut => write!(f, "The device took too long to answer."),
            Self::NotRunami => write!(f, "Something answers at this address, but it isn't Runami."),
            Self::OtherVersion => write!(
                f,
                "This device runs an incompatible version of Runami. Update both to the latest version."
            ),
            Self::AnimeNotFound => write!(f, "This anime is no longer on the device."),
            Self::Failed(status) => write!(f, "The device reported an error (HTTP {status})."),
            Self::TooLarge => write!(f, "The device sent more data than expected."),
            Self::Unreadable => write!(f, "The device sent a reply that Runami can't read."),
        }
    }
}

impl From<reqwest::Error> for PeerError {
    fn from(e: reqwest::Error) -> Self {
        debug!("Request to a device failed: {}", e);
        if e.is_timeout() && !e.is_connect() {
            Self::TimedOut
        } else {
            Self::Offline
        }
    }
}

/// A server that answered and speaks our API version.
pub struct Peer {
    base: Url,
    pub id: String,
    pub name: String,
}

/// One line on the Devices page.
pub struct DeviceStatus {
    /// Identifies the device in our own URLs.
    pub key: String,
    /// Set for devices the user added.
    pub saved: Option<Address>,
    pub address: String,
    pub result: Result<Peer, PeerError>,
}

pub struct Peers {
    client: Client,
    own_id: String,
    file: Option<PathBuf>,
    saved: Mutex<Vec<Address>>,
    /// By mDNS instance name.
    found: Mutex<HashMap<String, Found>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Peers {
    pub fn load(own_id: &str, config_dir: Option<PathBuf>) -> reqwest::Result<Self> {
        let file = config_dir.map(|dir| dir.join(DEVICES_FILE));
        let mut saved = Vec::new();
        if let Some(contents) = file.as_ref().and_then(|file| std::fs::read(file).ok()) {
            match serde_json::from_slice::<Vec<Address>>(&contents) {
                Ok(addresses) => saved = addresses,
                Err(e) => warn!("Ignoring unreadable {}: {}", DEVICES_FILE, e),
            }
        }
        saved.retain(|a| Address::parse(&a.host, Some(a.port)).as_ref() == Some(a));

        // Runami servers never redirect, and a proxy can't reach the local network.
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()?;

        Ok(Self {
            client,
            own_id: own_id.to_string(),
            file,
            saved: Mutex::new(saved),
            found: Mutex::default(),
        })
    }

    fn save(&self, addresses: &[Address]) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Err(std::io::Error::other("no home directory"));
        };
        config::write_file(file, &serde_json::to_vec_pretty(addresses)?)
    }

    pub fn add(&self, address: Address) -> Result<(), String> {
        let mut saved = lock(&self.saved);
        if saved.contains(&address) {
            return Ok(());
        }
        if saved.len() >= MAX_DEVICES {
            return Err("Too many saved devices. Remove one first.".to_string());
        }
        let mut updated = saved.clone();
        updated.push(address);
        self.save(&updated)
            .map_err(|e| format!("Could not save the device: {e}"))?;
        *saved = updated;
        Ok(())
    }

    pub fn remove(&self, address: &Address) -> Result<(), String> {
        let mut saved = lock(&self.saved);
        let mut updated = saved.clone();
        updated.retain(|a| a != address);
        self.save(&updated)
            .map_err(|e| format!("Could not save the change: {e}"))?;
        *saved = updated;
        Ok(())
    }

    /// Records a server announced by mDNS. Anyone on the network can announce anything, so
    /// addresses that would point back at this PC are dropped.
    pub fn found(
        &self,
        fullname: &str,
        id: &str,
        addresses: impl Iterator<Item = Ipv4Addr>,
        port: u16,
    ) {
        if id == self.own_id || !config::is_valid_server_id(id) || port == 0 {
            return;
        }
        let mut addresses: Vec<Ipv4Addr> = addresses
            .filter(|ip| {
                !(ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())
            })
            .collect();
        addresses.sort();
        addresses.truncate(MAX_ADDRESSES_PER_DEVICE);
        if addresses.is_empty() {
            return;
        }
        let addresses = addresses
            .into_iter()
            .map(|ip| Address { host: ip.to_string(), port })
            .collect();

        let mut found = lock(&self.found);
        if found.len() >= MAX_DEVICES && !found.contains_key(fullname) {
            return;
        }
        let device = Found { id: id.to_string(), addresses };
        if found.insert(fullname.to_string(), device).is_none() {
            info!("Found device: {}", fullname.escape_debug());
        }
    }

    pub fn lost(&self, fullname: &str) {
        if lock(&self.found).remove(fullname).is_some() {
            info!("Lost device: {}", fullname.escape_debug());
        }
    }

    /// All known devices with their addresses, saved ones first.
    fn known(&self) -> Vec<(String, Option<Address>, Vec<Address>)> {
        let mut devices: Vec<_> = lock(&self.saved)
            .iter()
            .map(|a| (a.to_string(), Some(a.clone()), vec![a.clone()]))
            .collect();

        let mut found: Vec<(String, Vec<Address>)> = Vec::new();
        for device in lock(&self.found).values() {
            match found.iter_mut().find(|(id, _)| *id == device.id) {
                Some((_, addresses)) => addresses.extend(device.addresses.iter().cloned()),
                None => found.push((device.id.clone(), device.addresses.clone())),
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        devices.extend(found.into_iter().map(|(id, addresses)| (id, None, addresses)));
        devices
    }

    /// Asks every known device whether it is there.
    pub async fn statuses(&self) -> Vec<DeviceStatus> {
        let mut checks = JoinSet::new();
        for (position, (key, saved, addresses)) in self.known().into_iter().enumerate() {
            let client = self.client.clone();
            checks.spawn(async move {
                let expected_id = saved.is_none().then(|| key.clone());
                let result = first_answer(&client, &addresses, expected_id).await;
                let address = match (&result, addresses.first()) {
                    (Ok(peer), _) => peer.address(),
                    (Err(_), Some(address)) => address.to_string(),
                    (Err(_), None) => String::new(),
                };
                (position, DeviceStatus { key, saved, address, result })
            });
        }

        let mut statuses = Vec::new();
        while let Some(result) = checks.join_next().await {
            statuses.extend(result.ok());
        }
        statuses.sort_by_key(|(position, _)| *position);

        // A saved device that was also discovered is listed once.
        let saved_ids: Vec<String> = statuses
            .iter()
            .filter(|(_, status)| status.saved.is_some())
            .filter_map(|(_, status)| status.result.as_ref().ok().map(|peer| peer.id.clone()))
            .collect();
        statuses
            .into_iter()
            .map(|(_, status)| status)
            .filter(|status| status.saved.is_some() || !saved_ids.contains(&status.key))
            .collect()
    }

    pub fn is_own_id(&self, id: &str) -> bool {
        id == self.own_id
    }

    /// Connects to a device from the Devices page. Only known devices are ever contacted.
    pub async fn connect(&self, key: &str) -> Result<Peer, PeerError> {
        let (key, saved, addresses) = self
            .known()
            .into_iter()
            .find(|(known, _, _)| known == key)
            .ok_or(PeerError::UnknownDevice)?;
        first_answer(&self.client, &addresses, saved.is_none().then_some(key)).await
    }

    pub async fn library(&self, peer: &Peer) -> Result<Vec<Anime>, PeerError> {
        let url = peer.api_url("library")?;
        let library: Library =
            get_json(&self.client, url, LIBRARY_TIMEOUT, MAX_LIBRARY_BYTES).await?;
        let mut anime = library.anime;
        for entry in &mut anime {
            entry.cover = peer.resolve_optional(entry.cover.take());
        }
        Ok(anime)
    }

    /// One anime, with every URL made absolute. Episodes without a usable URL are dropped.
    pub async fn anime(&self, peer: &Peer, id: &str) -> Result<AnimeDetail, PeerError> {
        // The URL parser would read these as path navigation, even when encoded.
        if id == "." || id == ".." {
            return Err(PeerError::AnimeNotFound);
        }
        let url = peer.api_url(&format!("anime/{}", encode(id)))?;
        let mut anime: AnimeDetail =
            match get_json(&self.client, url, LIBRARY_TIMEOUT, MAX_LIBRARY_BYTES).await {
                Err(PeerError::Failed(404)) => return Err(PeerError::AnimeNotFound),
                result => result?,
            };

        anime.cover = peer.resolve_optional(anime.cover.take());
        anime.episodes.retain_mut(|episode| {
            episode.thumbnail = peer.resolve_optional(episode.thumbnail.take());
            match resolve_url(&peer.base, &episode.url) {
                Some(url) => {
                    episode.url = url.into();
                    true
                }
                None => {
                    warn!("Ignoring an episode with an invalid URL from {}", peer.address());
                    false
                }
            }
        });
        Ok(anime)
    }
}

impl Peer {
    pub fn address(&self) -> String {
        let port = self.base.port_or_known_default().unwrap_or(DEFAULT_PORT);
        format!("{}:{}", self.base.host_str().unwrap_or_default(), port)
    }

    fn api_url(&self, path: &str) -> Result<Url, PeerError> {
        resolve_url(&self.base, &format!("/api/v1/{path}")).ok_or(PeerError::Unreadable)
    }

    fn resolve_optional(&self, value: Option<String>) -> Option<String> {
        value
            .and_then(|value| resolve_url(&self.base, &value))
            .map(String::from)
    }
}

/// Resolves a root-relative URL against the device that sent it. Anything that could lead
/// to another host is refused.
fn resolve_url(base: &Url, value: &str) -> Option<Url> {
    // URL parsers treat "\" as "/" and skip tabs and line breaks, so "/\host" and
    // "/<tab>/host" mean the same as "//host".
    if !value.starts_with('/')
        || value.starts_with("//")
        || value.contains('\\')
        || value.chars().any(char::is_control)
    {
        return None;
    }
    base.join(value).ok().filter(|url| url.origin() == base.origin())
}

/// Tries all addresses of one device at once, since it may have several network interfaces.
async fn first_answer(
    client: &Client,
    addresses: &[Address],
    expected_id: Option<String>,
) -> Result<Peer, PeerError> {
    let mut attempts = JoinSet::new();
    for base in addresses.iter().filter_map(Address::base_url) {
        let client = client.clone();
        attempts.spawn(async move { check_server(&client, base).await });
    }

    let mut error = PeerError::Offline;
    while let Some(result) = attempts.join_next().await {
        match result {
            Ok(Ok(peer)) if expected_id.as_ref().is_none_or(|id| *id == peer.id) => {
                return Ok(peer);
            }
            // Another server now has this address.
            Ok(Ok(_)) => {}
            // "Offline" says the least, so any other answer is worth more to the user.
            Ok(Err(e)) if e != PeerError::Offline => error = e,
            _ => {}
        }
    }
    Err(error)
}

/// Confirms that a Runami server with our API version answers.
async fn check_server(client: &Client, base: Url) -> Result<Peer, PeerError> {
    let url = resolve_url(&base, "/api/v1/info").ok_or(PeerError::Unreadable)?;
    let value: serde_json::Value = get_json(client, url, INFO_TIMEOUT, MAX_INFO_BYTES)
        .await
        .map_err(|e| match e {
            PeerError::Offline | PeerError::TimedOut => e,
            _ => PeerError::NotRunami,
        })?;

    // Checked before the other fields, which a future version may change.
    if value["app"] != APP_NAME {
        return Err(PeerError::NotRunami);
    }
    if value["api"] != API_VERSION {
        return Err(PeerError::OtherVersion);
    }
    let info: Info = serde_json::from_value(value).map_err(|_| PeerError::Unreadable)?;
    if !config::is_valid_server_id(&info.id) {
        return Err(PeerError::Unreadable);
    }

    let mut peer = Peer { base, id: info.id, name: String::new() };
    let name: String = info
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    peer.name = match name.trim() {
        "" => peer.address(),
        name => name.to_string(),
    };
    Ok(peer)
}

async fn get_json<T: DeserializeOwned>(
    client: &Client,
    url: Url,
    timeout: Duration,
    max_bytes: usize,
) -> Result<T, PeerError> {
    let response = client.get(url).timeout(timeout).send().await?;
    if response.status() != StatusCode::OK {
        return Err(PeerError::Failed(response.status().as_u16()));
    }
    let body = read_limited(response, max_bytes).await?;
    serde_json::from_slice(&body).map_err(|e| {
        debug!("Unreadable reply from a device: {}", e);
        PeerError::Unreadable
    })
}

async fn read_limited(mut response: Response, max_bytes: usize) -> Result<Vec<u8>, PeerError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > max_bytes {
            return Err(PeerError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{response::Redirect, routing::get, Json, Router};
    use serde_json::json;

    #[test]
    fn addresses_are_read_as_typed() {
        for (input, port, expected) in [
            ("192.168.1.9", None, Some("192.168.1.9:8080")),
            (" 192.168.1.9:9090 ", None, Some("192.168.1.9:9090")),
            ("192.168.1.9:80", None, Some("192.168.1.9:80")),
            ("192.168.1.9", Some(9090), Some("192.168.1.9:9090")),
            ("http://Phone.local:8080/", None, Some("phone.local:8080")),
            ("fe80::1", None, Some("[fe80::1]:8080")),
            ("[fe80::1]:9090", None, Some("[fe80::1]:9090")),
            ("", None, None),
            ("192.168.1.9:0", None, None),
            ("192.168.1.9:99999", None, None),
            ("https://192.168.1.9", None, None),
            ("user@192.168.1.9", None, None),
            ("192.168.1.9/admin", None, None),
            ("192.168.1.9?x", None, None),
            ("a b", None, None),
        ] {
            let parsed = Address::parse(input, port).map(|a| a.to_string());
            assert_eq!(parsed.as_deref(), expected, "{input}");
        }
    }

    #[test]
    fn peer_urls_stay_on_the_peer() {
        let base = Url::parse("http://192.168.1.9:8080/").unwrap();
        let url = resolve_url(&base, "/A%20%231%3F/S1/1%25.mkv").unwrap();
        assert_eq!(url.as_str(), "http://192.168.1.9:8080/A%20%231%3F/S1/1%25.mkv");
        assert_eq!(resolve_url(&base, "/a\"b.mkv").unwrap().path(), "/a%22b.mkv");

        for value in [
            "",
            "a.mkv",
            "//evil.example/a.mkv",
            "///evil.example/a.mkv",
            "/\\evil.example/a.mkv",
            "\\\\evil.example/a.mkv",
            "/\t/evil.example/a.mkv",
            "/\n/evil.example/a.mkv",
            " //evil.example/a.mkv",
            "http://evil.example/a.mkv",
            "http://192.168.1.9:8080/a.mkv",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            assert!(resolve_url(&base, value).is_none(), "{value:?}");
        }
    }

    #[test]
    fn saved_devices_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("runami-devices-{}", std::process::id()));
        let address = Address::parse("192.168.1.9", None).unwrap();

        let peers = Peers::load("me", Some(dir.clone())).unwrap();
        peers.add(address.clone()).unwrap();
        peers.add(address.clone()).unwrap();
        let peers = Peers::load("me", Some(dir.clone())).unwrap();
        assert_eq!(*lock(&peers.saved), vec![address.clone()]);

        peers.remove(&address).unwrap();
        let peers = Peers::load("me", Some(dir.clone())).unwrap();
        assert!(lock(&peers.saved).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn announcements_are_checked() {
        let peers = Peers::load("me", None).unwrap();
        let ip = |text: &str| [text.parse().unwrap()].into_iter();
        peers.found("own", "me", ip("192.168.1.7"), 8080);
        peers.found("bad-id", "../x", ip("192.168.1.8"), 8080);
        peers.found("loopback", "a", ip("127.0.0.1"), 631);
        assert!(peers.known().is_empty());

        peers.found("phone", "b", ip("192.168.1.9"), 8080);
        assert_eq!(peers.known()[0].0, "b");
        peers.lost("phone");
        assert!(peers.known().is_empty());
    }

    async fn serve(router: Router) -> Peers {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await });
        let peers = Peers::load("me", None).unwrap();
        lock(&peers.saved).push(Address { host: "127.0.0.1".into(), port });
        peers
    }

    async fn connect(peers: &Peers) -> Result<Peer, PeerError> {
        let key = lock(&peers.saved)[0].to_string();
        peers.connect(&key).await
    }

    fn info_route(info: serde_json::Value) -> Router {
        Router::new().route("/api/v1/info", get(move || async move { Json(info) }))
    }

    #[tokio::test]
    async fn other_servers_are_told_apart() {
        let not_runami = serve(info_route(json!({"hello": 1}))).await;
        assert_eq!(connect(&not_runami).await.err(), Some(PeerError::NotRunami));

        let missing = serve(Router::new()).await;
        assert_eq!(connect(&missing).await.err(), Some(PeerError::NotRunami));

        let newer = serve(info_route(json!({"app": "runami", "api": 2}))).await;
        assert_eq!(connect(&newer).await.err(), Some(PeerError::OtherVersion));

        let redirect = Router::new()
            .route("/api/v1/info", get(|| async { Redirect::temporary("/real") }))
            .route("/real", get(|| async { Json(json!({"app": "runami", "api": 1})) }));
        let redirect = serve(redirect).await;
        assert_eq!(connect(&redirect).await.err(), Some(PeerError::NotRunami));

        assert_eq!(redirect.connect("192.0.2.1:80").await.err(), Some(PeerError::UnknownDevice));
    }

    #[tokio::test]
    async fn peer_data_is_resolved_and_filtered() {
        let info = json!({"app": "runami", "api": 1, "id": "x", "name": "Pho\nne", "new": true});
        let episode = |id: &str, url: &str| {
            json!({"id": id, "fileName": id, "season": null, "url": url,
                   "thumbnail": "//evil.example/x.jpg", "size": 1})
        };
        let anime = json!({
            "id": "A", "title": "A", "cover": "/covers/A.jpg", "playlist": null,
            "episodes": [episode("1", "/A/1.mkv"), episode("2", "http://evil.example/2.mkv")],
        });
        let router = info_route(info)
            .route("/api/v1/anime/A", get(move || async move { Json(anime) }))
            .route("/api/v1/library", get(|| async { "x".repeat(MAX_LIBRARY_BYTES + 1) }));
        let peers = serve(router).await;

        let peer = connect(&peers).await.ok().unwrap();
        assert_eq!(peer.name, "Phone");
        let anime = peers.anime(&peer, "A").await.unwrap();
        let base = format!("http://{}", peer.address());
        assert_eq!(anime.cover, Some(format!("{base}/covers/A.jpg")));
        assert_eq!(anime.episodes.len(), 1);
        assert_eq!(anime.episodes[0].url, format!("{base}/A/1.mkv"));
        assert_eq!(anime.episodes[0].thumbnail, None);

        assert_eq!(peers.anime(&peer, "B").await.err(), Some(PeerError::AnimeNotFound));
        assert_eq!(peers.library(&peer).await.err(), Some(PeerError::TooLarge));
    }
}
