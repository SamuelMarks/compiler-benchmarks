//! Pure-Rust FIPS 180-4 SHA-256 hashing and release checksum manifest parsing.
//!
//! Computes cryptographic SHA-256 digests without `unsafe` code, slice indexing, or external
//! crate dependencies, and parses `.sha256` and `SHA256SUMS.txt` files published by GitHub
//! Actions release workflows (`rook`, `coblang`, and `olang`).

use std::path::Path;

use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::types::{ReleaseAssetName, Sha256Digest};

/// Initial 256-bit SHA-256 hash state words (`H^(0)` from FIPS 180-4 §5.3.3).
const INITIAL_STATE: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// Sixty-four 32-bit SHA-256 round constants (`K_0..=K_63` from FIPS 180-4 §4.2.2).
const ROUND_CONSTANTS: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// Computes the FIPS 180-4 SHA-256 digest of `data`.
///
/// # Arguments
///
/// * `data` - Arbitrary input byte slice to hash.
///
/// # Returns
///
/// Returns the 64-character lowercase hexadecimal [`Sha256Digest`].
#[must_use]
pub fn compute_sha256(data: &[u8]) -> Sha256Digest {
    let mut state = INITIAL_STATE;
    let (full_blocks, remainder) = data.as_chunks::<64>();
    for block in full_blocks {
        compress_block(&mut state, block);
    }

    let bit_len = (data.len() as u64).wrapping_mul(8);

    let mut padded = Vec::with_capacity(128);
    padded.extend_from_slice(remainder);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        compress_block(&mut state, block);
    }

    let mut out_bytes = [0_u8; 32];
    for (dest_chunk, word) in out_bytes.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *dest_chunk = word.to_be_bytes();
    }
    Sha256Digest::from_bytes(out_bytes)
}

/// Compresses one 64-byte (`512`-bit) message block into `state` using a 16-word shift register.
///
/// # Arguments
///
/// * `state` - Mutable 8-word SHA-256 chaining state.
/// * `block` - 64-byte input block array.
fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut window = [0_u32; 16];
    for (slot, chunk) in window.iter_mut().zip(block.as_chunks::<4>().0) {
        *slot = u32::from_be_bytes(*chunk);
    }

    let [
        mut s_a,
        mut s_b,
        mut s_c,
        mut s_d,
        mut s_e,
        mut s_f,
        mut s_g,
        mut s_h,
    ] = *state;

    for &k_round in &ROUND_CONSTANTS {
        let [w0, w1, _, _, _, _, _, _, _, w9, _, _, _, _, w14, _] = window;

        let big_s1 = s_e.rotate_right(6) ^ s_e.rotate_right(11) ^ s_e.rotate_right(25);
        let ch = (s_e & s_f) ^ ((!s_e) & s_g);
        let temp1 = s_h
            .wrapping_add(big_s1)
            .wrapping_add(ch)
            .wrapping_add(k_round)
            .wrapping_add(w0);
        let big_s0 = s_a.rotate_right(2) ^ s_a.rotate_right(13) ^ s_a.rotate_right(22);
        let maj = (s_a & s_b) ^ (s_a & s_c) ^ (s_b & s_c);
        let temp2 = big_s0.wrapping_add(maj);

        s_h = s_g;
        s_g = s_f;
        s_f = s_e;
        s_e = s_d.wrapping_add(temp1);
        s_d = s_c;
        s_c = s_b;
        s_b = s_a;
        s_a = temp1.wrapping_add(temp2);

        let small_s0 = w1.rotate_right(7) ^ w1.rotate_right(18) ^ (w1 >> 3);
        let small_s1 = w14.rotate_right(17) ^ w14.rotate_right(19) ^ (w14 >> 10);
        let next_w = small_s1
            .wrapping_add(w9)
            .wrapping_add(small_s0)
            .wrapping_add(w0);
        window.rotate_left(1);
        let [.., tail] = &mut window;
        *tail = next_w;
    }

    let [st0, st1, st2, st3, st4, st5, st6, st7] = state;
    *st0 = st0.wrapping_add(s_a);
    *st1 = st1.wrapping_add(s_b);
    *st2 = st2.wrapping_add(s_c);
    *st3 = st3.wrapping_add(s_d);
    *st4 = st4.wrapping_add(s_e);
    *st5 = st5.wrapping_add(s_f);
    *st6 = st6.wrapping_add(s_g);
    *st7 = st7.wrapping_add(s_h);
}

/// Parses an expected [`Sha256Digest`] for `target_asset` from a `.sha256` or `SHA256SUMS.txt` file.
///
/// Supports GNU `sha256sum` (`<hex>  <file>` / `<hex> *<file>`), BSD `shasum -a 256`, and
/// single-token `<64-hex>` sidecar files.
///
/// # Arguments
///
/// * `manifest_text` - Raw UTF-8 text of `<asset>.sha256` or `SHA256SUMS.txt`.
/// * `target_asset` - Release archive filename whose digest is sought.
///
/// # Returns
///
/// Returns `Ok(Some(Sha256Digest))` if a matching entry (or bare single-token digest) is found,
/// or `Ok(None)` if `manifest_text` lists only other filenames.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if a matching entry contains an invalid SHA-256 hex token.
pub fn parse_sha256_manifest(
    manifest_text: &str,
    target_asset: &ReleaseAssetName,
) -> Result<Option<Sha256Digest>> {
    for raw_line in manifest_text.lines() {
        let mut parts = raw_line.split_whitespace();
        let Some(first_tok) = parts.next() else {
            continue;
        };
        if first_tok.starts_with('#') {
            continue;
        }
        if let Some(rest_tok) = parts.next() {
            let cleaned = rest_tok.trim_start_matches('*').trim_start_matches("./");
            let basename = cleaned
                .rsplit_once(['/', '\\'])
                .map_or(cleaned, |(_, base)| base);
            if basename == target_asset.as_str() {
                return Sha256Digest::try_new(first_tok).map(Some);
            }
        } else {
            return Sha256Digest::try_new(first_tok).map(Some);
        }
    }
    Ok(None)
}

/// Computes the SHA-256 digest of `archive_path` on `fs` and verifies equality with `expected`.
///
/// # Arguments
///
/// * `fs` - Filesystem implementation used to read `archive_path`.
/// * `archive_path` - Path to the downloaded archive file on disk.
/// * `asset_name` - Logical release asset filename reported on mismatch.
/// * `expected` - Expected [`Sha256Digest`] parsed from release checksum metadata.
///
/// # Returns
///
/// Returns `Ok(())` when the computed digest matches `expected`.
///
/// # Errors
///
/// Returns [`Error::Io`] if reading `archive_path` fails or [`Error::ChecksumMismatch`] on digest mismatch.
pub fn verify_file_sha256(
    fs: &dyn FileSystem,
    archive_path: &Path,
    asset_name: &ReleaseAssetName,
    expected: &Sha256Digest,
) -> Result<()> {
    let bytes = fs.read_bytes(archive_path)?;
    let actual = compute_sha256(&bytes);
    if &actual == expected {
        Ok(())
    } else {
        Err(Error::ChecksumMismatch {
            asset_name: asset_name.to_string(),
            expected_sha256: expected.to_string(),
            actual_sha256: actual.to_string(),
        })
    }
}
