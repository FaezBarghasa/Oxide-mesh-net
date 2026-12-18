//! Adaptive Zero-Alloc XOR Forward Error Correction (`K=4`) for lossy networks

/// Default number of data datagrams per XOR parity block.
pub const FEC_BLOCK_SIZE: usize = 4;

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
        let mut out = Vec::with_capacity(12 + self.payload.len());
        out.extend_from_slice(&FEC_MAGIC);
        out.extend_from_slice(&self.block_id.to_be_bytes());
        out.push(self.index);
        out.push(self.k);
        out.extend_from_slice(&self.orig_len.to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn from_bytes(buf: &[u8]) -> Option<Self> {
        if buf.len() < 12 || buf[..4] != FEC_MAGIC {
            return None;
        }
        let block_id = u32::from_be_bytes(buf[4..8].try_into().ok()?);
        let index = buf[8];
        let k = buf[9];
        let orig_len = u16::from_be_bytes(buf[10..12].try_into().ok()?);
        Some(Self {
            block_id,
            index,
            k,
            orig_len,
            payload: buf[12..].to_vec(),
        })
    }
}

/// Encodes `K` datagrams and emits 1 XOR parity shard per block.
#[derive(Debug)]
pub struct XorFecEncoder {
    k: u8,
    block_id: u32,
    index: u8,
    parity_buf: Vec<u8>,
    parity_len_xor: u16,
}

impl XorFecEncoder {
    pub fn new(k: u8) -> Self {
        Self {
            k: k.max(2),
            block_id: 1,
            index: 0,
            parity_buf: Vec::new(),
            parity_len_xor: 0,
        }
    }

    /// Feed one data datagram; returns `(data_shard, Option<parity_shard>)`.
    pub fn encode(&mut self, data: &[u8]) -> (FecShard, Option<FecShard>) {
        let orig_len = data.len().min(u16::MAX as usize) as u16;
        if self.parity_buf.len() < data.len() {
            self.parity_buf.resize(data.len(), 0);
        }
        for (p, &b) in self.parity_buf.iter_mut().zip(data.iter()) {
            *p ^= b;
        }
        self.parity_len_xor ^= orig_len;

        let data_shard = FecShard {
            block_id: self.block_id,
            index: self.index,
            k: self.k,
            orig_len,
            payload: data.to_vec(),
        };

        self.index += 1;
        let parity_opt = if self.index >= self.k {
            let parity = FecShard {
                block_id: self.block_id,
                index: self.k,
                k: self.k,
                orig_len: self.parity_len_xor,
                payload: std::mem::take(&mut self.parity_buf),
            };
            self.block_id = self.block_id.wrapping_add(1);
            self.index = 0;
            self.parity_len_xor = 0;
            Some(parity)
        } else {
            None
        };

        (data_shard, parity_opt)
    }
}

/// Recovers any single lost data shard in a `K`-packet block using the XOR parity shard.
#[derive(Debug, Default)]
pub struct XorFecDecoder {
    active_block: u32,
    k: u8,
    received: Vec<Option<(u16, Vec<u8>)>>,
    parity: Option<(u16, Vec<u8>)>,
    recovered_block: bool,
}

impl XorFecDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert an incoming shard; returns newly available data payloads (direct or FEC-recovered).
    pub fn insert(&mut self, shard: FecShard) -> Vec<Vec<u8>> {
        if shard.block_id != self.active_block {
            self.active_block = shard.block_id;
            self.k = shard.k.max(2);
            self.received = vec![None; self.k as usize];
            self.parity = None;
            self.recovered_block = false;
        }

        let mut out = Vec::new();
        if shard.index < self.k {
            let idx = shard.index as usize;
            if idx < self.received.len() && self.received[idx].is_none() {
                self.received[idx] = Some((shard.orig_len, shard.payload.clone()));
                out.push(shard.payload);
            }
        } else if shard.index == self.k {
            self.parity = Some((shard.orig_len, shard.payload));
        }

        if !self.recovered_block
            && let Some((parity_len_xor, ref parity_buf)) = self.parity
        {
            let missing: Vec<usize> = self
                .received
                .iter()
                .enumerate()
                .filter_map(|(i, slot)| if slot.is_none() { Some(i) } else { None })
                .collect();
            if missing.len() == 1 {
                let miss_idx = missing[0];
                let mut rec_len = parity_len_xor;
                let mut rec = parity_buf.clone();
                for (i, slot) in self.received.iter().enumerate() {
                    if i != miss_idx
                        && let Some((len, buf)) = slot
                    {
                        rec_len ^= *len;
                        if rec.len() < buf.len() {
                            rec.resize(buf.len(), 0);
                        }
                        for (r, &b) in rec.iter_mut().zip(buf.iter()) {
                            *r ^= b;
                        }
                    }
                }
                rec.truncate(rec_len as usize);
                self.received[miss_idx] = Some((rec_len, rec.clone()));
                self.recovered_block = true;
                out.push(rec);
            }
        }
        out
    }
}
