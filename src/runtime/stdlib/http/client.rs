use super::*;

// ============================================================================
// orb:http (fetch + serve)
// ============================================================================

/// DNS resolver that filters out private/loopback/link-local/metadata IPs at
/// connect time, preventing DNS-rebinding TOCTOU between pre-check and connect.
struct SafeDnsResolver;

impl reqwest::dns::Resolve for SafeDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = name.as_str();
            let addrs = tokio::net::lookup_host((host, 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let safe: Vec<std::net::SocketAddr> = addrs
                .filter(|addr| !is_blocked_fetch_ip(&addr.ip()))
                .collect();
            if safe.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "http.fetch: '{host}' resolved only to blocked private/internal addresses"
                    ),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let iter: reqwest::dns::Addrs = Box::new(safe.into_iter());
            Ok(iter)
        })
    }
}

pub(super) fn shared_http_client() -> Result<&'static reqwest::Client, mlua::Error> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("ob/", env!("CARGO_PKG_VERSION")))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(64)
            .pool_idle_timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .dns_resolver(Arc::new(SafeDnsResolver))
            .redirect(fetch_redirect_policy())
            .build()
            .map_err(|e| format!("http.fetch: {e}"))
    });
    res.as_ref()
        .map_err(|e| mlua::Error::RuntimeError(e.clone()))
}

/// The client for `http.fetch(url, { allow_private = true })`: no destination check and no redirects.
pub(super) fn shared_private_http_client() -> Result<&'static reqwest::Client, mlua::Error> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("ob/", env!("CARGO_PKG_VERSION")))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(64)
            .pool_idle_timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            // No redirects: the destination check is off for this client, so a redirect could
            // carry the request somewhere the caller never opted into (the metadata service).
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("http.fetch: {e}"))
    });
    res.as_ref()
        .map_err(|e| mlua::Error::RuntimeError(e.clone()))
}

/// Hostnames that always point at the machine itself or at cloud metadata.
pub(super) const SSRF_BLOCKED_HOSTS: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    "ip6-localhost",
    "metadata",
    "metadata.google.internal",
    "metadata.goog",
    "instance-data",
];

/// Whether an IP address must not be reached by `http.fetch`.
///
/// Blocking loopback, private, link-local and multicast addresses is what
/// stops a request built from user input from reaching the machine itself,
/// the local network or the cloud metadata service.
fn is_blocked_fetch_ip(ip: &std::net::IpAddr) -> bool {
    // `IpAddr::is_private` and `is_broadcast` are still unstable, so the
    // ranges are checked explicitly.
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_multicast()
                // 10.0.0.0/8
                || v4.octets()[0] == 10
                // 172.16.0.0/12
                || (v4.octets()[0] == 172 && (16..=31).contains(&v4.octets()[1]))
                // 192.168.0.0/16
                || (v4.octets()[0] == 192 && v4.octets()[1] == 168)
                // 169.254.0.0/16 (includes the cloud metadata address)
                || (v4.octets()[0] == 169 && v4.octets()[1] == 254)
                // 100.64.0.0/10 (carrier-grade NAT)
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
                // 0.0.0.0/8
                || v4.octets()[0] == 0
                // 127.0.0.0/8
                || v4.octets()[0] == 127
                // 224.0.0.0/4 and 240.0.0.0/4
                || v4.octets()[0] >= 224
        }
        std::net::IpAddr::V6(v6) => {
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 — unique local
                || (seg[0] & 0xfe00) == 0xfc00
                // fe80::/10 — link local
                || (seg[0] & 0xffc0) == 0xfe80
                // ::ffff:0:0/96 — IPv4-mapped, checked through the v4 rules
                || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0xffff)
        }
    }
}

/// Validates the destination of an outgoing request.
///
/// The host is resolved and **every** address it maps to is checked, so a
/// name that resolves to an internal address is rejected. This runs before
/// the request, and the redirect policy re-applies it to each hop.
pub(super) async fn check_fetch_destination(url: &str) -> Result<(), mlua::Error> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch: invalid URL '{url}': {e}")))?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "http.fetch: the '{other}' scheme is not allowed"
            )));
        }
    }

    let Some(host) = parsed.host_str() else {
        return Err(mlua::Error::RuntimeError(format!(
            "http.fetch: '{url}' has no host"
        )));
    };

    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    let lowered = host.to_ascii_lowercase();

    if SSRF_BLOCKED_HOSTS.contains(&lowered.as_str()) {
        return Err(mlua::Error::RuntimeError(format!(
            "http.fetch: the destination '{host}' is not allowed"
        )));
    }

    // A literal address is checked directly.
    if let Ok(ip) = lowered.parse::<std::net::IpAddr>() {
        if is_blocked_fetch_ip(&ip) {
            return Err(mlua::Error::RuntimeError(format!(
                "http.fetch: the destination '{host}' is not allowed"
            )));
        }
        return Ok(());
    }

    // Otherwise resolve the name and check every address it maps to.
    let addrs = tokio::net::lookup_host((host, parsed.port_or_known_default().unwrap_or(443)))
        .await
        .map_err(|e| {
            mlua::Error::RuntimeError(format!("http.fetch: could not resolve '{host}': {e}"))
        })?;

    let mut checked = 0usize;
    for addr in addrs {
        checked += 1;
        if is_blocked_fetch_ip(&addr.ip()) {
            return Err(mlua::Error::RuntimeError(format!(
                "http.fetch: the destination '{host}' resolves to an address that is not allowed"
            )));
        }
    }
    if checked == 0 {
        return Err(mlua::Error::RuntimeError(format!(
            "http.fetch: '{host}' did not resolve to any address"
        )));
    }
    Ok(())
}

