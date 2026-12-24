//! Fetches remote images the user has allowed.
//!
//! The app fetches them itself, so the page never contacts the sender's server:
//! no cookies, no referrer, and nothing on the local network can be reached.

use crate::transport::network;
use crate::{Error, Result};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

const MAX_IMAGE: usize = 15 * 1024 * 1024;

pub struct Image {
    pub mime: String,
    pub data: Vec<u8>,
}

pub struct ImageFetcher {
    http: reqwest::Client,
}

/// Refuses private addresses at lookup time, so a public name that points at
/// the local network is caught too.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| is_public(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("not a public address".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(v6) => match embedded_v4(v6) {
            Some(v4) => is_public(IpAddr::V4(v4)),
            // Global unicast only, without the documentation range.
            None => v6.segments()[0] & 0xe000 == 0x2000 && v6.segments()[..2] != [0x2001, 0xdb8],
        },
    }
}

fn embedded_v4(v6: Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    let s = v6.segments();
    let low = |hi: u16, lo: u16| std::net::Ipv4Addr::from(((hi as u32) << 16) | lo as u32);
    if let Some(v4) = v6.to_ipv4_mapped() {
        Some(v4)
    } else if s[0] == 0x64 && s[1] == 0xff9b {
        Some(low(s[6], s[7]))
    } else if s[0] == 0x2002 {
        Some(low(s[1], s[2]))
    } else {
        None
    }
}

/// Addresses written as numbers skip the lookup, so check them here.
fn allowed(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(url::Host::Domain(_)) => true,
            Some(url::Host::Ipv4(ip)) => is_public(ip.into()),
            Some(url::Host::Ipv6(ip)) => is_public(ip.into()),
            None => false,
        }
}

impl ImageFetcher {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .dns_resolver(Arc::new(PublicOnly))
            // A proxy would do the lookup itself and skip the check above.
            .no_proxy()
            .referer(false)
            .user_agent("Mozilla/5.0")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() > 5 || !allowed(attempt.url()) {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(network)?;
        Ok(ImageFetcher { http })
    }

    pub async fn fetch(&self, url: &str) -> Result<Image> {
        let url = url::Url::parse(url).map_err(|_| Error::invalid("not an image address"))?;
        if !allowed(&url) {
            return Err(Error::invalid("not a public address"));
        }
        let mut response = self.http.get(url).send().await.map_err(network)?;
        if !response.status().is_success() {
            return Err(Error::Network(response.status().to_string()));
        }
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|m| is_raster(m))
            .ok_or_else(|| Error::invalid("not an image"))?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if data.len() + chunk.len() > MAX_IMAGE {
                return Err(Error::invalid("the image is too large"));
            }
            data.extend_from_slice(&chunk);
        }
        Ok(Image { mime, data })
    }
}

/// SVG is left out because it is a document, not just a picture.
pub fn is_raster(mime: &str) -> bool {
    mime.starts_with("image/") && !mime.contains("svg") && !mime.contains("xml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_allowed() {
        for bad in [
            "http://127.0.0.1/", "http://10.0.0.1/", "http://192.168.1.1/", "http://172.16.0.1/", "http://169.254.169.254/",
            "http://100.64.0.1/", "http://0.0.0.0/", "http://2130706433/", "http://0x7f.1/", "http://[::1]/", "http://[fe80::1]/",
            "http://[fd00::1]/", "http://[::ffff:127.0.0.1]/", "http://[64:ff9b::7f00:1]/", "http://[2002:7f00:1::]/",
            "file:///etc/passwd", "ftp://example.com/",
        ] {
            assert!(!allowed(&url::Url::parse(bad).unwrap()), "{bad}");
        }
        for good in ["https://example.com/a.png", "http://8.8.8.8/", "http://[2606:4700::1111]/"] {
            assert!(allowed(&url::Url::parse(good).unwrap()), "{good}");
        }
    }

    #[tokio::test]
    async fn a_name_that_points_here_is_refused() {
        let (url, seen) = crate::auth::tests::serve(vec![(200, "x")]).await;
        let url = url.replace("127.0.0.1", "localhost");
        assert!(ImageFetcher::new().unwrap().fetch(&url).await.is_err());
        assert!(!seen.is_finished(), "no request may arrive");
        seen.abort();
    }

    #[test]
    fn svg_is_not_a_picture() {
        assert!(is_raster("image/png") && !is_raster("image/svg+xml") && !is_raster("text/html"));
    }
}
