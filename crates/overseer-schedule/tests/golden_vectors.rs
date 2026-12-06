//! The golden vectors through the crate, once per zone source.

mod common;
use overseer_proto::schedule::preview::Computed;
use overseer_schedule::golden::load;
use overseer_schedule::{PreviewRequest, preview};

const VECTORS: &str = include_str!("golden/schedule_vectors.json");

#[test]
fn every_vector_matches_with_every_zone_source() {
    let vectors = load(VECTORS);
    assert!(vectors.len() >= 25, "the vector file is not empty");
    let mut failures = Vec::new();
    for (source, zones) in common::sources() {
        for v in &vectors {
            let p = preview(
                zones.as_ref(),
                &PreviewRequest {
                    schedule: &v.schedule,
                    count: v.count,
                    from: Some(v.from_epoch()),
                    now: v.now_epoch(),
                    computed_by: Computed::Host,
                    extra_findings: &[],
                },
            );
            if let Err(e) = v.check(&p) {
                failures.push(format!("[{source}] {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
