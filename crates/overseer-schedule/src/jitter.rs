//! The deterministic random delay of a slot. The preview never calls it (no salt exists before the store does); the
//! tick loop will, with the store's salt, so a restart never re-rolls a slot.

use sha2::{Digest, Sha256};

/// 16 random bytes made once per host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Salt(pub [u8; 16]);

/// `u64_be(SHA-256(salt[16] ‖ 0x00 ‖ id ‖ 0x00 ‖ slot_key)[..8]) mod (cap + 1)`. The id cannot contain a zero byte and
/// the slot key is ASCII, so the encoding is unambiguous.
pub fn jitter_delay(salt: &Salt, schedule_id: &str, slot_key: &str, cap_secs: u32) -> u32 {
    let mut h = Sha256::new();
    h.update(salt.0);
    h.update([0u8]);
    h.update(schedule_id.as_bytes());
    h.update([0u8]);
    h.update(slot_key.as_bytes());
    let digest = h.finalize();
    let mut eight = [0u8; 8];
    eight.copy_from_slice(&digest[..8]);
    (u64::from_be_bytes(eight) % (cap_secs as u64 + 1)) as u32
}
