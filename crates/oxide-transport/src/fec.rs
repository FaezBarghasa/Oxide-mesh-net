//! Adaptive Zero-Alloc XOR Forward Error Correction (`K=4`) for lossy networks

/// Default number of data datagrams per XOR parity block.
pub const FEC_BLOCK_SIZE: usize = 4;

/// Maximum supported FEC block size (`K`).
pub const MAX_FEC_K: usize = 16;

/// Maximum payload bytes per FEC shard (fits standard MTU without fragmentation).
pub const MAX_FEC_PAYLOAD: usize = 1500;

/// Wire header size (`OFEC` + `block_id: u32` + `index: u8` + `k: u8` + `orig_len: u16`).
pub const FEC_HEADER_LEN: usize = 12;

/// Header magic identifying an encoded FEC data or parity shard (`"OFEC"`).
pub const FEC_MAGIC: [u8; 4] = *b"OFEC";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FecShard {
    pub block_id: u32,
    pub index: u8,
    pub k: u8,
    pub orig_len: u16,
    pub payload: Vec<u8>,
}

impl FecShard {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(FEC_HEADER_LEN + self.payload.len());
        Self::write_header(&mut out, self.block_id, self.index, self.k, self.orig_len);
        out.extend_from_slice(&self.payload);
        out
    }

    #[inline]
    pub fn write_header(out: &mut Vec<u8>, block_id: u32, index: u8, k: u8, orig_len: u16) {
        out.extend_from_slice(&FEC_MAGIC);
        out.extend_from_slice(&block_id.to_be_bytes());
        out.push(index);
        out.push(k);
        out.extend_from_slice(&orig_len.to_be_bytes());
    }

    #[inline]
    pub fn encode_header_slice(
        out: &mut [u8],
        block_id: u32,
        index: u8,
        k: u8,
        orig_len: u16,
    ) -> Option<usize> {
        if out.len() < FEC_HEADER_LEN {
            return None;
        }
        out[0..4].copy_from_slice(&FEC_MAGIC);
        out[4..8].copy_from_slice(&block_id.to_be_bytes());
        out[8] = index;
        out[9] = k;
        out[10..12].copy_from_slice(&orig_len.to_be_bytes());
        Some(FEC_HEADER_LEN)
    }

    #[inline]
    pub fn parse_header(buf: &[u8]) -> Option<(u32, u8, u8, u16, &[u8])> {
        if buf.len() < FEC_HEADER_LEN || buf[..4] != FEC_MAGIC {
            return None;
        }
        let block_id = u32::from_be_bytes(buf[4..8].try_into().ok()?);
        let index = buf[8];
        let k = buf[9];
        let orig_len = u16::from_be_bytes(buf[10..12].try_into().ok()?);
        if (k as usize) < 2 || (k as usize) > MAX_FEC_K || index > k {
            return None;
        }
        let payload = &buf[FEC_HEADER_LEN..];
        if payload.len() > MAX_FEC_PAYLOAD {
            return None;
        }
        if index < k && orig_len as usize != payload.len() {
            return None;
        }
        Some((block_id, index, k, orig_len, payload))
    }

    pub fn from_bytes(buf: &[u8]) -> Option<Self> {
        let (block_id, index, k, orig_len, payload) = Self::parse_header(buf)?;
        Some(Self {
            block_id,
            index,
            k,
            orig_len,
            payload: payload.to_vec(),
        })
    }
}

/// Zero-allocation encoder emitting `K` data shards and 1 XOR parity shard per block.
#[derive(Debug)]
pub struct XorFecEncoder {
    k: u8,
    block_id: u32,
    index: u8,
    parity_buf: [u8; MAX_FEC_PAYLOAD],
    parity_max_len: usize,
    parity_len_xor: u16,
}

