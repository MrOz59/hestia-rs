//! Short, paired UDP packet train for measuring a prospective media route.

use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use hestia_crypto::stream::{gcm_decrypt, gcm_encrypt};

const RATES: [u32; 3] = [50, 75, 100];
const INTERVAL_MS: u64 = 400;

#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub offered_kbps: u32,
    pub received_kbps: u32,
    pub lost_percent: f64,
    pub delay_variation_p95_ms: f64,
}

impl Sample {
    fn assess(offered_kbps: u32, expected: u32, packet_size: u32, arrivals: &[(u32, u64)], path_baseline: i64) -> Self {
        let observed = arrivals.len() as u32;
        let mut deltas: Vec<_> = arrivals.iter().map(|&(tx, rx)| rx as i64 - i64::from(tx)).collect();
        deltas.sort_unstable();
        let delay_variation_p95_ms = if deltas.is_empty() {
            f64::INFINITY
        } else {
            let p95 = (deltas.len() * 95).div_ceil(100) - 1;
            (deltas[p95] - path_baseline) as f64 / 1000.0
        };
        let duration_ms = arrivals
            .iter()
            .map(|&(tx, _)| tx)
            .max()
            .zip(arrivals.iter().map(|&(tx, _)| tx).min())
            .map_or(INTERVAL_MS, |(last, first)| {
                INTERVAL_MS.max(u64::from(last - first) / 1000)
            });
        Self {
            offered_kbps,
            received_kbps: (u64::from(observed) * u64::from(packet_size) * 8 / duration_ms) as u32,
            lost_percent: f64::from(expected - observed) / f64::from(expected) * 100.0,
            delay_variation_p95_ms,
        }
    }
}

#[derive(Debug)]
pub struct ProbeReport {
    pub ipv6: bool,
    pub first_reply_ms: f64,
    pub packet_size: u32,
    pub samples: [Sample; 3],
}

impl ProbeReport {
    pub fn summary(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "IPv{} UDP · {}-byte payloads · first authenticated reply in {:.1} ms",
            if self.ipv6 { 6 } else { 4 },
            self.packet_size,
            self.first_reply_ms,
        )];
        lines.extend(self.samples.iter().map(|sample| {
            format!(
                "{:.1} Mbps tested · {:.1} Mbps received · {:.1}% lost · {:.1} ms p95 delay variation",
                f64::from(sample.offered_kbps) / 1000.0,
                f64::from(sample.received_kbps) / 1000.0,
                sample.lost_percent,
                sample.delay_variation_p95_ms,
            )
        }));
        lines.push(match self.suggested_kbps() {
            Some(kbps) => format!("Suggested starting bitrate {:.1} Mbps", f64::from(kbps) / 1000.0),
            None => "No tested bitrate stayed within the media loss and delay limits.".into(),
        });
        lines
    }

    /// Leave 20% headroom below the highest consecutive clean test rate.
    pub fn suggested_kbps(&self) -> Option<u32> {
        self.samples
            .iter()
            .take_while(|sample| {
                sample.lost_percent <= 0.5
                    && sample.delay_variation_p95_ms <= 10.0
                    && sample.received_kbps >= sample.offered_kbps * 95 / 100
            })
            .last()
            .map(|sample| sample.offered_kbps * 80 / 100)
    }
}

/// Collect a fresh lease issued by paired TLS. The peer port is assigned by
/// the host, while its address is the authenticated HTTPS endpoint.
pub fn measure(
    peer: SocketAddr,
    key: [u8; 16],
    packets: [u32; 3],
    interval_ms: u64,
    bitrate_kbps: u32,
    packet_size: u32,
) -> io::Result<ProbeReport> {
    let rates = RATES.map(|percent| bitrate_kbps.saturating_mul(percent) / 100);
    if !matches!(packet_size, 1024 | 1392)
        || !(1000..=100000).contains(&bitrate_kbps)
        || interval_ms != INTERVAL_MS
        || peer.port() == 0
        || packets
            != RATES.map(|percent| {
                (u64::from(bitrate_kbps) * u64::from(percent) * INTERVAL_MS / (100 * 8 * u64::from(packet_size))) as u32
            })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported media probe parameters",
        ));
    }
    let socket = crate::video::bind_udp(&peer)?;
    socket.connect(peer)?;
    socket.set_read_timeout(Some(Duration::from_millis(75)))?;
    let mut iv = [0u8; 12];
    iv[11] = b'C';
    let (body, tag) = gcm_encrypt(&key, &iv, b"HSPROBE1");
    let mut challenge = tag.to_vec();
    challenge.extend_from_slice(&body);

    let total: u32 = packets.iter().sum();
    let mut seen = vec![false; total as usize];
    let mut received = 0;
    let mut samples: [Vec<(u32, u64)>; 3] = std::array::from_fn(|_| Vec::new());
    let mut first_reply = None;
    let mut buffer = vec![0u8; packet_size as usize + 1];
    let started = Instant::now();
    socket.send(&challenge)?;
    iv[11] = b'H';
    while started.elapsed() < Duration::from_secs(3) && received < total {
        let size = match socket.recv(&mut buffer) {
            Ok(size) => size,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if first_reply.is_none() && started.elapsed() < Duration::from_secs(1) {
                    socket.send(&challenge)?;
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        let received_at = started.elapsed().as_micros() as u64;
        if size != packet_size as usize {
            continue;
        }
        let seq = u32::from_be_bytes(buffer[..4].try_into().unwrap());
        if seq >= total || seen[seq as usize] {
            continue;
        }
        iv[..4].copy_from_slice(&buffer[..4]);
        let Some(plain) = gcm_decrypt(&key, &iv, &buffer[20..size], &buffer[4..20]) else {
            continue;
        };
        let sent_at = u32::from_be_bytes(plain[..4].try_into().unwrap());
        first_reply.get_or_insert(received_at);
        seen[seq as usize] = true;
        received += 1;
        let stage = if seq < packets[0] {
            0
        } else if seq < packets[0] + packets[1] {
            1
        } else {
            2
        };
        samples[stage].push((sent_at, received_at));
    }
    let first_reply = first_reply.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "no authenticated UDP probe packets reached this client",
        )
    })?;
    let path_baseline = samples
        .iter()
        .flatten()
        .map(|&(tx, rx)| rx as i64 - i64::from(tx))
        .min()
        .unwrap_or_default();
    Ok(ProbeReport {
        ipv6: peer.is_ipv6(),
        first_reply_ms: first_reply as f64 / 1000.0,
        packet_size,
        samples: std::array::from_fn(|i| Sample::assess(rates[i], packets[i], packet_size, &samples[i], path_baseline)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimator_stops_at_first_overloaded_rate() {
        let good = Sample {
            offered_kbps: 12_000,
            received_kbps: 11_900,
            lost_percent: 0.0,
            delay_variation_p95_ms: 2.0,
        };
        let overloaded = Sample {
            offered_kbps: 18_000,
            lost_percent: 1.0,
            ..good
        };
        let report = ProbeReport {
            ipv6: false,
            first_reply_ms: 5.0,
            packet_size: 1024,
            samples: [good, overloaded, good],
        };
        assert_eq!(report.suggested_kbps(), Some(9600));
    }

    #[test]
    fn measure_rejects_untrusted_counts_without_allocating() {
        let result = measure(
            "127.0.0.1:32000".parse().unwrap(),
            [0; 16],
            [u32::MAX; 3],
            400,
            42000,
            1392,
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