/// A redirect policy that refuses to follow a redirect to a blocked host.
///
/// The client follows redirects by default, so a permitted URL could redirect
/// Blocks redirects to non-HTTP(S) schemes, HTTPS->HTTP downgrades, private/loopback/metadata
/// addresses, and (when `perms` is provided) hosts outside the network allowlist.
pub(super) fn fetch_redirect_policy_with_perms(
    perms: Option<std::sync::Arc<crate::permissions::Permissions>>,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("http.fetch: too many redirects");
        }
        let url = attempt.url();
        if !matches!(url.scheme(), "http" | "https") {
            return attempt.error("http.fetch: redirect scheme is not allowed");
        }
        if attempt
            .previous()
            .last()
            .is_some_and(|prev| prev.scheme() == "https")
            && url.scheme() == "http"
        {
            return attempt.error("http.fetch: refusing HTTPS to HTTP redirect downgrade");
        }
        if let Some(ref p) = perms
            && let Err(e) = p.check_net(url.as_str())
        {
            return attempt.error(format!("http.fetch: redirect denied: {e}"));
        }
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.');

        if host.is_empty() || SSRF_BLOCKED_HOSTS.contains(&host) {
            return attempt.error("http.fetch: the redirect target is not allowed");
        }
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            if is_blocked_fetch_ip(&ip) {
                return attempt.error("http.fetch: the redirect target is not allowed");
            }
            return attempt.follow();
        }
        let port = url.port_or_known_default().unwrap_or(443);
        let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&(host, port)) else {
            return attempt.error("http.fetch: could not resolve redirect target");
        };
        let mut checked = 0usize;
        for addr in addrs {
            checked += 1;
            if is_blocked_fetch_ip(&addr.ip()) {
                return attempt
                    .error("http.fetch: the redirect target resolves to a blocked address");
            }
        }
        if checked == 0 {
            return attempt.error("http.fetch: redirect target did not resolve");
        }
        attempt.follow()
    })
}

pub(super) fn fetch_redirect_policy() -> reqwest::redirect::Policy {
    fetch_redirect_policy_with_perms(None)
}

