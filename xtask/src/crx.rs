//! CRX3 developer proof, following Chromium's components/crx_file/crx3.proto.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rsa::{
    RsaPrivateKey,
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding},
    signature::{SignatureEncoding, Signer},
};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

pub struct SigningKey(RsaPrivateKey);

impl SigningKey {
    pub fn load(root: &Path) -> Result<Self> {
        let explicit = std::env::var_os("DOLORES_BROWSER_SIGNING_KEY");
        let path = explicit
            .as_ref()
            .map(Into::into)
            .unwrap_or_else(|| root.join(".local/build-keys/browser-mcp.pem"));
        if !path.exists() && explicit.is_none() {
            fs::create_dir_all(
                path.parent()
                    .context("Signing key needs a parent directory")?,
            )?;
            let key = RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048)?;
            let mut temporary = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            temporary.write_all(key.to_pkcs8_pem(LineEnding::LF)?.as_bytes())?;
            match temporary.persist_noclobber(&path) {
                Ok(_) => println!(
                    "Created browser signing key: {} (keep this key to retain the extension ID)",
                    path.display()
                ),
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        let pem = fs::read_to_string(&path)
            .with_context(|| format!("Read browser signing key {}", path.display()))?;
        let key = RsaPrivateKey::from_pkcs8_pem(&pem)
            .or_else(|_| RsaPrivateKey::from_pkcs1_pem(&pem))
            .context("Browser signing key must be an RSA PEM private key (PKCS#8 or PKCS#1)")?;
        key.validate()?;
        ensure!(
            rsa::traits::PublicKeyParts::n(&key).bits() >= 2048,
            "Browser signing key must be at least 2048 bits"
        );
        Ok(Self(key))
    }

    fn public_key(&self) -> Vec<u8> {
        self.0
            .to_public_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes()
            .to_vec()
    }

    pub fn manifest_key(&self) -> String {
        STANDARD.encode(self.public_key())
    }

    pub fn id(&self) -> String {
        Sha256::digest(self.public_key())[..16]
            .iter()
            .flat_map(|byte| {
                [
                    char::from(b'a' + (byte >> 4)),
                    char::from(b'a' + (byte & 15)),
                ]
            })
            .collect()
    }

    pub fn sign(&self, zip: &[u8]) -> Vec<u8> {
        let public_key = self.public_key();
        let mut signed_header = Vec::new();
        bytes_field(&mut signed_header, 1, &Sha256::digest(&public_key)[..16]);
        let mut input = b"CRX3 SignedData\0".to_vec();
        input.extend_from_slice(&(signed_header.len() as u32).to_le_bytes());
        input.extend_from_slice(&signed_header);
        input.extend_from_slice(zip);
        let signature = rsa::pkcs1v15::SigningKey::<Sha256>::new(self.0.clone()).sign(&input);
        let mut proof = Vec::new();
        bytes_field(&mut proof, 1, &public_key);
        bytes_field(&mut proof, 2, &signature.to_bytes());
        let mut header = Vec::new();
        bytes_field(&mut header, 2, &proof);
        bytes_field(&mut header, 10000, &signed_header);
        let mut output = b"Cr24".to_vec();
        output.extend_from_slice(&3u32.to_le_bytes());
        output.extend_from_slice(&(header.len() as u32).to_le_bytes());
        output.extend_from_slice(&header);
        output.extend_from_slice(zip);
        output
    }
}

fn varint(output: &mut Vec<u8>, mut value: usize) {
    while value > 127 {
        output.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    output.push(value as u8);
}

fn bytes_field(output: &mut Vec<u8>, number: usize, bytes: &[u8]) {
    varint(output, (number << 3) | 2);
    varint(output, bytes.len());
    output.extend_from_slice(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::signature::Verifier;

    #[test]
    fn crx3_proof_authenticates_archive_and_matches_manifest_identity() {
        let key = SigningKey(RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap());
        let archive = b"PK\x03\x04test zip payload";
        let crx = key.sign(archive);
        assert_eq!(crx, key.sign(archive), "RSA/ZIP packaging is reproducible");
        assert_eq!(&crx[..8], b"Cr24\x03\0\0\0");
        let size = u32::from_le_bytes(crx[8..12].try_into().unwrap()) as usize;
        assert_eq!(&crx[12 + size..], archive);
        // Independently decode the protobuf wire fields, including field 10000.
        fn fields(mut bytes: &[u8]) -> Vec<(usize, &[u8])> {
            fn read(bytes: &mut &[u8]) -> usize {
                let mut value = 0;
                let mut shift = 0;
                loop {
                    let byte = bytes[0];
                    *bytes = &bytes[1..];
                    value |= ((byte & 127) as usize) << shift;
                    if byte < 128 {
                        return value;
                    }
                    shift += 7;
                }
            }
            let mut result = Vec::new();
            while !bytes.is_empty() {
                let tag = read(&mut bytes);
                assert_eq!(tag & 7, 2);
                let len = read(&mut bytes);
                result.push((tag >> 3, &bytes[..len]));
                bytes = &bytes[len..];
            }
            result
        }
        let header = fields(&crx[12..12 + size]);
        assert_eq!(header[0].0, 2);
        assert_eq!(header[1].0, 10000);
        let proof = fields(header[0].1);
        assert_eq!(STANDARD.encode(proof[0].1), key.manifest_key());
        let id = fields(header[1].1)[0].1;
        assert_eq!(id, &Sha256::digest(proof[0].1)[..16]);
        assert_eq!(key.id().len(), 32);
        let mut input = b"CRX3 SignedData\0".to_vec();
        input.extend_from_slice(&(header[1].1.len() as u32).to_le_bytes());
        input.extend_from_slice(header[1].1);
        input.extend_from_slice(archive);
        let verifier = rsa::pkcs1v15::VerifyingKey::<Sha256>::new(key.0.to_public_key());
        let signature = rsa::pkcs1v15::Signature::try_from(proof[1].1).unwrap();
        verifier.verify(&input, &signature).unwrap();
        input.push(0);
        assert!(verifier.verify(&input, &signature).is_err());
    }
}
