//! Darwin `CTL_NET / PF_ROUTE` sysctl dumps built from the Linux kernel's tables (netlink).
//!
//! MIB: `[CTL_NET, PF_ROUTE, 0, af, op, arg]`, where `af` is a Darwin address family (0 = all)
//! and `op` is `NET_RT_DUMP` (routing table) or `NET_RT_FLAGS` (entries with any of the `arg`
//! flags; `RTF_LLINFO` selects the ARP / IPv6 neighbour cache). The result is a sequence of
//! XNU routing messages: `struct rt_msghdr` followed by 4-byte-aligned socket addresses.

use std::ffi::c_int;

const CTL_NET: i32 = 4;
const PF_ROUTE: i32 = 17;
const NET_RT_DUMP: i32 = 1;
const NET_RT_FLAGS: i32 = 2;

const DARWIN_AF_INET: u8 = 2;
const DARWIN_AF_INET6: u8 = 30;
const DARWIN_AF_LINK: u8 = 18;
const LINUX_AF_INET: u8 = 2;
const LINUX_AF_INET6: u8 = 10;

const RTF_UP: i32 = 0x1;
const RTF_GATEWAY: i32 = 0x2;
const RTF_HOST: i32 = 0x4;
const RTF_DONE: i32 = 0x40;
const RTF_STATIC: i32 = 0x800;
const RTF_LLINFO: i32 = 0x400;
const RTA_DST: i32 = 0x1;
const RTA_GATEWAY: i32 = 0x2;
const RTA_NETMASK: i32 = 0x4;
const RTM_VERSION: u8 = 5;
const RTM_GET: u8 = 0x4;
const RT_MSGHDR_SIZE: usize = 92;
const IFT_ETHER: u8 = 0x6;

// --- netlink (NETLINK_ROUTE) ---

const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const RTM_NEWROUTE: u16 = 24;
const RTM_GETROUTE: u16 = 26;
const RTM_NEWNEIGH: u16 = 28;
const RTM_GETNEIGH: u16 = 30;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_DUMP: u16 = 0x300;

extern "C" {
    fn socket(domain: c_int, ty: c_int, proto: c_int) -> c_int;
    fn send(fd: c_int, buf: *const std::ffi::c_void, len: usize, flags: c_int) -> isize;
    fn recv(fd: c_int, buf: *mut std::ffi::c_void, len: usize, flags: c_int) -> isize;
    fn close(fd: c_int) -> c_int;
}

