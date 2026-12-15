//! Lock-Free, Cache-Line-Aligned Packet Slab Arena (`PacketArena`)
//!
//! Eliminates per-packet heap allocations on the TUN <-> QUIC hot path by pre-allocating
//! fixed 64 KB + headroom slots managed by a lock-free `crossbeam::queue::ArrayQueue`.

use crossbeam::queue::ArrayQueue;
use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering};

/// Reserved headroom before packet payload for in-place `WireObfuscator` + `PacketHeader` + `virtio_net_hdr`.
pub const PACKET_HEADROOM: usize = 64;
/// Maximum payload capacity per slot (64 KB for GRO/GSO super-packets).
pub const PACKET_MAX_PAYLOAD: usize = 65536;
/// Total slot size rounded to 64-byte cache-line alignment.
pub const SLOT_STRIDE: usize = PACKET_HEADROOM + PACKET_MAX_PAYLOAD;

#[repr(C, align(64))]
struct AlignedSlot {
    data: UnsafeCell<[u8; SLOT_STRIDE]>,
}

// SAFETY: Access to each `AlignedSlot` is exclusively owned by the single `PacketSlot`
// holding its unique index popped from the lock-free `ArrayQueue`.
unsafe impl Sync for AlignedSlot {}
unsafe impl Send for AlignedSlot {}

/// Pre-allocated lock-free packet buffer arena.
pub struct PacketArena {
    slots: Box<[AlignedSlot]>,
    free_list: ArrayQueue<usize>,
}

impl PacketArena {
    /// Allocate an arena with `capacity` pre-zeroed 64 KB+headroom slots.
    pub fn new(capacity: usize) -> Arc<Self> {
        let cap = capacity.max(1);
        let mut vec = Vec::with_capacity(cap);
        let free_list = ArrayQueue::new(cap);
        for i in 0..cap {
            vec.push(AlignedSlot {
                data: UnsafeCell::new([0u8; SLOT_STRIDE]),
            });
            let _ = free_list.push(i);
        }
        Arc::new(Self {
            slots: vec.into_boxed_slice(),
            free_list,
        })
    }

    /// Acquire an exclusive packet slot in O(1) without heap allocation.
    #[inline]
    pub fn acquire(self: &Arc<Self>) -> Option<PacketSlot> {
        let idx = self.free_list.pop()?;
        Some(PacketSlot {
            arena: Arc::clone(self),
            idx,
            start: PACKET_HEADROOM,
            end: PACKET_HEADROOM,
        })
    }

    #[inline]
    pub fn available(&self) -> usize {
        self.free_list.len()
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }
}

/// Exclusive RAII handle to a single slot in `PacketArena`; returns slot on `Drop`.
pub struct PacketSlot {
    arena: Arc<PacketArena>,
    idx: usize,
    start: usize,
    end: usize,
}

impl PacketSlot {
    /// Writable payload slice (starting after `PACKET_HEADROOM`) for TUN/socket reads.
    #[inline]
    pub fn payload_buf_mut(&mut self) -> &mut [u8] {
        // SAFETY: `self.idx` is uniquely owned by this `PacketSlot`.
        let raw = unsafe { &mut *self.arena.slots[self.idx].data.get() };
        &mut raw[PACKET_HEADROOM..]
    }

    /// Commit `n` bytes written into `payload_buf_mut()`.
    #[inline]
    pub fn commit_write(&mut self, n: usize) {
        self.start = PACKET_HEADROOM;
        self.end = (PACKET_HEADROOM + n).min(SLOT_STRIDE);
    }

    /// Prepend `header` bytes in-place into the reserved headroom (zero copy, zero alloc).
    #[inline]
    pub fn prepend_in_place(&mut self, header: &[u8]) -> bool {
        if header.len() > self.start {
            return false;
        }
        self.start -= header.len();
        // SAFETY: `self.idx` is uniquely owned by this `PacketSlot`.
        let raw = unsafe { &mut *self.arena.slots[self.idx].data.get() };
        raw[self.start..self.start + header.len()].copy_from_slice(header);
        true
    }

    /// Active framed slice `[start..end]`.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `self.idx` is uniquely owned by this `PacketSlot`.
        let raw = unsafe { &*self.arena.slots[self.idx].data.get() };
        &raw[self.start..self.end]
    }

    /// Mutable active framed slice `[start..end]` (e.g. for in-place MSS clamping).
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `self.idx` is uniquely owned by this `PacketSlot`.
        let raw = unsafe { &mut *self.arena.slots[self.idx].data.get() };
        &mut raw[self.start..self.end]
    }
}

impl Drop for PacketSlot {
    #[inline]
    fn drop(&mut self) {
        let _ = self.arena.free_list.push(self.idx);
    }
}

/// Cache-line-padded lock-free atomic counters per peer session (eliminates false sharing).
#[repr(align(64))]
#[derive(Debug, Default)]
pub struct PeerAtomicCounters {
    pub datagrams_sent: AtomicU64,
    pub datagrams_received: AtomicU64,
    pub bytes_sent: AtomicU64,
    pub bytes_received: AtomicU64,
    pub confirmed_pmtu: AtomicU16,
    pub tx_seq: AtomicU32,
    pub last_activity_unix_ms: AtomicU64,
}

impl PeerAtomicCounters {
    pub fn new(initial_pmtu: u16) -> Self {
        Self {
            datagrams_sent: AtomicU64::new(0),
            datagrams_received: AtomicU64::new(0),
            bytes_sent: AtomicU64::new(0),
            bytes_received: AtomicU64::new(0),
            confirmed_pmtu: AtomicU16::new(initial_pmtu),
            tx_seq: AtomicU32::new(0),
            last_activity_unix_ms: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn record_tx(&self, bytes: u64) {
        self.datagrams_sent.fetch_add(1, Ordering::Relaxed);
        self.bytes_sent.fetch_add(bytes, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_rx(&self, bytes: u64) {
        self.datagrams_received.fetch_add(1, Ordering::Relaxed);
        self.bytes_received.fetch_add(bytes, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_packet_arena_zero_alloc_roundtrip_and_drop() {
        let arena = PacketArena::new(4);
        assert_eq!(arena.available(), 4);

        {
            let mut slot = arena.acquire().unwrap();
            assert_eq!(arena.available(), 3);

            slot.payload_buf_mut()[..5].copy_from_slice(b"HELLO");
            slot.commit_write(5);
            assert!(slot.prepend_in_place(b"HDR:"));
            assert_eq!(slot.as_slice(), b"HDR:HELLO");
        }

        assert_eq!(arena.available(), 4);
    }
}
