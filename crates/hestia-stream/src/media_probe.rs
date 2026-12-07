//! Short, paired UDP packet train for measuring a prospective media route.

use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use hestia_crypto::stream::{gcm_decrypt, gcm_encrypt};

/// Keep the bandwidth test bounded independently of the stream setting.
pub const MIN_RATE_KBPS: u32 = 1_000;
pub const MAX_RATE_KBPS: u32 = 100_000;

const RATES: [u32; 3] = [50, 75, 100];
const INTERVAL_MS: u64 = 400;
const START_MARKER: &[u8; 8] = b"HSPROBE2";
const TAG_SIZE: usize = 16;
const PROOF_SIZE: usize = TAG_SIZE + START_MARKER.len();

#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub offered_kbps: u32,
    pub received_kbps: u32,
    pub lost_percent: f64,
    pub delay_variation_p95_ms: f64,
    scheduled_kbps: u32,
}

impl Sample {
    fn within_limits(&self) -> bool {
        self.lost_percent <= 0.5
            && self.delay_variation_p95_ms <= 10.0
            && self.received_kbps >= self.scheduled_kbps * 95 / 100
    }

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
        let span = |samples: &mut dyn Iterator<Item = u64>| {
            let first = samples.next()?;
            let (min, max) = samples.fold((first, first), |(min, max), value| (min.min(value), max.max(value)));
            Some(max - min)
        };
        let send_span = span(&mut arrivals.iter().map(|&(tx, _)| u64::from(tx))).unwrap_or_default();
        let receive_span = span(&mut arrivals.iter().map(|&(_, rx)| rx)).unwrap_or_default();
        let duration_us = (INTERVAL_MS * 1000).max(send_span).max(receive_span);
        Self {
            offered_kbps,
            scheduled_kbps: (u64::from(expected) * u64::from(packet_size) * 8 / INTERVAL_MS) as u32,
            received_kbps: (u64::from(observed) * u64::from(packet_size) * 8000 / duration_us) as u32,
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
    pub requested_kbps: u32,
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
        let tested_kbps = self.samples[2].offered_kbps;
        if self.requested_kbps != tested_kbps {
            lines.push(format!(
                "Requested {:.1} Mbps · tested {:.1} Mbps within the supported test range",
                f64::from(self.requested_kbps) / 1000.0,
                f64::from(tested_kbps) / 1000.0,
            ));
        }
        lines.extend(self.samples.iter().map(|sample| {
            format!(
                "{:.1} Mbps tested · {:.1} Mbps received · {:.1}% lost · {:.1} ms p95 delay variation · {}",
                f64::from(sample.offered_kbps) / 1000.0,
                f64::from(sample.received_kbps) / 1000.0,
                sample.lost_percent,
                sample.delay_variation_p95_ms,
                if sample.within_limits() {
                    "within limits"
                } else {
                    "outside limits"
                },
            )
        }));
        // A clean run at the capped rate says nothing about the link above it.
        let capped = self.requested_kbps > tested_kbps;
        lines.push(match self.suggested_kbps() {
            Some(kbps) if capped && kbps == tested_kbps * 80 / 100 => format!(
                "Suggested starting bitrate at least {:.1} Mbps. The test stops at {:.1} Mbps.",
                f64::from(kbps) / 1000.0,
                f64::from(tested_kbps) / 1000.0,
            ),
            Some(kbps) => format!("Suggested starting bitrate {:.1} Mbps", f64::from(kbps) / 1000.0),
            None if self.samples.iter().any(Sample::within_limits) => {
                "A later step passed, but the lowest step did not. No starting bitrate is suggested. Repeat the test to check consistency."
                    .into()
            }
            None => "No tested bitrate stayed within the media loss and delay limits.".into(),
        });
        lines
    }

