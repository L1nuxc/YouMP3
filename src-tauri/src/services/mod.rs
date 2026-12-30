pub mod catalog;
pub mod catalog_providers;
pub mod firebase_sync;
pub mod identity;
pub mod import_external;
pub mod jobs;
pub mod lyrics;
pub mod prewarm;
pub mod resolver;
pub mod soundcloud;
pub mod wave;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, Default)]
pub struct ProxyConfig {
    pub url: Option<String>,
    pub bypass: Vec<String>,
}

/// Custom DNS resolver that prioritizes IPv4 for all hosts and strictly prefers IPv4
/// for `*.googlevideo.com` so `Flowseal/zapret` (`GooglevideoWS` / `wssize`) IPv4 rules
/// match reliably instead of stalling on IPv6 blackholes.
#[derive(Debug, Default)]
pub struct Ipv4PreferringResolver;

impl Resolve for Ipv4PreferringResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let mut v4: Vec<SocketAddr> = Vec::new();
            let mut v6: Vec<SocketAddr> = Vec::new();
            for addr in addrs {
                if addr.is_ipv4() {
                    v4.push(addr);
                } else {
                    v6.push(addr);
                }
            }
            let lower = host.to_ascii_lowercase();
            let is_googlevideo =
                lower == "googlevideo.com" || lower.ends_with(".googlevideo.com");
            let ordered: Vec<SocketAddr> = if is_googlevideo && !v4.is_empty() {
                v4
            } else {
                v4.extend(v6);
                v4
            };
            let iter: Addrs = Box::new(ordered.into_iter());
            Ok(iter)
        })
    }
}

/// Normalize a Windows `ProxyServer` value (which may be `host:port`, `scheme://host:port`,
/// or `http=host:port;https=host:port;socks=host:port`) into a valid proxy URL for `reqwest`.
pub fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        let mut socks_val = None;
        for part in trimmed.split(';') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "https" => https_val = Some(val.to_string()),
                "http" => http_val = Some(val.to_string()),
                "socks" | "socks5" | "socks4" => socks_val = Some(val.to_string()),
                _ => {}
            }
        }
        if let Some(v) = https_val.or(http_val) {
            return Some(normalize_proxy_url(&v, "http"));
        }
        if let Some(v) = socks_val {
            return Some(normalize_proxy_url(&v, "socks5h"));
        }
        return None;
    }
    Some(normalize_proxy_url(trimmed, "http"))
}

fn normalize_proxy_url(raw: &str, default_scheme: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains("://") {
        // Upgrade plain socks5:// to socks5h:// so remote DNS resolves through the VPN/proxy
        if let Some(rest) = trimmed.strip_prefix("socks5://") {
            return format!("socks5h://{rest}");
        }
        trimmed.to_string()
    } else {
        format!("{default_scheme}://{trimmed}")
    }
}

fn parse_bypass_list(raw: &str) -> Vec<String> {
    raw.split([';', ','])
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "<local>")
        .collect()
}

