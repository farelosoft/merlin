//! Costos del store: append (uno y en lote), replay y lectura de artifacts
//! por tramos. El tramo de un artifact debe costar lo mismo con 1 MB que con
//! 64 MB.
//!
//! Uso: cargo run --release -p merlin-store --example store
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_domain::SessionId;
use merlin_ports::{ArtifactStore, EventStore, Offset, UnixMillis};
use merlin_store::SqliteStore;
use std::time::Instant;

const CHUNK: usize = 16 * 1024;

fn ms(t: Instant, n: usize) -> f64 {
    t.elapsed().as_secs_f64() * 1e3 / n as f64
}

fn main() {
    let dir = tempfile::tempdir().expect("tmp");
    let store = SqliteStore::open(&dir.path().join("bench.db")).expect("open");
    let s = SessionId::from_u128(1);
    let payload = vec![b'x'; 2048];
    let batch: Vec<(&str, &[u8])> = (0..10).map(|_| ("K", payload.as_slice())).collect();
    pollster::block_on(async {
        let n = 500;
        let t = Instant::now();
        for i in 0..n {
            store
                .append(s, UnixMillis(i), &[("K", &payload)])
                .await
                .expect("append");
        }
        println!("append de 1 evento: {:.3} ms", ms(t, n as usize));

        // Con proyección (ADR-0019): un `ModelResponded` de ~2 KB contra el
        // mismo payload con otro kind. Presupuesto: < 5 % más.
        let json = format!(
            r#"{{"type":"model_responded","turn":1,"step":1,"content":[{{"type":"text","text":"{}"}}],"stop":"end_turn","usage":{{"input":1200,"output":300,"cache_read":800,"cache_write":0}},"latency_ms":900,"ttft_ms":200}}"#,
            "x".repeat(1800)
        );
        let n = 2000;
        let (mut plain, mut projected) = (0f64, 0f64);
        for round in 0..4 {
            let s2 = SessionId::from_u128(100 + round);
            let t = Instant::now();
            for i in 0..n {
                store
                    .append(s2, UnixMillis(i), &[("Otro", json.as_bytes())])
                    .await
                    .expect("append");
            }
            plain += ms(t, n as usize);
            let s3 = SessionId::from_u128(200 + round);
            let t = Instant::now();
            for i in 0..n {
                store
                    .append(s3, UnixMillis(i), &[("ModelResponded", json.as_bytes())])
                    .await
                    .expect("append");
            }
            projected += ms(t, n as usize);
        }
        println!(
            "append de ModelResponded: {:.4} ms con proyección, {:.4} ms sin ella ({:+.1} %)",
            projected / 4.0,
            plain / 4.0,
            (projected / plain - 1.0) * 100.0
        );

        let n = 100;
        let t = Instant::now();
        for i in 0..n {
            store
                .append(s, UnixMillis(i), &batch)
                .await
                .expect("append");
        }
        println!("append de 10 eventos: {:.3} ms", ms(t, n as usize));

        let t = Instant::now();
        let events = store.read(s, Offset(1), usize::MAX).await.expect("read");
        println!("replay de {} eventos: {:.2} ms", events.len(), ms(t, 1));

        for mb in [1usize, 16, 64] {
            let id = store.put("bench", vec![b'y'; mb << 20]).await.expect("put");
            let (mut off, mut gets) = (0u64, 0);
            let t = Instant::now();
            while off < 4 << 20 && off < (mb << 20) as u64 {
                off += store.get(&id, off, CHUNK).await.expect("get").bytes.len() as u64;
                gets += 1;
            }
            println!(
                "artifact de {mb} MB: {:.3} ms por tramo de 16 KB",
                ms(t, gets)
            );
        }
    });
}
