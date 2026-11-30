use super::*;

#[test]
fn hex_is_lower_case_and_reads_back_at_its_length_only() {
    let key = [0xAB; 32];
    assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
    assert_eq!(hex_decode_array::<32>(&hex(&key)), Some(key));
    assert_eq!(
        hex_decode_array::<32>(&format!("  {}\n", hex(&key))),
        Some(key)
    );
    assert_eq!(hex_decode_array::<2>("ABcd"), Some([0xab, 0xcd]));
    assert_eq!(hex_decode_array::<32>(""), None);
    assert_eq!(hex_decode_array::<32>(&"zz".repeat(32)), None);
    assert_eq!(hex_decode_array::<32>(&"ab".repeat(31)), None);
    assert_eq!(hex_decode_array::<32>(&"é".repeat(32)), None);
}

#[test]
fn sha256_hex_matches_the_known_digest() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
