//! トランザクションログのハッシュ（Marvin32）。

/// 仕様書のバイト列 `82 EF 4D 88 7A 4E 55 C5` に対応するシード。
/// 先頭から読んだ値では実物のログのハッシュと一致しない。この向きで一致する。
const SEED_LO: u32 = 0x7A4E_55C5;
const SEED_HI: u32 = 0x82EF_4D88;

pub fn marvin32(data: &[u8]) -> u64 {
    let mut lo = SEED_LO;
    let mut hi = SEED_HI;
    let (words, rest) = data.as_chunks::<4>();
    for word in words {
        lo = lo.wrapping_add(u32::from_le_bytes(*word));
        mix(&mut lo, &mut hi);
    }
    // 端数の後ろに 0x80 を付け、残りを 0 で埋める。
    let mut last = [0; 4];
    last[..rest.len()].copy_from_slice(rest);
    last[rest.len()] = 0x80;
    lo = lo.wrapping_add(u32::from_le_bytes(last));
    mix(&mut lo, &mut hi);
    mix(&mut lo, &mut hi);
    u64::from(hi) << 32 | u64::from(lo)
}

fn mix(lo: &mut u32, hi: &mut u32) {
    *hi ^= *lo;
    *lo = lo.rotate_left(20).wrapping_add(*hi);
    *hi = hi.rotate_left(9) ^ *lo;
    *lo = lo.rotate_left(27).wrapping_add(*hi);
    *hi = hi.rotate_left(19);
}

#[cfg(test)]
mod tests {
    use super::marvin32;

    #[test]
    fn matches_the_values_confirmed_with_a_real_log() {
        assert_eq!(marvin32(&[]), 0xb39e_fca4_0396_6e08);
        assert_eq!(marvin32(&[0, 1, 2, 3, 4]), 0x8733_f5fc_9359_f08c);
        let bytes: Vec<u8> = (0..0x20).collect();
        assert_eq!(marvin32(&bytes), 0xc64f_eee4_25c2_e24c);
    }
}
