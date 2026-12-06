# QUIC for interactive media

The loopback prototype exercises Quinn with pinned TLS, one reliable control
exchange, and unreliable media datagrams on the same connection. It rejects an
untrusted certificate, then changes the client UDP socket and checks that the
host sees the new port and continues exchanging control and media. It runs on
both IPv4 and IPv6 and binds only to loopback. The crate is independent of
Hestia's production workspace.

Run it from the repository root.

```sh
cargo run --locked --manifest-path tools/quic-media-spike/Cargo.toml
```

The local run exchanged 1,100-byte datagrams in both directions before and after
each migration. This demonstrates QUIC transport behavior. It leaves browser
support, real NAT traversal, device power and production streaming performance
for a separate test matrix. [Quinn endpoint
rebind](https://docs.rs/quinn/0.11.12/quinn/struct.Endpoint.html#method.rebind)
and [RFC 9000 migration](https://www.rfc-editor.org/rfc/rfc9000.html#section-9).

## Where it fits

- Keep paired GameStream available. Offer QUIC after an authenticated capability
  exchange, and preserve any requirement for encrypted media across transport
  fallback. Bind native QUIC authentication to the existing paired client.
  Authorize launch and input after confirmation of the handshake. TLS early
  data can be replayed. [RFC 9001](https://www.rfc-editor.org/rfc/rfc9001.html#section-9.2)
- Use reliable streams for commands and input transitions. Send deadline-bound
  video and audio in QUIC DATAGRAM frames. Use the negotiated datagram limit,
  pace outgoing traffic and discard media past its deadline. Keep packet repair
  within those deadlines and lower the encoder target when the send queue or
  loaded delay grows. QUIC congestion control alone cannot decide when a frame
  is too late to play. [RFC 9221](https://www.rfc-editor.org/rfc/rfc9221.html)
  and [SQP interactive-video evaluation](https://research.google/pubs/sqp-congestion-control-for-low-latency-interactive-video-streaming/).
- Treat path migration and finding a direct path as separate operations. QUIC
  can validate an address change on an existing connection. A direct candidate
  still needs reachability through the firewall or NAT. An authenticated relay
  remains useful for clients that cannot connect directly. [RFC
  9000](https://www.rfc-editor.org/rfc/rfc9000.html#section-8.2) and [ICE
  RFC 8445](https://www.rfc-editor.org/rfc/rfc8445.html).
- Treat browser WebTransport as its own compatibility test. Pairing in a web
  client needs an application credential. The browser's certificate hash route
  has certificate restrictions and a short validity window. [WebTransport
  specification](https://www.w3.org/TR/webtransport/#custom-certificate-requirements).

## What to compare before integrating

Compare encrypted GameStream and QUIC with the same host, codec, resolution,
frame rate, and path. Cover native IPv4 and IPv6, direct VPN, relay, and a real
Wi-Fi-to-cellular change. Include sustained load, keyframe bursts, correlated
loss, reduced MTU, and networks that block UDP. Capture first-picture time,
p95 input-to-present latency, time frozen, audio gaps, recovery time, and
Android CPU and power usage. Prefer QUIC in a release only after that comparison
shows where it improves playback and where GameStream should stay preferred.
