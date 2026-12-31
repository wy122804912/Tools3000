//! Release-only helper. Never ship this executable or the DPAPI key.
use ed25519_dalek::{Signer, SigningKey};
use std::{env, fs, path::PathBuf};
use t3k_update::{
    CURRENT_APP_VERSION, compute_file_sha256_hex, format_release_manifest_signature, personal,
};
use zeroize::Zeroizing;

fn load_key() -> Result<SigningKey, Box<dyn std::error::Error>> {
    let path = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("missing LocalAppData")?)
        .join("Tools3000-ReleaseSigning/personal-v1.dpapi");
    let seed = Zeroizing::new(t3k_system::dpapi_unprotect(&fs::read(path)?, None)?);
    Ok(SigningKey::from_bytes(seed.as_slice().try_into()?))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().ok_or("expected public, sign or verify")?;
    if mode == "public" {
        println!("{}", hex::encode(load_key()?.verifying_key().to_bytes()));
        return Ok(());
    }
    let dir = PathBuf::from(args.next().ok_or("expected release directory")?);
    let tag = format!("v{CURRENT_APP_VERSION}");
    let name = personal::package_name(&tag);
    let hash = compute_file_sha256_hex(&dir.join(&name))?;
    let manifest = format!("{hash}  {name}\n");
    let sums = dir.join(personal::SUMS);
    let sig = dir.join(personal::SIGNATURE);
    if mode == "sign" {
        let key = load_key()?;
        let signature = format_release_manifest_signature(
            "personal-v1",
            &key.sign(manifest.as_bytes()).to_bytes(),
        );
        personal::verify_manifest(manifest.as_bytes(), &signature)?;
        if sig.exists() || (sums.exists() && fs::read(&sums)? != manifest.as_bytes()) {
            return Err("refusing to overwrite release metadata".into());
        }
        if !sums.exists() {
            fs::write(&sums, &manifest)?;
        }
        std::io::Write::write_all(&mut fs::File::create_new(&sig)?, signature.as_bytes())?;
    } else if mode != "verify" {
        return Err("unknown operation".into());
    }
    let bytes = fs::read(sums)?;
    personal::verify_manifest(&bytes, &fs::read_to_string(sig)?)?;
    if bytes != manifest.as_bytes() {
        return Err("package mismatch".into());
    }
    println!("Verified {name} {hash}");
    Ok(())
}
