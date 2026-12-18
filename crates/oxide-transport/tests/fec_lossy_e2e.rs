//! End-to-end verification of XOR FEC recovery under 25% packet loss and BBR congestion control.

use oxide_transport::config::{CongestionControl, TransportConfig, make_client_config};
use oxide_transport::fec::{FEC_BLOCK_SIZE, FecShard, XorFecDecoder, XorFecEncoder};
use quinn::TransportConfig as QuinnTransportConfig;

#[test]
fn xor_fec_recovers_one_drop_per_block_across_varying_lengths() {
    let mut encoder = XorFecEncoder::new(FEC_BLOCK_SIZE as u8);
    let mut decoder = XorFecDecoder::new();

    // 40 packets = 10 blocks of K=4, dropping 1 different index per block (25% loss).
    let total_packets = 40usize;
    let mut expected = Vec::with_capacity(total_packets);
    let mut recovered = Vec::new();

    for i in 0..total_packets {
        let len = 32 + (i * 19) % 180;
        let payload: Vec<u8> = (0..len).map(|j| ((i * 31 + j * 7) & 0xFF) as u8).collect();
        expected.push(payload.clone());

        let (data_shard, parity_opt) = encoder.encode(&payload);
        let block_idx = i % FEC_BLOCK_SIZE;
        let drop_slot = (i / FEC_BLOCK_SIZE) % FEC_BLOCK_SIZE;

        // Wire round-trip serialization check for every transmitted shard
        if block_idx != drop_slot {
            let wire = data_shard.to_bytes();
            let parsed = FecShard::from_bytes(&wire).expect("valid data shard wire format");
            recovered.extend(decoder.insert(parsed));
        }
        if let Some(parity) = parity_opt {
            let wire = parity.to_bytes();
            let parsed = FecShard::from_bytes(&wire).expect("valid parity shard wire format");
            recovered.extend(decoder.insert(parsed));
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
