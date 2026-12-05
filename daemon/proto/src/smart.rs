//! A disk's temperature in what it answers: Windows' temperature
//! descriptor, a disk's SMART data, and its IDENTIFY data's serial number.
//! The metrics daemon and the sensor service read them alike.

fn plausible(c: f32) -> Option<f32> {
    // (0 is how some say they don't know)
    (1.0..=125.0).contains(&c).then_some(c)
}

/// The temperature in a STORAGE_TEMPERATURE_DATA_DESCRIPTOR: the drive's own
/// (its first sensor), else its hottest.
pub fn from_descriptor(b: &[u8]) -> Option<f32> {
    let word = |at: usize| b.get(at..at + 2).map(|w| i16::from_le_bytes([w[0], w[1]]));
    let count = (word(12)? as u16).min(64) as usize;
    let sensors: Vec<(i16, f32)> =
        (0..count).filter_map(|n| Some((word(24 + 16 * n)?, plausible(f32::from(word(26 + 16 * n)?))?))).collect();
    sensors.iter().find(|s| s.0 == 0).map(|s| s.1).or_else(|| sensors.iter().map(|s| s.1).reduce(f32::max))
}

/// The temperature in a disk's 512 bytes of SMART data.
pub fn from_smart(b: &[u8]) -> Option<f32> {
    // (the last byte makes them add up to 0)
    if b.len() < 512 || b[..512].iter().fold(0u8, |a, &x| a.wrapping_add(x)) != 0 {
        return None;
    }
    let of = |id: u8| b[2..362].as_chunks::<12>().0.iter().find(|a| a[0] == id).and_then(|a| plausible(f32::from(a[5])));
    // temperature, else airflow temperature
    of(194).or_else(|| of(190))
}

/// The serial number in a disk's 512 bytes of IDENTIFY DEVICE data (words
/// 10 to 19, each word's bytes swapped), trimmed.
pub fn identify_serial(b: &[u8]) -> Option<String> {
    let raw = b.get(20..40)?;
    let bytes: Vec<u8> = raw.as_chunks::<2>().0.iter().flat_map(|w| [w[1], w[0]]).collect();
    let s = String::from_utf8_lossy(&bytes).trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string();
    (!s.is_empty()).then_some(s)
}

/// Serial numbers as different drivers give them, made comparable.
pub fn same_serial(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect::<String>();
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serials_are_read_and_compared() {
        let mut id = vec![0u8; 512];
        // "S3Z9NB0K" padded with spaces, as words with swapped bytes
        let text = b"S3Z9NB0K            ";
        for (n, w) in text.chunks(2).enumerate() {
            id[20 + 2 * n] = w[1];
            id[21 + 2 * n] = w[0];
        }
        assert_eq!(identify_serial(&id).as_deref(), Some("S3Z9NB0K"));
        assert_eq!(identify_serial(&[0u8; 512]), None);
        assert_eq!(identify_serial(&[0u8; 30]), None);
        assert!(same_serial("S3Z9NB0K", "  s3z9nb0k."));
        assert!(!same_serial("", "") && !same_serial("S3Z9", "S3Z9NB0K"));
    }
}
