//! Two fixed RSA test keys. They are fixed (made once with `openssl genrsa`) because generating
//! a key takes seconds and the hub's runtime must never do CPU-heavy work (rule 4). They protect
//! nothing: the private halves are public, and only this mock uses them.
//!
//! `password` is the 1024-bit key the real Deco hands out for encrypting the owner password.
//! `signing` is the 512-bit key it hands out for the request signature.

/// A 1024-bit test key.
pub mod password {
    /// The n component, hex.
    pub const N: &str = "cf1b03db4a66d96ad7c527c767855b5a38a3cf4766c7af6a1d0ed908173fc310580499e52480f3a716f77a80dc6a280e2b7ec06febac51b13fe7585f8b45b748a3a367a8e87a822691a8d931d8d1122fe5c7d9ec86f413d48316d38fc03748dac4bef0cd28420fe444f81b3902247e43bc6270289ca61d0b3477e21fa0bb4cc3";
    /// The e component, hex.
    pub const E: &str = "010001";
    /// The d component, hex.
    pub const D: &str = "a2c268557e3335ca71a7cf8b361fe79b0fc82cadc0684dc2e6f3343cd7889493d3984a197a869cf543675a2ecb09e250c07dec5e08a873cb089d9725ff1ddadb21088f44e5c3c0ae3c53de2bc6272da6d5d62b906057b8e930e625332b131ddf383247754239dc0c7b7c390e9e4215469635f8c25c6d16e938da6813fbb65481";
    /// The p component, hex.
    pub const P: &str = "efc6828583cd0dd8e94e6c4f1e909d7dcc5a30346d9153d7f73012bccd8520db78f136b94c058724d897082dc143b63809eba30198e2a22469e115929625d105";
    /// The q component, hex.
    pub const Q: &str = "dd1e95626f0d7dea94b30bf16b2fbc708d13a16a6bbc7da7e1514a4802f7c73346f1e9ea752c3d52e8f4bc254d5c4542468fdb95c56aa1854a9c5c8117e4b127";
}

/// A 512-bit test key.
pub mod signing {
    /// The n component, hex.
    pub const N: &str = "c0f9e789dc57bc41c1764c99d3f6d9b09bc9829aa7e3195c003b2efc1d825b27b962c17b2b6761a4979ee343f7fecb122ce15e01b49c039c27cba1af007ba685";
    /// The e component, hex.
    pub const E: &str = "010001";
    /// The d component, hex.
    pub const D: &str = "57e37968784a1d1b7599035a2c07892dbe46108d8f5906fbb7bf3caee661b051a480624d701159a4c751d51d53feab621afb4ac146240899f1251535d6b8de21";
    /// The p component, hex.
    pub const P: &str = "eae76ded3c62b7de3e9e4bb8d0760f45b526cabb697a1f6bedc49508fb4f7357";
    /// The q component, hex.
    pub const Q: &str = "d24e881024af5c64d6a5a3d52e04a807f86728e21be1560971d1c00cc54dc783";
}

#[cfg(test)]
mod tests {
    use rsa::{BoxedUint, PrivateKey, traits::PublicKeyParts};

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    }

    fn check(n: &str, e: &str, d: &str, p: &str, q: &str, bytes: usize) {
        let h = |s: &str| BoxedUint::from_be_slice_vartime(&hex(s));
        let key = PrivateKey::from_components(h(n), h(e), h(d), vec![h(p), h(q)])
            .expect("components fit together");
        key.validate().expect("key validates");
        assert_eq!(key.size(), bytes);
    }

    #[test]
    fn password_key_validates() {
        use super::password::*;
        check(N, E, D, P, Q, 128);
    }

    #[test]
    fn signing_key_validates() {
        use super::signing::*;
        check(N, E, D, P, Q, 64);
    }
}
