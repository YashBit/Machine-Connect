//! Signs a message with the fixed test key and prints three lines: the public key,
//! the message, the signature (all hex except the message). Used by CI to have
//! Python's `cryptography` verify a Rust signature (scenario SIG-02).
//!
//!     cargo run -q -p lg-core --features signer --example sign_v3 -- "<message>"

use lg_core::canton_v3::AgentSigningKey;

fn main() {
    let message = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "c8/signed-batch/v3|example".to_owned());
    let key = match AgentSigningKey::from_bytes(&[7u8; 32]) {
        Ok(key) => key,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("{}", key.public_key().to_der_hex());
    println!("{message}");
    println!("{}", key.sign(message.as_bytes()).to_der_hex());
}
