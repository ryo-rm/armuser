use super::address::{is_v4, Addr, Inet, Stack, ANY4, ANY6, LOOPBACK4, LOOPBACK6};
use crate::io::byte_count;

// The pinned kernel charges allocation buckets up to the last size boundary.
pub fn datagram_size(n: usize) -> u64 {
    const SIZES: [(usize, u64); 6] = [(326, 960), (646, 1280), (1670, 2304), (3718, 4352), (7814, 8448), (16790, 16640)];
    SIZES.iter().find(|s| n < s.0).map_or_else(|| byte_count(n).saturating_add(960), |s| s.1)
}

// A local message can use up to seventeen pages beyond its linear buffer.
pub fn packet_size(n: u64) -> u64 {
    const LINEAR: u64 = 16064;
    let pages = n.saturating_sub(LINEAR).min(17 * 4096).checked_next_multiple_of(4096).unwrap_or(17 * 4096);
    let linear = n.saturating_sub(pages);
    let allocation =
        if pages != 0 && linear <= LINEAR { 16384 } else { linear.saturating_add(320).checked_next_power_of_two().unwrap_or(u64::MAX).max(512) };
    pages.saturating_add(allocation).saturating_add(256)
}

pub struct Route {
    pub from: Addr,
    pub to: Inet,
}

impl Route {
    pub fn local(local: &Addr, to: &Addr) -> Option<Self> {
        let (&Addr::Inet(ip, source), &Addr::Inet(dst, port)) = (local, to) else { return None };
        let dst = match dst {
            ANY4 => LOOPBACK4,
            ANY6 if is_v4(&ip) => LOOPBACK4,
            ANY6 => LOOPBACK6,
            other => other,
        };
        let ip = match ip {
            ANY4 | ANY6 if is_v4(&dst) || is_v4(&ip) => LOOPBACK4,
            ANY6 => LOOPBACK6,
            other => other,
        };
        Some(Self { from: Addr::Inet(ip, source), to: Inet { ip: dst, port } })
    }

    // Only a matching peer is eligible. Exact addresses outrank wildcard binds.
    pub fn score(&self, local: &Addr, remote: &Addr, stack: Stack) -> Option<u8> {
        let Addr::Inet(ip, port) = local else { return None };
        if *port != self.to.port || (*remote != Addr::None && *remote != self.from) {
            return None;
        }
        let dst = self.to.ip;
        if *ip == dst {
            return Some(2);
        }
        let accepts_v4 = is_v4(&dst) && (*ip == ANY4 || (*ip == ANY6 && matches!(stack, Stack::Dual)));
        (accepts_v4 || (*ip == ANY6 && dst == LOOPBACK6)).then_some(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_charges_include_empty_messages() {
        assert_eq!(datagram_size(0), 960);
        assert_eq!(datagram_size(325), 960);
        assert_eq!(datagram_size(326), 1280);
        assert_eq!(datagram_size(16789), 16640);
        assert_eq!(datagram_size(16790), 17750);
        assert_eq!(packet_size(0), 768);
        assert_eq!(packet_size(16064), 16640);
        assert_eq!(packet_size(16065), 20736);
        assert_eq!(packet_size(u64::MAX), u64::MAX);
    }

    #[test]
    fn connected_receivers_match_the_source_too() {
        let route = Route::local(&Addr::Inet(ANY4, 123), &Addr::Inet(ANY6, 234)).unwrap();
        let exact = Addr::Inet(LOOPBACK4, 234);
        let any = Addr::Inet(ANY6, 234);
        assert_eq!(route.score(&exact, &Addr::Inet(LOOPBACK4, 123), Stack::Dual), Some(2));
        assert_eq!(route.score(&exact, &exact, Stack::Dual), None);
        assert_eq!(route.score(&any, &Addr::None, Stack::Dual), Some(1));
        assert_eq!(route.score(&any, &Addr::None, Stack::V6Only), None);
    }
}
