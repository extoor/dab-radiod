//! The character sets of labels and texts (ETSI TS 101 756, table 1 and §5.2).

/// The complete EBU Latin based repertoire where it is not ASCII: 0x00–0x1f, 0x24, 0x5c,
/// 0x5e, 0x60, 0x7b–0x7f, 0x80–0xff.
const LOW: [char; 32] = [
    '\0', 'Ę', 'Į', 'Ų', 'Ă', 'Ė', 'Ď', 'Ș', 'Ț', 'Ċ', '\n', '\u{b}', 'Ġ', 'Ĺ', 'Ż', 'Ń', //
    'ą', 'ę', 'į', 'ų', 'ă', 'ė', 'ď', 'ș', 'ț', 'ċ', 'Ň', 'Ě', 'ġ', 'ĺ', 'ż', '\u{ad}',
];
const HIGH: [char; 128] = [
    'á', 'à', 'é', 'è', 'í', 'ì', 'ó', 'ò', 'ú', 'ù', 'Ñ', 'Ç', 'Ş', 'ß', '¡', 'Ÿ', //
    'â', 'ä', 'ê', 'ë', 'î', 'ï', 'ô', 'ö', 'û', 'ü', 'ñ', 'ç', 'ş', 'ğ', 'ı', 'ÿ', //
    'Ķ', 'Ņ', '©', 'Ģ', 'Ğ', 'ě', 'ň', 'ő', 'Ő', '€', '£', '$', 'Ā', 'Ē', 'Ī', 'Ū', //
    'ķ', 'ņ', 'Ļ', 'ģ', 'ļ', 'İ', 'ń', 'ű', 'Ű', '¿', 'ľ', '°', 'ā', 'ē', 'ī', 'ū', //
    'Á', 'À', 'É', 'È', 'Í', 'Ì', 'Ó', 'Ò', 'Ú', 'Ù', 'Ř', 'Č', 'Š', 'Ž', 'Ð', 'Ŀ', //
    'Â', 'Ä', 'Ê', 'Ë', 'Î', 'Ï', 'Ô', 'Ö', 'Û', 'Ü', 'ř', 'č', 'š', 'ž', 'đ', 'ŀ', //
    'Ã', 'Å', 'Æ', 'Œ', 'ŷ', 'Ý', 'Õ', 'Ø', 'Þ', 'Ŋ', 'Ŕ', 'Ć', 'Ś', 'Ź', 'Ť', 'ð', //
    'ã', 'å', 'æ', 'œ', 'ŵ', 'ý', 'õ', 'ø', 'þ', 'ŋ', 'ŕ', 'ć', 'ś', 'ź', 'ť', 'ħ',
];

fn ebu_latin(b: u8) -> char {
    match b {
        0..=0x1f => LOW[b as usize],
        0x24 => 'ł',
        0x5c => 'Ů',
        0x5e => 'Ł',
        0x60 => 'Ą',
        0x7b => '«',
        0x7c => 'ů',
        0x7d => '»',
        0x7e => 'Ľ',
        0x7f => 'Ħ',
        0x80.. => HIGH[b as usize - 0x80],
        _ => b as char,
    }
}

/// The text of `raw` in the set the field names: 0 — EBU Latin, 6 — UCS-2 (big-endian),
/// 15 — UTF-8; one of a set not known is read as EBU Latin (the ASCII in it holds).
pub fn text(raw: &[u8], set: u8) -> String {
    match set {
        6 => char::decode_utf16(
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c)),
        )
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect(),
        15 => String::from_utf8_lossy(raw).into_owned(),
        _ => raw.iter().map(|&b| ebu_latin(b)).collect(),
    }
}
