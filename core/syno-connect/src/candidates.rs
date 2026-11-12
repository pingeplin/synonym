use std::net::{Ipv4Addr, Ipv6Addr};

use url::Url;

use crate::model::{Candidate, Route, Sha256, TlsPolicy};
use crate::serv::protocol::{ServerInfo, Service, is_present, present};

/// Candidate groups 1–4, in the order they are raced.
pub(crate) fn direct_groups(info: &ServerInfo) -> Vec<Vec<Candidate>> {
    let pins = fingerprints(&info.server.ca_fingerprints);
    let service = &info.service;
    let port = service.port;
    let wan_ports = wan_ports(service);

    let lan_smartdns = info
        .smartdns
        .lan
        .iter()
        .filter(|name| is_present(name))
        .filter_map(|name| candidate(Route::LanSmartDns, name, port, TlsPolicy::SystemRoots));

    let lan_ip = info
        .server
        .interface
        .iter()
        .filter_map(|itf| ipv4(&itf.ip))
        .filter_map(|ip| candidate(Route::LanIp, &ip, port, TlsPolicy::Pinned(pins.clone())));

    let ddns = [&info.server.ddns, &info.server.fqdn]
        .into_iter()
        .filter_map(present)
        .filter_map(|host| candidate(Route::Ddns, host, port, TlsPolicy::SystemRootsThenPinned(pins.clone())));

    let wan_smartdns = present(&info.smartdns.external).into_iter().flat_map(|host| {
        wan_ports
            .iter()
            .filter_map(move |&p| candidate(Route::WanSmartDns, host, p, TlsPolicy::SystemRoots))
    });
    let wan_ip = ipv4(&info.server.external.ip).into_iter().flat_map(|ip| {
        let pins = pins.clone();
        wan_ports
            .iter()
            .filter_map(move |&p| candidate(Route::WanIp, &ip, p, TlsPolicy::Pinned(pins.clone())))
    });

    vec![
        dedup(lan_smartdns.collect()),
        dedup(lan_ip.collect()),
        dedup(ddns.collect()),
        dedup(wan_smartdns.chain(wan_ip).collect()),
    ]
}

/// Candidate group 5 from the relay fields of a `get_server_info` or `request_tunnel` reply.
/// Synology's relay ends TLS with its own public certificate for `relay_dn`, so the policy
/// is `SystemRoots` with `relay_dn` as SNI; `ca_fingerprints` never apply here.
pub(crate) fn relay_group(service: &Service) -> Vec<Candidate> {
    if !service.has_relay() {
        return Vec::new();
    }
    present(&service.relay_dn)
        .and_then(|host| candidate(Route::Relay, host, service.relay_port, TlsPolicy::SystemRoots))
        .into_iter()
        .collect()
}

pub(crate) fn direct_target(host: &str, port: u16, trusted_sha256: Option<Sha256>) -> Option<Candidate> {
    let tls = match trusted_sha256 {
        Some(pin) => TlsPolicy::SystemRootsThenPinned(vec![pin]),
        None => TlsPolicy::SystemRoots,
    };
    candidate(Route::Direct, host, port, tls)
}

/// Parses `ca_fingerprints`; values that are not 64 hex characters are ignored.
fn fingerprints(raw: &[String]) -> Vec<Sha256> {
    raw.iter()
        .filter_map(|value| {
            let mut out = [0u8; 32];
            hex::decode_to_slice(value.trim(), &mut out).ok().map(|()| out)
        })
        .collect()
}

fn wan_ports(service: &Service) -> Vec<u16> {
    let mut ports = vec![service.port];
    if service.ext_port != 0 && service.ext_port != service.port {
        ports.push(service.ext_port);
    }
    ports
}

fn candidate(route: Route, host: &str, port: u16, tls: TlsPolicy) -> Option<Candidate> {
    if port == 0 {
        return None;
    }
    let authority = match host.parse::<Ipv6Addr>() {
        Ok(_) => format!("[{host}]:{port}"),
        Err(_) => format!("{host}:{port}"),
    };
    let base_url = Url::parse(&format!("https://{authority}")).ok()?;
    Some(Candidate { route, base_url, tls })
}

fn ipv4(value: &Option<String>) -> Option<String> {
    present(value)?.parse::<Ipv4Addr>().ok().map(|ip| ip.to_string())
}

fn dedup(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|c| seen.insert(c.base_url.clone()));
    candidates
}
