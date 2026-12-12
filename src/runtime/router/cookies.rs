use super::*;

/// Rejects characters that would let a cookie name or value break out of the
/// `name=value; attr` structure.
pub(super) fn sanitize_cookie_part(raw: &str, what: &str) -> LuaResult<String> {
    if raw
        .chars()
        .any(|c| c == ';' || c == ',' || c.is_whitespace() || c.is_control())
    {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router cookie {what} contains an invalid character (';', ',' or whitespace)"
        )));
    }
    if raw.is_empty() {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router cookie {what} cannot be empty"
        )));
    }
    Ok(raw.to_string())
}

/// Whether cookies emitted for this request should carry the `Secure` attribute.
///
/// The default is `true`: a session cookie travelling in cleartext is
/// trivially intercepted. The only exception is a request that came from the
/// loopback interface, which means local development over plain HTTP.
///
/// `X-Forwarded-Proto` is deliberately **not** consulted — it is a
/// client-controlled header, and trusting it would let an attacker downgrade
/// the cookie to an insecure one.
pub(super) fn default_secure_cookie(ctx: &Table) -> bool {
    let peer = ctx.get::<String>("remote_addr").unwrap_or_default();
    !is_loopback_peer(&peer)
}

/// Whether a peer address belongs to the loopback interface.
pub(super) fn is_loopback_peer(peer: &str) -> bool {
    let peer = peer.trim();
    if peer.is_empty() {
        return false;
    }
    if let Ok(ip) = peer.parse::<std::net::IpAddr>() {
        return ip.is_loopback();
    }
    // "localhost" and friends.
    peer.eq_ignore_ascii_case("localhost") || peer == "::1"
}