impl XorFecEncoder {
    pub fn new(k: u8) -> Self {
        Self {
            k: k.clamp(2, MAX_FEC_K as u8),
            block_id: 1,
            index: 0,
            parity_buf: [0u8; MAX_FEC_PAYLOAD],
            parity_max_len: 0,
            parity_len_xor: 0,
        }
    }

    /// Zero-allocation hot-path encode into caller-provided `data_out` and `parity_out` buffers.
    /// Returns `Some((data_wire_len, Option<parity_wire_len>))` or `None` if input/buffers exceed bounds.
    pub fn encode_into(
        &mut self,
        data: &[u8],
        data_out: &mut [u8],
        parity_out: &mut [u8],
    ) -> Option<(usize, Option<usize>)> {
        if data.len() > MAX_FEC_PAYLOAD
            || data_out.len() < FEC_HEADER_LEN + data.len()
            || parity_out.len() < FEC_HEADER_LEN + MAX_FEC_PAYLOAD
        {
            return None;
        }
        let orig_len = data.len() as u16;
        if data.len() > self.parity_max_len {
            self.parity_max_len = data.len();
        }
        for (p, &b) in self.parity_buf[..data.len()].iter_mut().zip(data.iter()) {
            *p ^= b;
        }
        self.parity_len_xor ^= orig_len;

        FecShard::encode_header_slice(data_out, self.block_id, self.index, self.k, orig_len)?;
        data_out[FEC_HEADER_LEN..FEC_HEADER_LEN + data.len()].copy_from_slice(data);
        let data_wire_len = FEC_HEADER_LEN + data.len();

        self.index += 1;
        let parity_wire_len = if self.index >= self.k {
            let plen = self.parity_max_len;
            FecShard::encode_header_slice(
                parity_out,
                self.block_id,
                self.k,
                self.k,
                self.parity_len_xor,
            )?;
            parity_out[FEC_HEADER_LEN..FEC_HEADER_LEN + plen]
                .copy_from_slice(&self.parity_buf[..plen]);
            self.parity_buf[..plen].fill(0);
            self.parity_max_len = 0;
            self.parity_len_xor = 0;
            self.block_id = self.block_id.wrapping_add(1);
            self.index = 0;
            Some(FEC_HEADER_LEN + plen)
        } else {
            None
        };

        Some((data_wire_len, parity_wire_len))
    }

    /// Convenience allocating wrapper returning `(data_shard, Option<parity_shard>)`.
    pub fn encode(&mut self, data: &[u8]) -> (FecShard, Option<FecShard>) {
        let mut d_buf = [0u8; FEC_HEADER_LEN + MAX_FEC_PAYLOAD];
        let mut p_buf = [0u8; FEC_HEADER_LEN + MAX_FEC_PAYLOAD];
        let Some((d_len, p_len_opt)) = self.encode_into(data, &mut d_buf, &mut p_buf) else {
            return (
                FecShard {
                    block_id: self.block_id,
                    index: self.index,
                    k: self.k,
                    orig_len: data.len().min(u16::MAX as usize) as u16,
                    payload: data.to_vec(),
                },
                None,
            );
        };
        let d_shard = FecShard::from_bytes(&d_buf[..d_len]).unwrap_or(FecShard {
            block_id: 0,
            index: 0,
            k: self.k,
            orig_len: 0,
            payload: Vec::new(),
        });
        let p_shard = p_len_opt.and_then(|plen| FecShard::from_bytes(&p_buf[..plen]));
        (d_shard, p_shard)
    }
}

#[derive(Debug, Clone)]
struct SlotBuf {
    occupied: bool,
    len: u16,
    buf: [u8; MAX_FEC_PAYLOAD],
}

impl Default for SlotBuf {
    fn default() -> Self {
        Self {
            occupied: false,
            len: 0,
            buf: [0u8; MAX_FEC_PAYLOAD],
        }
    }
}