/// Sends a netlink dump request and returns `(type, payload)` for every reply message.
fn netlink_dump(msg_type: u16, family: u8, body_len: usize) -> Option<Vec<(u16, Vec<u8>)>> {
    const AF_NETLINK: c_int = 16;
    const SOCK_RAW_CLOEXEC: c_int = 3 | 0o2000000;
    let fd = unsafe { socket(AF_NETLINK, SOCK_RAW_CLOEXEC, 0) };
    if fd < 0 {
        return None;
    }
    let total = 16 + body_len;
    let mut req = vec![0u8; total];
    req[0..4].copy_from_slice(&(total as u32).to_ne_bytes());
    req[4..6].copy_from_slice(&msg_type.to_ne_bytes());
    req[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
    req[8..12].copy_from_slice(&1u32.to_ne_bytes());
    req[16] = family; // first byte of ndmsg / rtmsg is the address family
    let mut out = Vec::new();
    if unsafe { send(fd, req.as_ptr().cast(), req.len(), 0) } != req.len() as isize {
        unsafe { close(fd) };
        return None;
    }
    let mut buf = vec![0u8; 64 * 1024];
    'recv: loop {
        let n = unsafe { recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n <= 0 {
            break;
        }
        let mut off = 0usize;
        while off + 16 <= n as usize {
            let len = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
            let ty = u16::from_ne_bytes(buf[off + 4..off + 6].try_into().unwrap());
            if len < 16 || off + len > n as usize {
                break 'recv;
            }
            match ty {
                NLMSG_DONE | NLMSG_ERROR => break 'recv,
                _ => out.push((ty, buf[off + 16..off + len].to_vec())),
            }
            off += (len + 3) & !3;
        }
    }
    unsafe { close(fd) };
    Some(out)
}

/// Iterates the `rtattr`s after a fixed header of `skip` bytes.
fn attrs(payload: &[u8], skip: usize) -> Vec<(u16, &[u8])> {
    let mut v = Vec::new();
    let mut off = skip;
    while off + 4 <= payload.len() {
        let len = u16::from_ne_bytes([payload[off], payload[off + 1]]) as usize;
        let ty = u16::from_ne_bytes([payload[off + 2], payload[off + 3]]);
        if len < 4 || off + len > payload.len() {
            break;
        }
        v.push((ty, &payload[off + 4..off + len]));
        off += (len + 3) & !3;
    }
    v
}

// --- Darwin socket addresses ---

fn sockaddr_ip(addr: &[u8]) -> Option<Vec<u8>> {
    match addr.len() {
        4 => {
            let mut s = vec![0u8; 16];
            s[0] = 16;
            s[1] = DARWIN_AF_INET;
            s[4..8].copy_from_slice(addr);
            Some(s)
        }
        16 => {
            let mut s = vec![0u8; 28];
            s[0] = 28;
            s[1] = DARWIN_AF_INET6;
            s[8..24].copy_from_slice(addr);
            Some(s)
        }
        _ => None,
    }
}

/// `sockaddr_in`/`sockaddr_in6` netmask for a prefix length.
fn sockaddr_mask(v6: bool, prefix: u8) -> Vec<u8> {
    let bytes = if v6 { 16 } else { 4 };
    let mut mask = vec![0u8; bytes];
    for (i, b) in mask.iter_mut().enumerate() {
        let bits = (prefix as usize).saturating_sub(i * 8).min(8);
        *b = (0xff00u16 >> bits) as u8;
    }
    sockaddr_ip(&mask).unwrap_or_default()
}

/// `sockaddr_dl` for an interface index and optional link-layer address.
fn sockaddr_dl(ifindex: u16, lladdr: &[u8]) -> Vec<u8> {
    let alen = lladdr.len().min(12);
    let mut s = vec![0u8; 20];
    s[0] = 20;
    s[1] = DARWIN_AF_LINK;
    s[2..4].copy_from_slice(&ifindex.to_ne_bytes());
    s[4] = IFT_ETHER;
    s[5] = 0; // sdl_nlen
    s[6] = alen as u8;
    s[8..8 + alen].copy_from_slice(&lladdr[..alen]);
    s
}

/// One routing message: header + addresses, each padded to 4 bytes (XNU `ROUNDUP32`).
fn rt_message(ifindex: u16, flags: i32, addrs: &[(i32, Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut mask = 0;
    for (bit, sa) in addrs {
        mask |= bit;
        body.extend_from_slice(sa);
        body.resize((body.len() + 3) & !3, 0);
    }
    let len = RT_MSGHDR_SIZE + body.len();
    let mut m = vec![0u8; RT_MSGHDR_SIZE];
    m[0..2].copy_from_slice(&(len as u16).to_ne_bytes());
    m[2] = RTM_VERSION;
    m[3] = RTM_GET;
    m[4..6].copy_from_slice(&ifindex.to_ne_bytes());
    m[8..12].copy_from_slice(&flags.to_ne_bytes());
    m[12..16].copy_from_slice(&mask.to_ne_bytes());
    m.extend(body);
    m
}

fn linux_families(darwin_af: i32) -> Option<Vec<u8>> {
    match darwin_af {
        0 => Some(vec![LINUX_AF_INET, LINUX_AF_INET6]),
        2 => Some(vec![LINUX_AF_INET]),
        30 => Some(vec![LINUX_AF_INET6]),
        _ => None,
    }
}

/// ARP / IPv6 neighbour-cache entries (`RTF_LLINFO`).
fn neighbour_messages(family: u8) -> Vec<Vec<u8>> {
    const NDA_DST: u16 = 1;
    const NDA_LLADDR: u16 = 2;
    const NUD_PERMANENT: u16 = 0x80;
    let Some(replies) = netlink_dump(RTM_GETNEIGH, family, 12) else { return Vec::new() };
    replies
        .into_iter()
        .filter(|(ty, p)| *ty == RTM_NEWNEIGH && p.len() >= 12)
        .filter_map(|(_, p)| {
            let ifindex = i32::from_ne_bytes(p[4..8].try_into().unwrap()) as u16;
            let state = u16::from_ne_bytes([p[8], p[9]]);
            let a = attrs(&p, 12);
            let dst = a.iter().find(|(t, _)| *t == NDA_DST)?.1;
            let ll = a.iter().find(|(t, _)| *t == NDA_LLADDR)?.1;
            let mut flags = RTF_UP | RTF_HOST | RTF_LLINFO | RTF_DONE;
            if state & NUD_PERMANENT != 0 {
                flags |= RTF_STATIC;
            }
            Some(rt_message(ifindex, flags, &[(RTA_DST, sockaddr_ip(dst)?), (RTA_GATEWAY, sockaddr_dl(ifindex, ll))]))
        })
        .collect()
}

/// Main-table unicast routes.
fn route_messages(family: u8) -> Vec<Vec<u8>> {
    const RTA_DST_NL: u16 = 1;
    const RTA_OIF: u16 = 4;
    const RTA_GATEWAY_NL: u16 = 5;
    const RT_TABLE_MAIN: u8 = 254;
    const RTN_UNICAST: u8 = 1;
    const RTPROT_STATIC: u8 = 4;
    let Some(replies) = netlink_dump(RTM_GETROUTE, family, 12) else { return Vec::new() };
    replies
        .into_iter()
        .filter(|(ty, p)| *ty == RTM_NEWROUTE && p.len() >= 12 && p[4] == RT_TABLE_MAIN && p[7] == RTN_UNICAST)
        .filter_map(|(_, p)| {
            let v6 = p[0] == LINUX_AF_INET6;
            let prefix = p[1];
            let a = attrs(&p, 12);
            let get = |t: u16| a.iter().find(|(ty, _)| *ty == t).map(|(_, v)| *v);
            let ifindex = get(RTA_OIF).map(|v| i32::from_ne_bytes(v.try_into().unwrap_or([0; 4])) as u16).unwrap_or(0);
            let zero = vec![0u8; if v6 { 16 } else { 4 }];
            let dst = sockaddr_ip(get(RTA_DST_NL).unwrap_or(&zero))?;
            let mut flags = RTF_UP | RTF_DONE;
            if p[5] == RTPROT_STATIC {
                flags |= RTF_STATIC;
            }
            let gateway = match get(RTA_GATEWAY_NL) {
                Some(gw) => {
                    flags |= RTF_GATEWAY;
                    sockaddr_ip(gw)?
                }
                None => sockaddr_dl(ifindex, &[]),
            };
            let host = prefix as usize == zero.len() * 8;
            let mut addrs = vec![(RTA_DST, dst), (RTA_GATEWAY, gateway)];
            if host {
                flags |= RTF_HOST;
            } else {
                addrs.push((RTA_NETMASK, sockaddr_mask(v6, prefix)));
            }
            Some(rt_message(ifindex, flags, &addrs))
        })
        .collect()
}

/// Answers a `CTL_NET / PF_ROUTE` MIB, or `None` when the request is not one this host serves.
pub fn route_sysctl(mib: &[i32]) -> Option<Vec<u8>> {
    let [CTL_NET, PF_ROUTE, 0, af, op, rest @ ..] = mib else { return None };
    let families = linux_families(*af)?;
    let msgs: Vec<Vec<u8>> = match op {
        &NET_RT_DUMP => families.iter().flat_map(|&f| route_messages(f)).collect(),
        &NET_RT_FLAGS => {
            let want = *rest.first()?;
            let mut all: Vec<Vec<u8>> = Vec::new();
            for &f in &families {
                if want & RTF_LLINFO != 0 {
                    all.extend(neighbour_messages(f));
                }
                all.extend(route_messages(f));
            }
            all.into_iter()
                .filter(|m| i32::from_ne_bytes(m[8..12].try_into().unwrap()) & want != 0)
                .collect()
        }
        _ => return None,
    };
    Some(msgs.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(buf: &[u8]) -> Vec<&[u8]> {
        let mut v = Vec::new();
        let mut off = 0;
        while off + RT_MSGHDR_SIZE <= buf.len() {
            let len = u16::from_ne_bytes([buf[off], buf[off + 1]]) as usize;
            assert!(len >= RT_MSGHDR_SIZE && off + len <= buf.len());
            v.push(&buf[off..off + len]);
            off += len;
        }
        assert_eq!(off, buf.len(), "messages tile the buffer exactly");
        v
    }

    #[test]
    fn route_dump_matches_the_kernel_table_in_xnu_format() {
        let dump = route_sysctl(&[CTL_NET, PF_ROUTE, 0, 0, NET_RT_DUMP, 0]).expect("route dump");
        let msgs = messages(&dump);
        let kernel_v4 = std::fs::read_to_string("/proc/net/route").unwrap_or_default().lines().count().saturating_sub(1);
        if kernel_v4 > 0 {
            assert!(!msgs.is_empty());
        }
        for m in &msgs {
            assert_eq!((m[2], m[3]), (RTM_VERSION, RTM_GET));
            let addrs = i32::from_ne_bytes(m[12..16].try_into().unwrap());
            assert!(addrs & RTA_DST != 0 && addrs & RTA_GATEWAY != 0);
            let fam = m[RT_MSGHDR_SIZE + 1];
            assert!(fam == DARWIN_AF_INET || fam == DARWIN_AF_INET6);
        }
        // The neighbour query an app makes is answered (possibly with no entries), never refused.
        let nd = route_sysctl(&[CTL_NET, PF_ROUTE, 0, 30, NET_RT_FLAGS, RTF_LLINFO]).expect("neighbour dump");
        for m in messages(&nd) {
            assert!(i32::from_ne_bytes(m[8..12].try_into().unwrap()) & RTF_LLINFO != 0);
        }
        assert!(route_sysctl(&[CTL_NET, PF_ROUTE, 0, 99, NET_RT_DUMP, 0]).is_none());
    }

    #[test]
    fn netmask_and_link_addresses_encode_like_xnu() {
        assert_eq!(&sockaddr_mask(false, 20)[4..8], &[255, 255, 240, 0]);
        let dl = sockaddr_dl(3, &[1, 2, 3, 4, 5, 6]);
        assert_eq!((dl[0], dl[1], u16::from_ne_bytes([dl[2], dl[3]]), dl[6]), (20, DARWIN_AF_LINK, 3, 6));
        assert_eq!(rt_message(1, RTF_UP, &[(RTA_DST, vec![0; 6])]).len(), RT_MSGHDR_SIZE + 8);
    }
}