    /// Leave 20% headroom below the highest consecutive clean test rate.
    pub fn suggested_kbps(&self) -> Option<u32> {
        self.samples
            .iter()
            .take_while(|sample| sample.within_limits())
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
        || !(MIN_RATE_KBPS..=MAX_RATE_KBPS).contains(&bitrate_kbps)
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
    let (body, tag) = gcm_encrypt(&key, &iv, START_MARKER);
    let mut start = tag.to_vec();
    start.extend_from_slice(&body);
    let mut challenge_iv = [0u8; 12];
    challenge_iv[11] = b'S';
    let mut answer_iv = [0u8; 12];
    answer_iv[11] = b'A';

    let total: u32 = packets.iter().sum();
    let mut seen = vec![false; total as usize];
    let mut received = 0;
    let mut samples: [Vec<(u32, u64)>; 3] = std::array::from_fn(|_| Vec::new());
    let mut first_reply = None;
    let mut answer: Option<Vec<u8>> = None;
    let mut buffer = vec![0u8; packet_size as usize + 1];
    let started = Instant::now();
    socket.send(&start)?;
    iv[11] = b'H';
    while started.elapsed() < Duration::from_secs(3) && received < total {
        let size = match socket.recv(&mut buffer) {
            Ok(size) => size,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if received == 0 && started.elapsed() < Duration::from_millis(1500) {
                    socket.send(answer.as_deref().unwrap_or(&start))?;
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        let received_at = started.elapsed().as_micros() as u64;
        if size == PROOF_SIZE && answer.is_none() {
            if let Some(token) = gcm_decrypt(&key, &challenge_iv, &buffer[TAG_SIZE..size], &buffer[..TAG_SIZE]) {
                first_reply = Some(received_at);
                let (body, tag) = gcm_encrypt(&key, &answer_iv, &token);
                let mut proof = tag.to_vec();
                proof.extend_from_slice(&body);
                socket.send(&proof)?;
                answer = Some(proof);
            }
            continue;
        }
        if answer.is_none() || size != packet_size as usize {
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
    if received == 0 {
        let detail = if first_reply.is_some() {
            "authenticated UDP challenge arrived, but no bandwidth samples followed"
        } else {
            "no authenticated UDP probe reply reached this client"
        };
        return Err(io::Error::new(io::ErrorKind::TimedOut, detail));
    }
    let path_baseline = samples
        .iter()
        .flatten()
        .map(|&(tx, rx)| rx as i64 - i64::from(tx))
        .min()
        .unwrap_or_default();
    Ok(ProbeReport {
        ipv6: peer.is_ipv6(),
        first_reply_ms: first_reply.unwrap_or_default() as f64 / 1000.0,
        packet_size,
        requested_kbps: bitrate_kbps,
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
            scheduled_kbps: 12_000,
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
            requested_kbps: 12_000,
            samples: [good, overloaded, good],
        };
        assert_eq!(report.suggested_kbps(), Some(9600));
    }

    #[test]
    fn a_later_passing_step_is_reported_when_lower_rates_fail() {
        let report = ProbeReport {
            ipv6: false,
            first_reply_ms: 4.9,
            packet_size: 1024,
            requested_kbps: 40_500,
            samples: [(20_250, 19_600, 43.7), (30_375, 30_375, 26.0), (40_500, 40_500, 9.5)].map(
                |(offered_kbps, received_kbps, delay_variation_p95_ms)| Sample {
                    offered_kbps,
                    scheduled_kbps: offered_kbps,
                    received_kbps,
                    lost_percent: 0.0,
                    delay_variation_p95_ms,
                },
            ),
        };
        assert_eq!(report.suggested_kbps(), None);
        let summary = report.summary();
        assert!(summary[1].ends_with("outside limits"));
        assert!(summary[2].ends_with("outside limits"));
        assert!(summary[3].ends_with("within limits"));
        assert!(summary[4].starts_with("A later step passed, but the lowest step did not."));
    }

    #[test]
    fn goodput_accounts_for_arrivals_spread_by_queueing() {
        let sample = Sample::assess(20_000, 2, 1024, &[(0, 1000), (390_000, 801_000)], 1000);
        assert_eq!(sample.received_kbps, 20);
        assert_eq!(sample.lost_percent, 0.0);
        assert_eq!(sample.delay_variation_p95_ms, 410.0);
    }

    #[test]
    fn lossless_low_rate_passes_with_whole_packet_rounding() {
        let packet_size = 1392;
        let samples = RATES.map(|percent| {
            let offered = 1000 * percent / 100;
            let expected = offered * INTERVAL_MS as u32 / (packet_size * 8);
            let arrivals: Vec<_> = (0..expected)
                .map(|seq| {
                    let tx = seq * 400_000 / expected;
                    (tx, u64::from(tx))
                })
                .collect();
            Sample::assess(offered, expected, packet_size, &arrivals, 0)
        });
        assert!(samples[0].received_kbps < samples[0].offered_kbps * 95 / 100);
        let report = ProbeReport {
            ipv6: true,
            first_reply_ms: 1.0,
            packet_size,
            requested_kbps: 1_000,
            samples,
        };
        assert_eq!(report.suggested_kbps(), Some(800));
    }

    #[test]
    fn a_capped_test_reports_the_configured_and_tested_rates() {
        let good = Sample {
            offered_kbps: MAX_RATE_KBPS,
            received_kbps: MAX_RATE_KBPS,
            lost_percent: 0.0,
            delay_variation_p95_ms: 0.0,
            scheduled_kbps: MAX_RATE_KBPS,
        };
        let report = ProbeReport {
            ipv6: false,
            first_reply_ms: 1.0,
            packet_size: 1024,
            requested_kbps: 150_000,
            samples: [good; 3],
        };
        let summary = report.summary();
        assert!(summary[1].contains("Requested 150.0 Mbps · tested 100.0 Mbps"));
        assert_eq!(
            summary.last().unwrap(),
            "Suggested starting bitrate at least 80.0 Mbps. The test stops at 100.0 Mbps."
        );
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
