use jni::{
    objects::{JClass, JString},
    JNIEnv,
};
use totp_rs::Totp;

#[no_mangle]
pub extern "system" fn Java_art_rune_vault_Codes_token(
    mut env: JNIEnv,
    _: JClass,
    uri: JString,
    ts: i64,
) -> jni::sys::jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let text: String = env.get_string(&uri).ok()?.into();
        if text.len() > 4096 || ts < 0 {
            return None;
        }
        let t = Totp::from_url(text).ok()?;
        if t.step() < 1 || t.step() > 86400 || !(6..=8).contains(&t.digits()) {
            return None;
        }
        env.new_string(t.generate(ts as u64).to_string())
            .ok()
            .map(|s| s.into_raw())
    }));
    result.ok().flatten().unwrap_or(std::ptr::null_mut())
}
#[cfg(test)]
mod tests {
    use super::*;
    // Public RFC 6238 Appendix B test data only.
    const CASES: [(u64, [&str; 3]); 6] = [
        (59, ["94287082", "46119246", "90693936"]),
        (1111111109, ["07081804", "68084774", "25091201"]),
        (1111111111, ["14050471", "67062674", "99943326"]),
        (1234567890, ["89005924", "91819424", "93441116"]),
        (2000000000, ["69279037", "90698825", "38618901"]),
        (20000000000, ["65353130", "77737706", "47863826"]),
    ];

    fn vectors() -> i32 {
        let mut passed = 0;
        for (i, (algorithm, length)) in [("SHA1", 20), ("SHA256", 32), ("SHA512", 64)]
            .into_iter()
            .enumerate()
        {
            let data = "1234567890".repeat(7);
            let key = &data.as_bytes()[..length];
            let secret = base32::encode(base32::Alphabet::Rfc4648 { padding: false }, key);
            let uri = format!(
                "otpauth://totp/Rune:lab?secret={secret}&algorithm={algorithm}&digits=8&period=30"
            );
            if let Ok(t) = Totp::from_url(uri) {
                for (time, expected) in CASES {
                    if t.generate(time).to_string() == expected[i] {
                        passed += 1;
                    }
                }
            }
        }
        passed
    }
    #[test]
    fn rfc() {
        assert_eq!(vectors(), 18);
    }
}