pub(super) fn register(lua: &Lua, ctx: &RuntimeContext, t: &Table) -> LuaResult<()> {
    // http.fetch(url, opts?)
    let perms = ctx.permissions.clone();
    t.set(
        "fetch",
        lua.create_async_function(move |lua, (url, opts): (String, Option<Table>)| {
            let perms = perms.clone();
            async move {
                perms
                    .check_net(&url)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

                let allow_private = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("allow_private").ok())
                    .unwrap_or(false);

                // The network permission is a host allowlist; it says nothing
                // about *where* that host points. Resolve it and refuse the
                // machine itself, the local network and the cloud metadata
                // service unless the caller explicitly opted into private
                // network access (`allow_private = true`, e.g. local DB/sidecar).
                let client = if allow_private {
                    let parsed = reqwest::Url::parse(&url).map_err(|e| {
                        mlua::Error::RuntimeError(format!("http.fetch: invalid URL '{url}': {e}"))
                    })?;
                    match parsed.scheme() {
                        "http" | "https" => {}
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "http.fetch: the '{other}' scheme is not allowed"
                            )));
                        }
                    }
                    shared_private_http_client()?.clone()
                } else {
                    check_fetch_destination(&url).await?;
                    if matches!(
                        perms.allow_net,
                        crate::permissions::PermissionState::AllowAll
                    ) {
                        shared_http_client()?.clone()
                    } else {
                        reqwest::Client::builder()
                            .connect_timeout(Duration::from_secs(10))
                            .timeout(Duration::from_secs(30))
                            .dns_resolver(Arc::new(SafeDnsResolver))
                            .redirect(fetch_redirect_policy_with_perms(Some(perms.clone())))
                            .build()
                            .map_err(|e| {
                                mlua::Error::RuntimeError(format!("http.fetch client: {e}"))
                            })?
                    }
                };

                let method_str = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("method").ok())
                    .unwrap_or_else(|| "GET".to_string())
                    .to_uppercase();

                let method = reqwest::Method::from_bytes(method_str.as_bytes())
                    .map_err(|e| mlua::Error::RuntimeError(format!("invalid HTTP method: {e}")))?;

                let mut req = client.request(method, &url);

                if let Some(ref o) = opts {
                    if let Ok(headers) = o.get::<Table>("headers") {
                        for pair in headers.pairs::<String, String>() {
                            let (k, v) = pair?;
                            req = req.header(&k, &v);
                        }
                    }
                    if let Ok(body) = o.get::<String>("body") {
                        req = req.body(body);
                    }
                }

                let resp = req
                    .send()
                    .await
                    .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch('{url}'): {e}")))?;

                let status = resp.status().as_u16();
                let ok = resp.status().is_success();
                let resp_headers = lua.create_table()?;
                for (k, v) in resp.headers() {
                    if let Ok(vs) = v.to_str() {
                        resp_headers.set(k.as_str(), vs)?;
                    }
                }
                // L-01: bounded read — a hostile server must not exhaust memory.
                const FETCH_MAX_BODY: usize = 10 * 1024 * 1024;
                if resp
                    .content_length()
                    .is_some_and(|l| l as usize > FETCH_MAX_BODY)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "http.fetch('{url}'): response exceeds {FETCH_MAX_BODY} bytes"
                    )));
                }
                let mut resp = resp;
                let mut buf: Vec<u8> = Vec::new();
                while let Some(chunk) = resp
                    .chunk()
                    .await
                    .map_err(|e| mlua::Error::RuntimeError(format!("http.fetch body: {e}")))?
                {
                    if buf.len() + chunk.len() > FETCH_MAX_BODY {
                        return Err(mlua::Error::RuntimeError(format!(
                            "http.fetch('{url}'): response exceeds {FETCH_MAX_BODY} bytes"
                        )));
                    }
                    buf.extend_from_slice(&chunk);
                }
                let body_text = String::from_utf8_lossy(&buf).into_owned();

                let out = lua.create_table()?;
                out.set("status", status)?;
                out.set("ok", ok)?;
                out.set("headers", resp_headers)?;
                out.set("body", body_text.clone())?;
                out.set(
                    "json",
                    lua.create_function(move |lua, ()| {
                        let v: serde_json::Value = serde_json::from_str(&body_text)
                            .map_err(|e| mlua::Error::RuntimeError(format!("resp.json: {e}")))?;
                        lua.to_value(&v)
                    })?,
                )?;

                Ok(out)
            }
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn blocks_internal_and_metadata_addresses() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        // Loopback
        assert!(is_blocked_fetch_ip(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(is_blocked_fetch_ip(&IpAddr::V6(Ipv6Addr::LOCALHOST)));
        // Private ranges
        assert!(is_blocked_fetch_ip(&"10.0.0.1".parse().unwrap()));
        assert!(is_blocked_fetch_ip(&"172.16.0.1".parse().unwrap()));
        assert!(is_blocked_fetch_ip(&"192.168.1.1".parse().unwrap()));
        // Link-local (the cloud metadata address)
        assert!(is_blocked_fetch_ip(&"169.254.169.254".parse().unwrap()));
        // Carrier-grade NAT
        assert!(is_blocked_fetch_ip(&"100.64.0.1".parse().unwrap()));
        // IPv6 unique local and link-local
        assert!(is_blocked_fetch_ip(&"fd00::1".parse().unwrap()));
        assert!(is_blocked_fetch_ip(&"fe80::1".parse().unwrap()));

        // A public address is allowed.
        assert!(!is_blocked_fetch_ip(&"93.184.216.34".parse().unwrap()));
        assert!(!is_blocked_fetch_ip(&"2606:2800:220:1::".parse().unwrap()));
    }

    #[test]
    fn escapes_strings_for_a_javascript_context() {
        assert_eq!(escape_js("</script>"), "\\u003c/script\\u003e");
        assert_eq!(escape_js("a\"b"), "a\\\"b");
        assert_eq!(escape_js("a'b"), "a\\'b");
        assert_eq!(escape_js("line\n"), "line\\n");
    }

    #[test]
    fn rejects_dangerous_url_schemes() {
        assert_eq!(escape_url("javascript:alert(1)"), "");
        assert_eq!(escape_url("data:text/html,<script>"), "");
        // A relative or http(s) URL survives, with the dangerous characters
        // percent-encoded.
        assert_eq!(escape_url("/dashboard"), "/dashboard");
        assert_eq!(
            escape_url("https://example.com/a b"),
            "https://example.com/a%20b"
        );
        assert_eq!(
            escape_url("https://example.com/?q=\"x\""),
            "https://example.com/?q=%22x%22"
        );
    }
}
