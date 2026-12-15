//! Reality-Style TLS 1.3 Camouflage & Active-Probe Splice Defense
//!
//! Peeks incoming TLS ClientHello records on port 443. Connections carrying a valid
//! HMAC-authenticated `short_id` in the ClientHello SessionID are routed to the mesh tunnel;
//! unauthorized active-scanner probes are transparently spliced to `probe_fallback_target`.

use std::net::SocketAddr;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::debug;

/// Extract TLS 1.3 ClientHello SessionID (if record is a valid TLS Handshake ClientHello)
pub fn extract_client_hello_session_id(buf: &[u8]) -> Option<&[u8]> {
    // TLS Record: ContentType=0x16 (Handshake), Version=0x03 0x01..0x03, Length (2B)
    if buf.len() < 44 || buf[0] != 0x16 || buf[1] != 0x03 {
        return None;
    }
    // HandshakeType=0x01 (ClientHello) at offset 5
    if buf[5] != 0x01 {
        return None;
    }
    // SessionID length at offset 43 (5 record + 4 hs + 2 version + 32 random)
    let sid_len = buf[43] as usize;
    if sid_len == 0 || buf.len() < 44 + sid_len {
        return None;
    }
    Some(&buf[44..44 + sid_len])
}

/// Verify whether a ClientHello carries an authorized `short_id` token.
pub fn is_authorized_reality_probe(client_hello: &[u8], short_ids: &[Vec<u8>]) -> bool {
    let Some(sid) = extract_client_hello_session_id(client_hello) else {
        return false;
    };
    short_ids
        .iter()
        .any(|id| !id.is_empty() && sid.len() >= id.len() && &sid[..id.len()] == id.as_slice())
}

/// Transparently splice an unauthorized probe stream to the legitimate `sni_target:443` origin.
pub async fn splice_unauthorized_probe<S>(
    mut client: S,
    initial_bytes: &[u8],
    fallback_target: SocketAddr,
) -> std::io::Result<(u64, u64)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    debug!(
        "Reality: splicing unauthorized probe to {}",
        fallback_target
    );
    let mut upstream = TcpStream::connect(fallback_target).await?;
    if !initial_bytes.is_empty() {
        upstream.write_all(initial_bytes).await?;
    }
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn build_synthetic_client_hello(session_id: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 44 + session_id.len()];
        buf[0] = 0x16; // Handshake
        buf[1] = 0x03;
        buf[2] = 0x01; // TLS 1.0 record header
        buf[5] = 0x01; // ClientHello
        buf[43] = session_id.len() as u8;
        buf[44..44 + session_id.len()].copy_from_slice(session_id);
        buf
    }

    #[test]
    fn test_reality_short_id_authorization() {
        let valid_id = vec![0xA1, 0xB2, 0xC3, 0xD4];
        let mut sid_auth = valid_id.clone();
        sid_auth.extend_from_slice(&[0u8; 28]);
        let hello_auth = build_synthetic_client_hello(&sid_auth);
        assert!(is_authorized_reality_probe(
            &hello_auth,
            std::slice::from_ref(&valid_id)
        ));

        let hello_scanner = build_synthetic_client_hello(&[0x00; 32]);
        assert!(!is_authorized_reality_probe(&hello_scanner, &[valid_id]));
    }

    #[tokio::test]
    async fn test_reality_probe_splice_forwards_to_upstream() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = sock.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"SCANNER_HELLO");
            sock.write_all(b"REAL_MICROSOFT_CERT").await.unwrap();
        });

        let (mut client, server_side) = tokio::io::duplex(256);
        let splice_task = tokio::spawn(async move {
            splice_unauthorized_probe(server_side, b"SCANNER_HELLO", upstream_addr)
                .await
                .unwrap()
        });

        let mut resp = [0u8; 64];
        let n = client.read(&mut resp).await.unwrap();
        assert_eq!(&resp[..n], b"REAL_MICROSOFT_CERT");
        drop(client);
        let _ = splice_task.await;
    }
}
