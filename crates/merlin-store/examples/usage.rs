//! `merlin usage --month` con 1 M de filas de uso repartidas en un año
//! (ADR-0019, presupuesto < 50 ms).
//!
//! Uso: cargo run --release -p merlin-store --example usage
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_store::{GroupBy, UsageDb};
use std::time::Instant;

const DAY: u64 = 86_400_000;

fn main() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("bench.db");
    drop(UsageDb::open(&path).expect("open"));
    let conn = rusqlite::Connection::open(&path).expect("conn");
    let now: u64 = 400 * DAY;
    // 2.000 sesiones y 1 M de pasos en los últimos 365 días.
    conn.execute_batch(&format!(
        "BEGIN;
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 1999)
         INSERT INTO sessions (session_id, last_offset, seq, provider, model, project, role)
         SELECT printf('s%05d', i), 1, i, 'gemini', 'gemini-4-hydrogen',
                printf('p%d', i % 7), CASE WHEN i % 10 = 0 THEN 'melba' ELSE 'agent' END
         FROM n;
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 999999)
         INSERT INTO usage_events
            (session_id, event_offset, ts, input, output, cache_read, cache_write)
         SELECT printf('s%05d', i % 2000), i + 1, {now} - (i * 31536) % {year},
                1000 + i % 5000, 200, i % 3000, 0
         FROM n;
         COMMIT;",
        year = 365 * DAY,
    ))
    .expect("datos");
    drop(conn);
    let db = UsageDb::open(&path).expect("open");
    for by in [
        GroupBy::Day,
        GroupBy::Model,
        GroupBy::Project,
        GroupBy::Session,
    ] {
        let mut best = f64::MAX;
        let mut rows = 0;
        for _ in 0..5 {
            let t = Instant::now();
            let r = db.report(now - 30 * DAY, None, by).expect("report");
            best = best.min(t.elapsed().as_secs_f64() * 1e3);
            rows = r.iter().map(|g| g.calls).sum::<u64>();
        }
        println!("--month --by {by:?}: {best:.1} ms ({rows} llamadas de 1 M; presupuesto 50 ms)");
    }
}
