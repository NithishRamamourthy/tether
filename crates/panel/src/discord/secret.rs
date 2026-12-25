//! The secret of the user's Discord application and the sign-in that Discord gave us, encrypted by
//! Windows for the current user. Nothing in here can be printed, and errors never quote it.

use super::web::Tokens;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

const FILE: &str = "discord.bin";

#[derive(Deserialize, Serialize)]
struct Kept {
    secret: String,
    /// With the application that they are for.
    tokens: Option<(String, Tokens)>,
}

/// Also discards the sign-in, which belongs to the old secret.
pub fn save_secret(folder: &Path, secret: &str) -> io::Result<()> {
    let secret = secret.trim();
    if secret.is_empty() || secret.len() > 200 || !secret.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "this is not a secret of a Discord application",
        ));
    }
    std::fs::create_dir_all(folder)?;
    let kept = Kept {
        secret: secret.into(),
        tokens: None,
    };
    write(folder, &kept)
}

pub fn has_secret(folder: &Path) -> bool {
    read(folder).is_some()
}

/// Removes the secret and the sign-in.
pub fn forget(folder: &Path) -> io::Result<()> {
    match std::fs::remove_file(folder.join(FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub(super) fn secret(folder: &Path) -> Option<String> {
    read(folder).map(|kept| kept.secret)
}

/// When the file was written, to notice a change without decrypting it each time.
pub(super) fn time(folder: &Path) -> Option<SystemTime> {
    let data = std::fs::metadata(folder.join(FILE)).ok()?;
    data.modified().ok()
}

pub(super) fn tokens(folder: &Path, client: &str) -> Option<Tokens> {
    let (owner, tokens) = read(folder)?.tokens?;
    (owner == client).then_some(tokens)
}

/// Does nothing if the user has changed or removed the secret in the meantime.
pub(super) fn save_tokens(
    folder: &Path,
    client: &str,
    secret: &str,
    tokens: Option<Tokens>,
) -> io::Result<()> {
    match read(folder) {
        Some(kept) if kept.secret == secret => write(
            folder,
            &Kept {
                secret: kept.secret,
                tokens: tokens.map(|tokens| (client.into(), tokens)),
            },
        ),
        _ => Ok(()),
    }
}

/// A damaged file, or one of another user, counts as none.
fn read(folder: &Path) -> Option<Kept> {
    let bytes = std::fs::read(folder.join(FILE)).ok()?;
    serde_json::from_slice(&unprotect(&bytes).ok()?).ok()
}

fn write(folder: &Path, kept: &Kept) -> io::Result<()> {
    let sealed = protect(&serde_json::to_vec(kept)?)?;
    let temporary: PathBuf = folder.join(format!("{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&temporary, sealed)?;
    std::fs::rename(temporary, folder.join(FILE))
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// Copies and frees a buffer that Windows allocated.
fn take(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    // SAFETY: on success DPAPI returns `cbData` readable bytes, allocated with LocalAlloc and now
    // ours to free, once.
    unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        bytes
    }
}

fn protect(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input describes a live slice that Windows only reads, and the output is a local.
    unsafe {
        CryptProtectData(
            &blob(bytes),
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    Ok(take(output))
}

fn unprotect(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    unsafe {
        CryptUnprotectData(
            &blob(bytes),
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    Ok(take(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_kept_encrypted_and_a_new_secret_discards_the_sign_in() {
        let folder = std::env::temp_dir().join(format!("tether-secret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(!has_secret(&folder));
        forget(&folder).unwrap();
        for wrong in ["", "  ", "two words", &"x".repeat(201)] {
            assert!(save_secret(&folder, wrong).is_err());
        }
        save_secret(&folder, " made-up-secret\n").unwrap();
        assert!(has_secret(&folder));
        assert_eq!(secret(&folder).unwrap(), "made-up-secret");
        let bytes = std::fs::read(folder.join(FILE)).unwrap();
        assert!(!bytes.windows(7).any(|part| part == b"made-up"));

        let new = || Some(Tokens::made_up("a", "r"));
        save_tokens(&folder, "1", "another-secret", new()).unwrap();
        assert!(tokens(&folder, "1").is_none());
        save_tokens(&folder, "1", "made-up-secret", new()).unwrap();
        assert!(tokens(&folder, "1").is_some());
        assert!(tokens(&folder, "2").is_none());
        save_secret(&folder, "made-up-secret").unwrap();
        assert!(tokens(&folder, "1").is_none());

        std::fs::write(folder.join(FILE), "damaged").unwrap();
        assert!(!has_secret(&folder));
        forget(&folder).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
