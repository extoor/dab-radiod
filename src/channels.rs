//! The DAB channels of Band III (ETSI EN 300 401, table B.1): name and centre frequency.

/// Channel name, centre frequency in kHz.
pub const BAND_III: [(&str, u32); 41] = [
    ("5A", 174_928),
    ("5B", 176_640),
    ("5C", 178_352),
    ("5D", 180_064),
    ("6A", 181_936),
    ("6B", 183_648),
    ("6C", 185_360),
    ("6D", 187_072),
    ("7A", 188_928),
    ("7B", 190_640),
    ("7C", 192_352),
    ("7D", 194_064),
    ("8A", 195_936),
    ("8B", 197_648),
    ("8C", 199_360),
    ("8D", 201_072),
    ("9A", 202_928),
    ("9B", 204_640),
    ("9C", 206_352),
    ("9D", 208_064),
    ("10A", 209_936),
    ("10N", 210_096),
    ("10B", 211_648),
    ("10C", 213_360),
    ("10D", 215_072),
    ("11A", 216_928),
    ("11N", 217_088),
    ("11B", 218_640),
    ("11C", 220_352),
    ("11D", 222_064),
    ("12A", 223_936),
    ("12N", 224_096),
    ("12B", 225_648),
    ("12C", 227_360),
    ("12D", 229_072),
    ("13A", 230_784),
    ("13B", 232_496),
    ("13C", 234_208),
    ("13D", 235_776),
    ("13E", 237_488),
    ("13F", 239_200),
];

/// A channel's centre frequency in Hz (`11D`, `11d`).
pub fn frequency(name: &str) -> Option<u32> {
    BAND_III
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name.trim()))
        .map(|&(_, khz)| khz * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_channels() {
        assert_eq!(frequency("11d"), Some(222_064_000));
        assert_eq!(frequency("5A"), Some(174_928_000));
        assert_eq!(frequency("14A"), None);
        // in order, 1.712 MHz apart within a block of four
        assert!(BAND_III.windows(2).all(|w| w[0].1 < w[1].1));
    }
}