/// Zero-allocation decoder recovering any single lost data shard in a `K`-packet block.
#[derive(Debug)]
pub struct XorFecDecoder {
    active_block: u32,
    k: u8,
    received: [SlotBuf; MAX_FEC_K],
    parity_occupied: bool,
    parity_len_xor: u16,
    parity_raw_len: usize,
    parity_buf: [u8; MAX_FEC_PAYLOAD],
    recovered_block: bool,
}

impl Default for XorFecDecoder {
    fn default() -> Self {
        Self {
            active_block: 0,
            k: FEC_BLOCK_SIZE as u8,
            received: std::array::from_fn(|_| SlotBuf::default()),
            parity_occupied: false,
            parity_len_xor: 0,
            parity_raw_len: 0,
            parity_buf: [0u8; MAX_FEC_PAYLOAD],
            recovered_block: false,
        }
    }
}

impl XorFecDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset_block(&mut self, block_id: u32, k: u8) {
        self.active_block = block_id;
        self.k = k.clamp(2, MAX_FEC_K as u8);
        for slot in &mut self.received {
            slot.occupied = false;
            slot.len = 0;
        }
        self.parity_occupied = false;
        self.parity_len_xor = 0;
        self.parity_raw_len = 0;
        self.recovered_block = false;
    }

    /// Zero-allocation hot-path decode: parses raw `OFEC` wire bytes and invokes `on_payload`
    /// for each direct or XOR-recovered datagram payload.
    pub fn insert_bytes<F: FnMut(&[u8])>(&mut self, raw: &[u8], mut on_payload: F) -> bool {
        let Some((block_id, index, k, orig_len, payload)) = FecShard::parse_header(raw) else {
            return false;
        };

        if block_id != self.active_block {
            self.reset_block(block_id, k);
        }

        if index < self.k {
            let idx = index as usize;
            if idx < self.received.len() && !self.received[idx].occupied {
                self.received[idx].occupied = true;
                self.received[idx].len = orig_len;
                self.received[idx].buf[..payload.len()].copy_from_slice(payload);
                on_payload(payload);
            }
        } else if index == self.k {
            self.parity_occupied = true;
            self.parity_len_xor = orig_len;
            self.parity_raw_len = payload.len();
            self.parity_buf[..payload.len()].copy_from_slice(payload);
        }

        if !self.recovered_block && self.parity_occupied {
            let k_usize = self.k as usize;
            let mut missing_count = 0usize;
            let mut miss_idx = 0usize;
            for (i, slot) in self.received[..k_usize].iter().enumerate() {
                if !slot.occupied {
                    missing_count += 1;
                    miss_idx = i;
                }
            }

            if missing_count == 1 {
                let mut rec_len = self.parity_len_xor;
                let mut rec = [0u8; MAX_FEC_PAYLOAD];
                rec[..self.parity_raw_len].copy_from_slice(&self.parity_buf[..self.parity_raw_len]);

                for (i, slot) in self.received[..k_usize].iter().enumerate() {
                    if i != miss_idx && slot.occupied {
                        rec_len ^= slot.len;
                        let slen = (slot.len as usize).min(MAX_FEC_PAYLOAD);
                        for (r, &b) in rec[..slen].iter_mut().zip(slot.buf[..slen].iter()) {
                            *r ^= b;
                        }
                    }
                }

                let final_len = rec_len as usize;
                if final_len <= MAX_FEC_PAYLOAD {
                    self.received[miss_idx].occupied = true;
                    self.received[miss_idx].len = rec_len;
                    self.received[miss_idx].buf[..final_len].copy_from_slice(&rec[..final_len]);
                    self.recovered_block = true;
                    on_payload(&rec[..final_len]);
                }
            }
        }

        true
    }

    /// Convenience allocating wrapper for `FecShard`.
    pub fn insert(&mut self, shard: FecShard) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let wire = shard.to_bytes();
        self.insert_bytes(&wire, |p| out.push(p.to_vec()));
        out
    }
}
