use sha2::{Digest, Sha256};

pub fn random_seed() -> std::io::Result<u64> {
    getrandom::u64().map_err(|error| std::io::Error::other(error.to_string()))
}

pub fn digest(domain: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"rdd\0");
    hash.update((domain.len() as u64).to_le_bytes());
    hash.update(domain);
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

pub fn seed(domain: &[u8], parts: &[&[u8]]) -> u64 {
    u64::from_le_bytes(digest(domain, parts)[..8].try_into().unwrap())
}

pub fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
