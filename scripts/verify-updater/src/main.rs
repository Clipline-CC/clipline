use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use std::io::{BufRead, BufReader};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let key = PublicKey::from_base64(&args.next().ok_or("missing public key")?)?;
    let encoded = args.next().ok_or("missing signature")?;
    let signature = Signature::decode(std::str::from_utf8(&STANDARD.decode(encoded)?)?)?;
    let path = args.next().ok_or("missing installer")?;
    let mut file = BufReader::new(std::fs::File::open(path)?);
    let mut verifier = key.verify_stream(&signature)?;
    loop {
        let chunk = file.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        verifier.update(chunk);
        let len = chunk.len();
        file.consume(len);
    }
    verifier.finalize()?;
    Ok(())
}