pub fn should_bypass_proxy(host: &str, bypass: &[String]) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h == "127.0.0.1"
        || h == "::1"
        || h == "[::1]"
        || h.starts_with("127.")
    {
        return true;
    }
    for rule in bypass {
        if rule == &h {
            return true;
        }
        if let Some(suffix) = rule.strip_prefix("*.") {
            if h == suffix || h.ends_with(&format!(".{suffix}")) {
                return true;
            }
        } else if let Some(prefix) = rule.strip_suffix('*') {
            if h.starts_with(prefix) {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
fn read_windows_system_proxy() -> ProxyConfig {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(settings) =
        hkcu.open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
    else {
        return ProxyConfig::default();
    };
    let enabled: u32 = settings.get_value("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return ProxyConfig::default();
    }
    let server: String = settings.get_value("ProxyServer").unwrap_or_default();
    let override_raw: String = settings.get_value("ProxyOverride").unwrap_or_default();
    ProxyConfig {
        url: parse_windows_proxy_server(&server),
        bypass: parse_bypass_list(&override_raw),
    }
}

#[cfg(not(windows))]
fn read_windows_system_proxy() -> ProxyConfig {
    ProxyConfig::default()
}

/// Detect active proxy in priority order:
/// 1. Explicit manual proxy (`Settings.proxy`)
/// 2. `YOUMP3_PROXY` / `ALL_PROXY` / `HTTPS_PROXY` / `HTTP_PROXY` environment variable
/// 3. Windows System Proxy from `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`
///    (auto-detects Hiddify, v2rayN, Nekoray, Clash, etc. in System Proxy mode).
pub fn detect_system_proxy(manual_override: Option<&str>) -> ProxyConfig {
    if let Some(m) = manual_override.map(str::trim).filter(|s| !s.is_empty()) {
        return ProxyConfig {
            url: parse_windows_proxy_server(m),
            bypass: vec![],
        };
    }
    for var in ["YOUMP3_PROXY", "ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"] {
        if let Ok(val) = std::env::var(var) {
            if let Some(parsed) = parse_windows_proxy_server(&val) {
                let no_proxy = std::env::var("NO_PROXY").unwrap_or_default();
                return ProxyConfig {
                    url: Some(parsed),
                    bypass: parse_bypass_list(&no_proxy),
                };
            }
        }
    }
    read_windows_system_proxy()
}

fn apply_proxy_and_dns(
    mut builder: reqwest::ClientBuilder,
    manual_proxy: Option<&str>,
) -> reqwest::ClientBuilder {
    builder = builder.dns_resolver(Arc::new(Ipv4PreferringResolver));
    let cfg = detect_system_proxy(manual_proxy);
    if let Some(proxy_url) = cfg.url {
        if Url::parse(&proxy_url).is_ok() {
            let bypass = cfg.bypass;
            let p = reqwest::Proxy::custom(move |url| {
                let host = url.host_str().unwrap_or("");
                if should_bypass_proxy(host, &bypass) {
                    None
                } else {
                    Some(proxy_url.clone())
                }
            });
            builder = builder.proxy(p);
        }
    }
    builder
}

pub fn build_http_client() -> reqwest::Client {
    build_http_client_with_proxy(None)
}

pub fn build_http_client_with_proxy(manual_proxy: Option<&str>) -> reqwest::Client {
    let builder = reqwest::Client::builder()
        .pool_max_idle_per_host(16)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(20))
        .connect_timeout(Duration::from_millis(3000));
    apply_proxy_and_dns(builder, manual_proxy)
        .build()
        .expect("Failed to build reqwest client")
}

pub fn build_no_redirect_client() -> reqwest::Client {
    build_no_redirect_client_with_proxy(None)
}

pub fn build_no_redirect_client_with_proxy(manual_proxy: Option<&str>) -> reqwest::Client {
    let builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(12)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(20))
        .connect_timeout(Duration::from_millis(3000));
    apply_proxy_and_dns(builder, manual_proxy)
        .build()
        .expect("Failed to build no-redirect reqwest client")
}

pub fn build_media_client_with_proxy(manual_proxy: Option<&str>) -> reqwest::Client {
    let builder = reqwest::Client::builder()
        .pool_max_idle_per_host(24)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(15))
        .connect_timeout(Duration::from_millis(2200));
    apply_proxy_and_dns(builder, manual_proxy)
        .build()
        .expect("Failed to build media reqwest client")
}

/// Direct `.no_proxy()` client used as an automatic YouTube InnerTube + googlevideo fallback
/// when a VPN/system proxy IP is flagged with `LOGIN_REQUIRED: Sign in to confirm you're not a bot`.
pub fn build_direct_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .dns_resolver(Arc::new(Ipv4PreferringResolver))
        .pool_max_idle_per_host(24)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(15))
        .connect_timeout(Duration::from_millis(2500))
        .build()
        .expect("Failed to build direct reqwest client")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_windows_proxy_parsing_and_bypass() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:10808").as_deref(),
            Some("http://127.0.0.1:10808")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:2080;https=127.0.0.1:2081").as_deref(),
            Some("http://127.0.0.1:2081")
        );
        assert_eq!(
            parse_windows_proxy_server("socks=127.0.0.1:10808").as_deref(),
            Some("socks5h://127.0.0.1:10808")
        );
        assert_eq!(
            parse_windows_proxy_server("socks5://127.0.0.1:10808").as_deref(),
            Some("socks5h://127.0.0.1:10808")
        );
        assert_eq!(parse_windows_proxy_server("  "), None);

        let bypass = parse_bypass_list("*.local;example.com;<local>");
        assert!(should_bypass_proxy("127.0.0.1", &bypass));
        assert!(should_bypass_proxy("localhost", &bypass));
        assert!(should_bypass_proxy("foo.local", &bypass));
        assert!(should_bypass_proxy("example.com", &bypass));
        assert!(!should_bypass_proxy("rr1---sn-abc.googlevideo.com", &bypass));
    }
}
