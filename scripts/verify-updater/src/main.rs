use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use std::io::{BufRead, BufReader};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let key = PublicKey::from_base64(&args.next().ok_or("missing public key")?)?;
    let encoded = args.next().ok_or("missing signature")?;
    let signature = Signature::decode(std::str::from_utf8(&STANDARD.decode(encoded)?)?)?;
    let path = args.next().ok_or("missing installer")?;
    let filename = Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid installer filename")?;
    let signed_name = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("file:"));
    if signed_name != Some(filename) {
        return Err("update signature is for a different installer".into());
    }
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
