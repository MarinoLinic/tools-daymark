#[cfg(windows)]
#[path = "native_windows.rs"]
mod platform;
#[cfg(not(windows))]
#[path = "native_portable.rs"]
mod platform;

pub use platform::*;

pub fn parse_domain(value: &str) -> String {
    parse_address(value, false).0
}
fn parse_address(value: &str, youtube: bool) -> (String, Option<String>) {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Default::default();
    }
    let text = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let Ok(url) = url::Url::parse(&text) else {
        return Default::default();
    };
    if !["http", "https"].contains(&url.scheme()) {
        return Default::default();
    }
    let host = url.host_str().unwrap_or("").trim_end_matches('.');
    if !host.contains('.') {
        return Default::default();
    }
    let domain = host
        .strip_prefix("www.")
        .unwrap_or(host)
        .to_ascii_lowercase();
    let video_id = (youtube
        && url.scheme() == "https"
        && host == "www.youtube.com"
        && url.path() == "/watch"
        && url.port().is_none())
    .then(|| {
        url.query_pairs()
            .find(|(key, value)| key == "v" && crate::youtube::token(value, 11))
            .map(|(_, value)| value.into_owned())
    })
    .flatten();
    (domain, video_id)
}
