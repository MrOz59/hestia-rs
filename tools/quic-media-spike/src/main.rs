use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use quinn::rustls::RootCertStore;
use quinn::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig};
use tokio::sync::mpsc;
use tokio::time::timeout;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn server_certificate() -> Result<(CertificateDer<'static>, PrivatePkcs8KeyDer<'static>)> {
    let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    Ok((
        certificate.cert.der().clone(),
        certificate.signing_key.serialize_der().into(),
    ))
}

fn pinned_config(certificate: CertificateDer<'static>) -> Result<ClientConfig> {
    let mut trusted = RootCertStore::empty();
    trusted.add(certificate)?;
    Ok(ClientConfig::with_root_certificates(Arc::new(trusted))?)
}

async fn echo_media(server: Endpoint, paths: mpsc::Sender<SocketAddr>) -> Result<()> {
    let connection = loop {
        let incoming = server.accept().await.ok_or("server closed")?;
        if let Ok(connection) = incoming.await {
            break connection;
        }
    };
    for turn in 0..2 {
        let (mut send, mut recv) = connection.accept_bi().await?;
        let request = recv.read_to_end(32).await?;
        // A marker on the protected stream stands in for app negotiation.
        // Pairing and authorizing a real client's identity belong above QUIC.
        assert_eq!(request, [b'H', b'S', turn]);
        send.write_all(&[turn]).await?;
        send.finish()?;
        let media = connection.read_datagram().await?;
        assert_eq!(media[0], turn);
        connection.send_datagram(media)?;
        paths.send(connection.remote_address()).await?;
    }
    connection.closed().await;
    Ok(())
}

async fn exchange(connection: &Connection, turn: u8) -> Result<usize> {
    let (mut send, mut recv) = connection.open_bi().await?;
    send.write_all(&[b'H', b'S', turn]).await?;
    send.finish()?;
    assert_eq!(recv.read_to_end(8).await?, [turn]);
    let size = connection.max_datagram_size().ok_or("datagrams unavailable")?.min(1100);
    let payload = vec![turn; size];
    connection.send_datagram(payload.clone().into())?;
    assert_eq!(&connection.read_datagram().await?[..], &payload);
    Ok(size)
}

async fn evaluate(ip: IpAddr) -> Result<()> {
    let local = SocketAddr::new(ip, 0);
    let (certificate, signer) = server_certificate()?;
    let server = Endpoint::server(
        ServerConfig::with_single_cert(vec![certificate.clone()], signer.into())?,
        local,
    )?;
    let address = server.local_addr()?;
    let (paths, mut observed) = mpsc::channel(2);
    let server_task = tokio::spawn(echo_media(server, paths));

    let (wrong_certificate, _) = server_certificate()?;
    let mut rejected = Endpoint::client(local)?;
    rejected.set_default_client_config(pinned_config(wrong_certificate)?);
    assert!(rejected.connect(address, "localhost")?.await.is_err());
    rejected.close(0u32.into(), b"untrusted peer rejected");

    let mut client = Endpoint::client(local)?;
    client.set_default_client_config(pinned_config(certificate)?);
    let connection = client.connect(address, "localhost")?.await?;
    let id = connection.stable_id();
    let before = exchange(&connection, 0).await?;
    let original = observed.recv().await.ok_or("missing initial source address")?;

    let new_socket = UdpSocket::bind(local)?;
    let rebound = new_socket.local_addr()?;
    client.rebind(new_socket)?;
    let after = exchange(&connection, 1).await?;
    let migrated = observed.recv().await.ok_or("missing migrated source address")?;
    assert_ne!(original, rebound);
    assert_eq!(migrated, rebound);
    assert_eq!(connection.stable_id(), id);

    println!(
        "IPv{} · wrong certificate rejected · {} and {} byte media datagrams echoed · source port migrated on the same connection",
        if ip.is_ipv6() { 6 } else { 4 },
        before,
        after,
    );
    connection.close(0u32.into(), b"finished");
    server_task.await??;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    timeout(Duration::from_secs(8), evaluate(Ipv4Addr::LOCALHOST.into())).await??;
    timeout(Duration::from_secs(8), evaluate(Ipv6Addr::LOCALHOST.into())).await??;
    Ok(())
}
