//! Zero-cost I/O and time abstractions for deterministic simulation (`oxide-sim`) and production runtime.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// Deterministic or wall-clock time source.
pub trait NetClock: Send + Sync {
    fn now(&self) -> Instant;
    fn unix_timestamp_secs(&self) -> u64;
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send;
}

/// Abstract UDP / datagram socket for production (`tokio::net::UdpSocket`) or `SimNet`.
pub trait PacketSocket: Send + Sync {
    fn local_addr(&self) -> io::Result<SocketAddr>;
    fn send_to(
        &self,
        buf: &[u8],
        target: SocketAddr,
    ) -> impl Future<Output = io::Result<usize>> + Send;
    fn recv_from(
        &self,
        buf: &mut [u8],
    ) -> impl Future<Output = io::Result<(usize, SocketAddr)>> + Send;
}

/// Production wall-clock implementation.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl NetClock for SystemClock {
    #[inline]
    fn now(&self) -> Instant {
        Instant::now()
    }

    #[inline]
    fn unix_timestamp_secs(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs()
    }

    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send {
        tokio_sleep_shim(duration)
    }
}

#[cfg(unix)]
async fn tokio_sleep_shim(duration: Duration) {
    // Lightweight fallback without forcing tokio dependency in oxide-core
    std::thread::sleep(duration);
}

#[cfg(not(unix))]
async fn tokio_sleep_shim(duration: Duration) {
    std::thread::sleep(duration);
}
