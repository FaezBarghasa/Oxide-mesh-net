//! End-to-end verification of zero-alloc XOR FEC recovery, negative/corrupt cases, and BBR congestion control.

use oxide_transport::config::{CongestionControl, TransportConfig, make_client_config};
use oxide_transport::fec::{
    FEC_BLOCK_SIZE, FEC_HEADER_LEN, FecShard, MAX_FEC_PAYLOAD, XorFecDecoder, XorFecEncoder,
};
use quinn::TransportConfig as QuinnTransportConfig;

#[test]
fn xor_fec_zero_alloc_recovers_one_drop_per_block_across_varying_lengths() {
    let mut encoder = XorFecEncoder::new(FEC_BLOCK_SIZE as u8);
    let mut decoder = XorFecDecoder::new();

    let total_packets = 40usize;
    let mut expected = Vec::with_capacity(total_packets);
    let mut recovered = Vec::new();
    let mut d_buf = [0u8; FEC_HEADER_LEN + MAX_FEC_PAYLOAD];
    let mut p_buf = [0u8; FEC_HEADER_LEN + MAX_FEC_PAYLOAD];

    for i in 0..total_packets {
        let len = 32 + (i * 19) % 180;
        let payload: Vec<u8> = (0..len).map(|j| ((i * 31 + j * 7) & 0xFF) as u8).collect();
        expected.push(payload.clone());

        let (d_len, p_len_opt) = encoder
            .encode_into(&payload, &mut d_buf, &mut p_buf)
            .expect("zero-alloc encode_into succeeds");
        let block_idx = i % FEC_BLOCK_SIZE;
        let drop_slot = (i / FEC_BLOCK_SIZE) % FEC_BLOCK_SIZE;

        if block_idx != drop_slot {
            assert!(decoder.insert_bytes(&d_buf[..d_len], |p| recovered.push(p.to_vec())));
        }
        if let Some(p_len) = p_len_opt {
            assert!(decoder.insert_bytes(&p_buf[..p_len], |p| recovered.push(p.to_vec())));
        }
    }

    assert_eq!(recovered.len(), expected.len());
    for pkt in &expected {
        assert!(
            recovered.contains(pkt),
            "missing recovered packet of len {}",
            pkt.len()
        );
    }
}

#[test]
fn xor_fec_rejects_corrupt_headers_and_survives_two_drop_block() {
    let mut encoder = XorFecEncoder::new(FEC_BLOCK_SIZE as u8);
    let mut decoder = XorFecDecoder::new();

    // Corrupt / truncated headers must be cleanly rejected
    assert!(FecShard::from_bytes(b"OFEC").is_none());
    assert!(FecShard::from_bytes(b"NOPE00000000").is_none());
    assert!(!decoder.insert_bytes(b"OFEC\x00\x00\x00\x01\x09\x04\x00\x04abcd", |_| {}));

    // Block 1: drop 2 shards (unrecoverable), ensure Block 2 still recovers cleanly
    let mut out = Vec::new();
    for i in 0..8usize {
        let payload = vec![i as u8; 64];
        let (data_shard, parity_opt) = encoder.encode(&payload);
        // Block 1 (i=0..3): drop 0 and 1
        if i != 0 && i != 1 && i != 5 {
            out.extend(decoder.insert(data_shard));
        }
        if let Some(p) = parity_opt {
            out.extend(decoder.insert(p));
        }
    }
    // Block 1 delivered 2 of 4; Block 2 delivered 3 directly + 1 recovered = 4 => 6 total
    assert_eq!(out.len(), 6);
    assert!(out.contains(&vec![5u8; 64]));
}

#[test]
fn congestion_control_bbr_cubic_newreno_configure_cleanly() {
    for cc in [
        CongestionControl::Bbr,
        CongestionControl::Cubic,
        CongestionControl::NewReno,
    ] {
        let mut quinn_transport = QuinnTransportConfig::default();
        cc.configure(&mut quinn_transport);

        let cfg = TransportConfig {
            congestion_control: cc,
            ..Default::default()
        };
        let client_cfg = make_client_config(&cfg);
        assert!(client_cfg.is_ok(), "make_client_config failed for {:?}", cc);
    }
}
