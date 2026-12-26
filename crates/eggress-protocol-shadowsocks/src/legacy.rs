//! Feature-gated pproxy 2.7.9 legacy Shadowsocks stream ciphers.
//!
//! This module is intentionally separate from the native AEAD implementation.
//! Every method here is unauthenticated and must only be enabled for a
//! compatibility deployment. The implementation uses RustCrypto primitives
//! and small, safe state machines for the pproxy-specific stream modes.

use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use hmac::{Hmac, Mac};
use rand::RngCore;
use sha1::Sha1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use zeroize::Zeroizing;

use crate::address::{decode_address, encode_address};
use crate::error::ShadowsocksError;
use eggress_core::{BoxStream, TargetAddr};

type HmacSha1 = Hmac<Sha1>;

const OTA_TAG: u8 = 0x10;
const OTA_MAC_LEN: usize = 10;
const MAX_OTA_CHUNK: usize = u16::MAX as usize;
const MAX_PENDING_WRITE: usize = MAX_OTA_CHUNK + 2 + OTA_MAC_LEN;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockMode {
    Cfb(usize),
    Ctr,
    Ofb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Algorithm {
    Table,
    Rc4,
    Rc4Md5,
    Aes { bits: u16, mode: BlockMode },
    Blowfish { mode: BlockMode },
    Des { mode: BlockMode },
    Cast5 { mode: BlockMode },
    Idea { mode: BlockMode },
    Rc2 { mode: BlockMode },
    Seed { mode: BlockMode },
    Camellia { bits: u16 },
    ChaCha20,
    ChaCha20Ietf,
    XChaCha20,
    Salsa20,
    XSalsa20,
}

/// A supported pproxy legacy method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyMethod {
    name: &'static str,
    algorithm: Algorithm,
    key_len: usize,
    iv_len: usize,
    ota: bool,
}

impl LegacyMethod {
    /// Parse a pproxy 2.7.9 method, including the `!` OTA suffix and `-py`
    /// aliases from `cipherpy.py`.
    pub fn parse(input: &str) -> Result<Self, ShadowsocksError> {
        let lower = input.to_ascii_lowercase();
        let (without_ota, ota) = lower
            .strip_suffix('!')
            .map_or((lower.as_str(), false), |name| (name, true));
        let base = without_ota.strip_suffix("-py").unwrap_or(without_ota);
        let (base, ota) = if let Some(name) = base.strip_suffix('!') {
            (name, true)
        } else {
            (base, ota)
        };
        let method = match base {
            "table" => Self::new("table", Algorithm::Table, 0, 0, ota),
            "rc4" => Self::new("rc4", Algorithm::Rc4, 16, 0, ota),
            "rc4-md5" => Self::new("rc4-md5", Algorithm::Rc4Md5, 16, 16, ota),
            "aes-128-cfb" => Self::aes("aes-128-cfb", 128, 16, ota, BlockMode::Cfb(128)),
            "aes-192-cfb" => Self::aes("aes-192-cfb", 192, 16, ota, BlockMode::Cfb(128)),
            "aes-256-cfb" => Self::aes("aes-256-cfb", 256, 16, ota, BlockMode::Cfb(128)),
            "aes-128-cfb1" => Self::aes("aes-128-cfb1", 128, 16, ota, BlockMode::Cfb(1)),
            "aes-192-cfb1" => Self::aes("aes-192-cfb1", 192, 16, ota, BlockMode::Cfb(1)),
            "aes-256-cfb1" => Self::aes("aes-256-cfb1", 256, 16, ota, BlockMode::Cfb(1)),
            "aes-128-cfb8" => Self::aes("aes-128-cfb8", 128, 16, ota, BlockMode::Cfb(8)),
            "aes-192-cfb8" => Self::aes("aes-192-cfb8", 192, 16, ota, BlockMode::Cfb(8)),
            "aes-256-cfb8" => Self::aes("aes-256-cfb8", 256, 16, ota, BlockMode::Cfb(8)),
            "aes-128-ctr" => Self::aes("aes-128-ctr", 128, 16, ota, BlockMode::Ctr),
            "aes-192-ctr" => Self::aes("aes-192-ctr", 192, 16, ota, BlockMode::Ctr),
            "aes-256-ctr" => Self::aes("aes-256-ctr", 256, 16, ota, BlockMode::Ctr),
            "aes-128-ofb" => Self::aes("aes-128-ofb", 128, 16, ota, BlockMode::Ofb),
            "aes-192-ofb" => Self::aes("aes-192-ofb", 192, 16, ota, BlockMode::Ofb),
            "aes-256-ofb" => Self::aes("aes-256-ofb", 256, 16, ota, BlockMode::Ofb),
            "bf-cfb" => Self::new(
                "bf-cfb",
                Algorithm::Blowfish {
                    mode: BlockMode::Cfb(64),
                },
                16,
                8,
                ota,
            ),
            "des-cfb" => Self::new(
                "des-cfb",
                Algorithm::Des {
                    mode: BlockMode::Cfb(64),
                },
                8,
                8,
                ota,
            ),
            "cast5-cfb" => Self::new(
                "cast5-cfb",
                Algorithm::Cast5 {
                    mode: BlockMode::Cfb(64),
                },
                16,
                8,
                ota,
            ),
            "idea-cfb" => Self::new(
                "idea-cfb",
                Algorithm::Idea {
                    mode: BlockMode::Cfb(64),
                },
                16,
                8,
                ota,
            ),
            "rc2-cfb" => Self::new(
                "rc2-cfb",
                Algorithm::Rc2 {
                    mode: BlockMode::Cfb(64),
                },
                16,
                8,
                ota,
            ),
            "seed-cfb" => Self::new(
                "seed-cfb",
                Algorithm::Seed {
                    mode: BlockMode::Cfb(128),
                },
                16,
                16,
                ota,
            ),
            "camellia-128-cfb" => Self::new(
                "camellia-128-cfb",
                Algorithm::Camellia { bits: 128 },
                16,
                16,
                ota,
            ),
            "camellia-192-cfb" => Self::new(
                "camellia-192-cfb",
                Algorithm::Camellia { bits: 192 },
                24,
                16,
                ota,
            ),
            "camellia-256-cfb" => Self::new(
                "camellia-256-cfb",
                Algorithm::Camellia { bits: 256 },
                32,
                16,
                ota,
            ),
            "chacha20" => Self::new("chacha20", Algorithm::ChaCha20, 32, 8, ota),
            "chacha20-ietf" => Self::new("chacha20-ietf", Algorithm::ChaCha20Ietf, 32, 12, ota),
            "xchacha20" => Self::new("xchacha20", Algorithm::XChaCha20, 32, 24, ota),
            "salsa20" => Self::new("salsa20", Algorithm::Salsa20, 32, 8, ota),
            "xsalsa20" => Self::new("xsalsa20", Algorithm::XSalsa20, 32, 24, ota),
            _ => return Err(ShadowsocksError::UnsupportedMethod(input.to_string())),
        };
        Ok(method)
    }

    const fn new(
        name: &'static str,
        algorithm: Algorithm,
        key_len: usize,
        iv_len: usize,
        ota: bool,
    ) -> Self {
        Self {
            name,
            algorithm,
            key_len,
            iv_len,
            ota,
        }
    }

    const fn aes(name: &'static str, bits: u16, iv_len: usize, ota: bool, mode: BlockMode) -> Self {
        Self::new(
            name,
            Algorithm::Aes { bits, mode },
            bits as usize / 8,
            iv_len,
            ota,
        )
    }

    pub fn name(self) -> &'static str {
        self.name
    }

    pub fn key_len(self) -> usize {
        self.key_len
    }

    pub fn iv_len(self) -> usize {
        self.iv_len
    }

    pub fn ota(self) -> bool {
        self.ota
    }
}

impl std::fmt::Display for LegacyMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

enum BlockCipher {
    Aes128(aes::Aes128),
    Aes192(aes::Aes192),
    Aes256(aes::Aes256),
    Blowfish(Box<blowfish::Blowfish>),
    Des(des::Des),
    Camellia128(camellia::Camellia128),
    Camellia192(camellia::Camellia192),
    Camellia256(camellia::Camellia256),
    Cast5(cast5::Cast5),
    Idea(idea::Idea),
    Rc2(rc2::Rc2),
    Seed(SeedCipher),
}

impl BlockCipher {
    fn new(method: LegacyMethod, key: &[u8]) -> Result<Self, ShadowsocksError> {
        let invalid = || ShadowsocksError::InvalidKeyLength;
        match method.algorithm {
            Algorithm::Aes { bits: 128, .. } => {
                use aes::cipher::KeyInit as _;
                aes::Aes128::new_from_slice(key)
                    .map(Self::Aes128)
                    .map_err(|_| invalid())
            }
            Algorithm::Aes { bits: 192, .. } => {
                use aes::cipher::KeyInit as _;
                aes::Aes192::new_from_slice(key)
                    .map(Self::Aes192)
                    .map_err(|_| invalid())
            }
            Algorithm::Aes { bits: 256, .. } => {
                use aes::cipher::KeyInit as _;
                aes::Aes256::new_from_slice(key)
                    .map(Self::Aes256)
                    .map_err(|_| invalid())
            }
            Algorithm::Blowfish { .. } => {
                use blowfish::cipher::KeyInit as _;
                blowfish::Blowfish::new_from_slice(key)
                    .map(|cipher| Self::Blowfish(Box::new(cipher)))
                    .map_err(|_| invalid())
            }
            Algorithm::Des { .. } => {
                use des::cipher::KeyInit as _;
                des::Des::new_from_slice(key)
                    .map(Self::Des)
                    .map_err(|_| invalid())
            }
            Algorithm::Camellia { bits: 128 } => {
                use camellia::cipher::KeyInit as _;
                camellia::Camellia128::new_from_slice(key)
                    .map(Self::Camellia128)
                    .map_err(|_| invalid())
            }
            Algorithm::Camellia { bits: 192 } => {
                use camellia::cipher::KeyInit as _;
                camellia::Camellia192::new_from_slice(key)
                    .map(Self::Camellia192)
                    .map_err(|_| invalid())
            }
            Algorithm::Camellia { bits: 256 } => {
                use camellia::cipher::KeyInit as _;
                camellia::Camellia256::new_from_slice(key)
                    .map(Self::Camellia256)
                    .map_err(|_| invalid())
            }
            Algorithm::Cast5 { .. } => {
                use cast5::cipher::KeyInit as _;
                cast5::Cast5::new_from_slice(key)
                    .map(Self::Cast5)
                    .map_err(|_| invalid())
            }
            Algorithm::Idea { .. } => {
                use idea::cipher::KeyInit as _;
                idea::Idea::new_from_slice(key)
                    .map(Self::Idea)
                    .map_err(|_| invalid())
            }
            Algorithm::Rc2 { .. } => {
                use rc2::cipher::KeyInit as _;
                rc2::Rc2::new_from_slice(key)
                    .map(Self::Rc2)
                    .map_err(|_| invalid())
            }
            Algorithm::Seed { .. } => SeedCipher::new(key).map(Self::Seed),
            _ => Err(ShadowsocksError::Other("not a block cipher".into())),
        }
    }

    fn block_len(&self) -> usize {
        match self {
            Self::Aes128(_)
            | Self::Aes192(_)
            | Self::Aes256(_)
            | Self::Camellia128(_)
            | Self::Camellia192(_)
            | Self::Camellia256(_)
            | Self::Seed(_) => 16,
            Self::Blowfish(_) | Self::Des(_) | Self::Cast5(_) | Self::Idea(_) | Self::Rc2(_) => 8,
        }
    }

    fn encrypt_block(&self, input: &[u8], output: &mut [u8]) {
        match self {
            Self::Aes128(cipher) => encrypt_block_04(cipher, input, output),
            Self::Aes192(cipher) => encrypt_block_04(cipher, input, output),
            Self::Aes256(cipher) => encrypt_block_04(cipher, input, output),
            Self::Des(cipher) => encrypt_block_04(cipher, input, output),
            Self::Camellia128(cipher) => encrypt_block_04(cipher, input, output),
            Self::Camellia192(cipher) => encrypt_block_04(cipher, input, output),
            Self::Camellia256(cipher) => encrypt_block_04(cipher, input, output),
            Self::Blowfish(cipher) => encrypt_block_05(cipher.as_ref(), input, output),
            Self::Cast5(cipher) => encrypt_block_cipher05(cipher, input, output),
            Self::Idea(cipher) => encrypt_block_cipher05(cipher, input, output),
            Self::Rc2(cipher) => encrypt_block_cipher05(cipher, input, output),
            Self::Seed(cipher) => cipher.encrypt_block(input, output),
        }
    }
}

// SEED is ported from pproxy 2.7.9's pure-Python cipherpy.py (class SEED),
// Copyright (c) 2015 qwj, MIT license.
const SEED_S0: [u8; 256] = [
    0xa9, 0x85, 0xd6, 0xd3, 0x54, 0x1d, 0xac, 0x25, 0x5d, 0x43, 0x18, 0x1e, 0x51, 0xfc, 0xca, 0x63,
    0x28, 0x44, 0x20, 0x9d, 0xe0, 0xe2, 0xc8, 0x17, 0xa5, 0x8f, 0x03, 0x7b, 0xbb, 0x13, 0xd2, 0xee,
    0x70, 0x8c, 0x3f, 0xa8, 0x32, 0xdd, 0xf6, 0x74, 0xec, 0x95, 0x0b, 0x57, 0x5c, 0x5b, 0xbd, 0x01,
    0x24, 0x1c, 0x73, 0x98, 0x10, 0xcc, 0xf2, 0xd9, 0x2c, 0xe7, 0x72, 0x83, 0x9b, 0xd1, 0x86, 0xc9,
    0x60, 0x50, 0xa3, 0xeb, 0x0d, 0xb6, 0x9e, 0x4f, 0xb7, 0x5a, 0xc6, 0x78, 0xa6, 0x12, 0xaf, 0xd5,
    0x61, 0xc3, 0xb4, 0x41, 0x52, 0x7d, 0x8d, 0x08, 0x1f, 0x99, 0x00, 0x19, 0x04, 0x53, 0xf7, 0xe1,
    0xfd, 0x76, 0x2f, 0x27, 0xb0, 0x8b, 0x0e, 0xab, 0xa2, 0x6e, 0x93, 0x4d, 0x69, 0x7c, 0x09, 0x0a,
    0xbf, 0xef, 0xf3, 0xc5, 0x87, 0x14, 0xfe, 0x64, 0xde, 0x2e, 0x4b, 0x1a, 0x06, 0x21, 0x6b, 0x66,
    0x02, 0xf5, 0x92, 0x8a, 0x0c, 0xb3, 0x7e, 0xd0, 0x7a, 0x47, 0x96, 0xe5, 0x26, 0x80, 0xad, 0xdf,
    0xa1, 0x30, 0x37, 0xae, 0x36, 0x15, 0x22, 0x38, 0xf4, 0xa7, 0x45, 0x4c, 0x81, 0xe9, 0x84, 0x97,
    0x35, 0xcb, 0xce, 0x3c, 0x71, 0x11, 0xc7, 0x89, 0x75, 0xfb, 0xda, 0xf8, 0x94, 0x59, 0x82, 0xc4,
    0xff, 0x49, 0x39, 0x67, 0xc0, 0xcf, 0xd7, 0xb8, 0x0f, 0x8e, 0x42, 0x23, 0x91, 0x6c, 0xdb, 0xa4,
    0x34, 0xf1, 0x48, 0xc2, 0x6f, 0x3d, 0x2d, 0x40, 0xbe, 0x3e, 0xbc, 0xc1, 0xaa, 0xba, 0x4e, 0x55,
    0x3b, 0xdc, 0x68, 0x7f, 0x9c, 0xd8, 0x4a, 0x56, 0x77, 0xa0, 0xed, 0x46, 0xb5, 0x2b, 0x65, 0xfa,
    0xe3, 0xb9, 0xb1, 0x9f, 0x5e, 0xf9, 0xe6, 0xb2, 0x31, 0xea, 0x6d, 0x5f, 0xe4, 0xf0, 0xcd, 0x88,
    0x16, 0x3a, 0x58, 0xd4, 0x62, 0x29, 0x07, 0x33, 0xe8, 0x1b, 0x05, 0x79, 0x90, 0x6a, 0x2a, 0x9a,
];

const SEED_S1: [u8; 256] = [
    0x38, 0xe8, 0x2d, 0xa6, 0xcf, 0xde, 0xb3, 0xb8, 0xaf, 0x60, 0x55, 0xc7, 0x44, 0x6f, 0x6b, 0x5b,
    0xc3, 0x62, 0x33, 0xb5, 0x29, 0xa0, 0xe2, 0xa7, 0xd3, 0x91, 0x11, 0x06, 0x1c, 0xbc, 0x36, 0x4b,
    0xef, 0x88, 0x6c, 0xa8, 0x17, 0xc4, 0x16, 0xf4, 0xc2, 0x45, 0xe1, 0xd6, 0x3f, 0x3d, 0x8e, 0x98,
    0x28, 0x4e, 0xf6, 0x3e, 0xa5, 0xf9, 0x0d, 0xdf, 0xd8, 0x2b, 0x66, 0x7a, 0x27, 0x2f, 0xf1, 0x72,
    0x42, 0xd4, 0x41, 0xc0, 0x73, 0x67, 0xac, 0x8b, 0xf7, 0xad, 0x80, 0x1f, 0xca, 0x2c, 0xaa, 0x34,
    0xd2, 0x0b, 0xee, 0xe9, 0x5d, 0x94, 0x18, 0xf8, 0x57, 0xae, 0x08, 0xc5, 0x13, 0xcd, 0x86, 0xb9,
    0xff, 0x7d, 0xc1, 0x31, 0xf5, 0x8a, 0x6a, 0xb1, 0xd1, 0x20, 0xd7, 0x02, 0x22, 0x04, 0x68, 0x71,
    0x07, 0xdb, 0x9d, 0x99, 0x61, 0xbe, 0xe6, 0x59, 0xdd, 0x51, 0x90, 0xdc, 0x9a, 0xa3, 0xab, 0xd0,
    0x81, 0x0f, 0x47, 0x1a, 0xe3, 0xec, 0x8d, 0xbf, 0x96, 0x7b, 0x5c, 0xa2, 0xa1, 0x63, 0x23, 0x4d,
    0xc8, 0x9e, 0x9c, 0x3a, 0x0c, 0x2e, 0xba, 0x6e, 0x9f, 0x5a, 0xf2, 0x92, 0xf3, 0x49, 0x78, 0xcc,
    0x15, 0xfb, 0x70, 0x75, 0x7f, 0x35, 0x10, 0x03, 0x64, 0x6d, 0xc6, 0x74, 0xd5, 0xb4, 0xea, 0x09,
    0x76, 0x19, 0xfe, 0x40, 0x12, 0xe0, 0xbd, 0x05, 0xfa, 0x01, 0xf0, 0x2a, 0x5e, 0xa9, 0x56, 0x43,
    0x85, 0x14, 0x89, 0x9b, 0xb0, 0xe5, 0x48, 0x79, 0x97, 0xfc, 0x1e, 0x82, 0x21, 0x8c, 0x1b, 0x5f,
    0x77, 0x54, 0xb2, 0x1d, 0x25, 0x4f, 0x00, 0x46, 0xed, 0x58, 0x52, 0xeb, 0x7e, 0xda, 0xc9, 0xfd,
    0x30, 0x95, 0x65, 0x3c, 0xb6, 0xe4, 0xbb, 0x7c, 0x0e, 0x50, 0x39, 0x26, 0x32, 0x84, 0x69, 0x93,
    0x37, 0xe7, 0x24, 0xa4, 0xcb, 0x53, 0x0a, 0x87, 0xd9, 0x4c, 0x83, 0x8f, 0xce, 0x3b, 0x4a, 0xb7,
];

const SEED_KC: [u32; 16] = [
    0x9e3779b9, 0x3c6ef373, 0x78dde6e6, 0xf1bbcdcc, 0xe3779b99, 0xc6ef3733, 0x8dde6e67, 0x1bbcdccf,
    0x3779b99e, 0x6ef3733c, 0xdde6e678, 0xbbcdccf1, 0x779b99e3, 0xef3733c6, 0xde6e678d, 0xbcdccf1b,
];

struct SeedCipher {
    round_keys: [(u32, u32); 16],
}

impl SeedCipher {
    fn new(key: &[u8]) -> Result<Self, ShadowsocksError> {
        let key: [u8; 16] = key
            .try_into()
            .map_err(|_| ShadowsocksError::InvalidKeyLength)?;
        let mut key0 = u64::from_be_bytes(
            key[..8]
                .try_into()
                .map_err(|_| ShadowsocksError::InvalidKeyLength)?,
        );
        let mut key1 = u64::from_be_bytes(
            key[8..]
                .try_into()
                .map_err(|_| ShadowsocksError::InvalidKeyLength)?,
        );
        let mut round_keys = [(0u32, 0u32); 16];
        for (index, constant) in SEED_KC.iter().copied().enumerate() {
            round_keys[index] = (
                seed_g(
                    ((key0 >> 32) as u32)
                        .wrapping_add((key1 >> 32) as u32)
                        .wrapping_sub(constant),
                ),
                seed_g(
                    (key0 as u32)
                        .wrapping_sub(key1 as u32)
                        .wrapping_add(constant),
                ),
            );
            if index & 1 == 0 {
                key0 = key0.rotate_right(8);
            } else {
                key1 = key1.rotate_left(8);
            }
        }
        Ok(Self { round_keys })
    }

    fn encrypt_block(&self, input: &[u8], output: &mut [u8]) {
        if input.len() != 16 || output.len() != 16 {
            debug_assert!(
                false,
                "SEED block length mismatch: input {input_len}, output {output_len}",
                input_len = input.len(),
                output_len = output.len()
            );
            output.fill(0);
            return;
        }
        let mut words = [0u32; 4];
        for (word, chunk) in words.iter_mut().zip(input.chunks_exact(4)) {
            *word = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        let [mut s0, mut s1, mut s2, mut s3] = words;
        for &(k0, k1) in &self.round_keys {
            let mut t0 = seed_g(s2 ^ k0 ^ s3 ^ k1);
            let t1 = seed_g(t0.wrapping_add(s2 ^ k0));
            t0 = seed_g(t1.wrapping_add(t0));
            let next = [s2, s3, s0 ^ t0.wrapping_add(t1), s1 ^ t0];
            [s0, s1, s2, s3] = next;
        }
        for (chunk, word) in output.chunks_exact_mut(4).zip([s2, s3, s0, s1]) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
    }
}

fn seed_g(value: u32) -> u32 {
    const MASK: [u8; 4] = [0xfc, 0xf3, 0xcf, 0x3f];
    let bytes = value.to_le_bytes();
    let mut output = 0u32;
    for index in 0..4 {
        let value = (SEED_S0[bytes[0] as usize] & MASK[index])
            ^ (SEED_S1[bytes[1] as usize] & MASK[(index + 1) & 3])
            ^ (SEED_S0[bytes[2] as usize] & MASK[(index + 2) & 3])
            ^ (SEED_S1[bytes[3] as usize] & MASK[(index + 3) & 3]);
        output |= u32::from(value) << (index * 8);
    }
    output
}

fn encrypt_block_04<C>(cipher: &C, input: &[u8], output: &mut [u8])
where
    C: aes::cipher::BlockEncrypt + aes::cipher::BlockSizeUser,
{
    // Defensive: caller must ensure block-length slices, but avoid panicking
    // on malformed input in release builds; zero output on length mismatch.
    if input.len() != output.len() {
        debug_assert!(
            false,
            "block length mismatch: input {} vs output {}",
            input.len(),
            output.len()
        );
        output.fill(0);
        return;
    }
    let mut block = aes::cipher::Block::<C>::clone_from_slice(input);
    cipher.encrypt_block(&mut block);
    output.copy_from_slice(&block);
}

fn encrypt_block_05<C>(cipher: &C, input: &[u8], output: &mut [u8])
where
    C: blowfish::cipher::BlockCipherEncrypt + blowfish::cipher::BlockSizeUser,
{
    // Defensive: avoid `expect` panic on invalid block length; zero output
    // in release and assert in debug for caller bugs.
    let Ok(mut block) = blowfish::cipher::Block::<C>::try_from(input) else {
        debug_assert!(
            false,
            "Blowfish block length mismatch: expected 8, got {}",
            input.len()
        );
        output.fill(0);
        return;
    };
    if output.len() != block.len() {
        debug_assert!(
            false,
            "Blowfish output length mismatch: expected {}, got {}",
            block.len(),
            output.len()
        );
        output.fill(0);
        return;
    }
    cipher.encrypt_block(&mut block);
    output.copy_from_slice(&block);
}

fn encrypt_block_cipher05<C>(cipher: &C, input: &[u8], output: &mut [u8])
where
    C: cast5::cipher::BlockCipherEncrypt + cast5::cipher::BlockSizeUser,
{
    let Ok(mut block) = cast5::cipher::Block::<C>::try_from(input) else {
        debug_assert!(
            false,
            "cipher 0.5 block length mismatch: input {input_len}",
            input_len = input.len()
        );
        output.fill(0);
        return;
    };
    if output.len() != block.len() {
        debug_assert!(
            false,
            "cipher 0.5 output length mismatch: expected {expected}, got {actual}",
            expected = block.len(),
            actual = output.len()
        );
        output.fill(0);
        return;
    }
    cipher.encrypt_block(&mut block);
    output.copy_from_slice(&block);
}

// The table cipher intentionally keeps its two 256-byte lookup tables inline.
#[allow(clippy::large_enum_variant)]
enum CipherState {
    Table {
        encrypt: [u8; 256],
        decrypt: [u8; 256],
    },
    Rc4 {
        s: [u8; 256],
        i: u8,
        j: u8,
    },
    Block {
        cipher: Box<BlockCipher>,
        mode: BlockMode,
        feedback: Vec<u8>,
        keystream: Vec<u8>,
        keystream_pos: usize,
        segment_buffer: Vec<u8>,
    },
    ChaCha20(chacha20::ChaCha20Legacy),
    ChaCha20Ietf(chacha20::ChaCha20),
    XChaCha20(chacha20::XChaCha20),
    Salsa20(salsa20::Salsa20),
    XSalsa20(salsa20::XSalsa20),
}

impl CipherState {
    fn new(method: LegacyMethod, key: &[u8], iv: &[u8]) -> Result<Self, ShadowsocksError> {
        use md5::Digest as _;

        if iv.len() != method.iv_len()
            || (!matches!(method.algorithm, Algorithm::Table) && key.len() != method.key_len())
        {
            return Err(ShadowsocksError::InvalidKeyLength);
        }
        match method.algorithm {
            Algorithm::Table => {
                let mut encrypt = [0u8; 256];
                encrypt
                    .iter_mut()
                    .enumerate()
                    .for_each(|(i, value)| *value = i as u8);
                let digest = md5::Md5::digest(key);
                let a = u64::from_le_bytes(
                    digest[..8]
                        .try_into()
                        .map_err(|_| ShadowsocksError::InvalidKeyLength)?,
                );
                for i in 1..1024u64 {
                    encrypt.sort_by_key(|value| a % (*value as u64 + i));
                }
                let mut decrypt = [0u8; 256];
                for (i, value) in encrypt.iter().enumerate() {
                    decrypt[*value as usize] = i as u8;
                }
                Ok(Self::Table { encrypt, decrypt })
            }
            Algorithm::Rc4 | Algorithm::Rc4Md5 => {
                let rc4_key = if matches!(method.algorithm, Algorithm::Rc4Md5) {
                    let mut input = Zeroizing::new(Vec::with_capacity(key.len() + iv.len()));
                    input.extend_from_slice(key);
                    input.extend_from_slice(iv);
                    md5_bytes(&input)
                } else {
                    Zeroizing::new(key.to_vec())
                };
                Ok(Rc4State::from_key(&rc4_key))
            }
            Algorithm::Aes { mode, .. }
            | Algorithm::Blowfish { mode }
            | Algorithm::Des { mode }
            | Algorithm::Cast5 { mode }
            | Algorithm::Idea { mode }
            | Algorithm::Rc2 { mode }
            | Algorithm::Seed { mode } => {
                let cipher = BlockCipher::new(method, key)?;
                Ok(Self::Block {
                    cipher: Box::new(cipher),
                    mode,
                    feedback: iv.to_vec(),
                    keystream: Vec::new(),
                    keystream_pos: 0,
                    segment_buffer: Vec::new(),
                })
            }
            Algorithm::Camellia { .. } => {
                let cipher = BlockCipher::new(method, key)?;
                Ok(Self::Block {
                    cipher: Box::new(cipher),
                    mode: BlockMode::Cfb(128),
                    feedback: iv.to_vec(),
                    keystream: Vec::new(),
                    keystream_pos: 0,
                    segment_buffer: Vec::new(),
                })
            }
            Algorithm::ChaCha20 => {
                use chacha20::cipher::KeyIvInit as _;
                let key = chacha20::Key::from_slice(key);
                let iv = chacha20::LegacyNonce::from_slice(iv);
                Ok(Self::ChaCha20(chacha20::ChaCha20Legacy::new(key, iv)))
            }
            Algorithm::ChaCha20Ietf => {
                use chacha20::cipher::KeyIvInit as _;
                let key = chacha20::Key::from_slice(key);
                let iv = chacha20::Nonce::from_slice(iv);
                Ok(Self::ChaCha20Ietf(chacha20::ChaCha20::new(key, iv)))
            }
            Algorithm::XChaCha20 => {
                use chacha20::cipher::KeyIvInit as _;
                let key = chacha20::Key::from_slice(key);
                let iv = chacha20::XNonce::from_slice(iv);
                Ok(Self::XChaCha20(chacha20::XChaCha20::new(key, iv)))
            }
            Algorithm::Salsa20 => {
                use salsa20::cipher::KeyIvInit as _;
                let key =
                    salsa20::Key::try_from(key).map_err(|_| ShadowsocksError::InvalidKeyLength)?;
                let iv =
                    salsa20::Nonce::try_from(iv).map_err(|_| ShadowsocksError::InvalidKeyLength)?;
                Ok(Self::Salsa20(salsa20::Salsa20::new(&key, &iv)))
            }
            Algorithm::XSalsa20 => {
                use salsa20::cipher::KeyIvInit as _;
                let key =
                    salsa20::Key::try_from(key).map_err(|_| ShadowsocksError::InvalidKeyLength)?;
                let iv = salsa20::XNonce::try_from(iv)
                    .map_err(|_| ShadowsocksError::InvalidKeyLength)?;
                Ok(Self::XSalsa20(salsa20::XSalsa20::new(&key, &iv)))
            }
        }
    }

    fn apply(&mut self, data: &mut [u8], decrypt: bool) {
        match self {
            Self::Table { encrypt, .. } if !decrypt => {
                data.iter_mut().for_each(|b| *b = encrypt[*b as usize]);
            }
            Self::Table { decrypt: table, .. } => {
                data.iter_mut().for_each(|b| *b = table[*b as usize]);
            }
            Self::Rc4 { s, i, j } => {
                for byte in data {
                    *i = i.wrapping_add(1);
                    *j = j.wrapping_add(s[*i as usize]);
                    s.swap(*i as usize, *j as usize);
                    let index = s[*i as usize].wrapping_add(s[*j as usize]);
                    *byte ^= s[index as usize];
                }
            }
            Self::Block {
                cipher,
                mode,
                feedback,
                keystream,
                keystream_pos,
                segment_buffer,
            } => apply_block(
                cipher,
                *mode,
                feedback,
                keystream,
                keystream_pos,
                segment_buffer,
                data,
                decrypt,
            ),
            Self::ChaCha20(cipher) => {
                use chacha20::cipher::StreamCipher as _;
                cipher.apply_keystream(data);
            }
            Self::ChaCha20Ietf(cipher) => {
                use chacha20::cipher::StreamCipher as _;
                cipher.apply_keystream(data);
            }
            Self::XChaCha20(cipher) => {
                use chacha20::cipher::StreamCipher as _;
                cipher.apply_keystream(data);
            }
            Self::Salsa20(cipher) => {
                use salsa20::cipher::StreamCipher as _;
                cipher.apply_keystream(data);
            }
            Self::XSalsa20(cipher) => {
                use salsa20::cipher::StreamCipher as _;
                cipher.apply_keystream(data);
            }
        }
    }
}

struct Rc4State;

impl Rc4State {
    fn from_key(key: &[u8]) -> CipherState {
        let mut s = [0u8; 256];
        s.iter_mut()
            .enumerate()
            .for_each(|(i, value)| *value = i as u8);
        let mut j = 0u8;
        for i in 0..256usize {
            j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
            s.swap(i, j as usize);
        }
        CipherState::Rc4 { s, i: 0, j: 0 }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_block(
    cipher: &BlockCipher,
    mode: BlockMode,
    feedback: &mut Vec<u8>,
    keystream: &mut Vec<u8>,
    keystream_pos: &mut usize,
    segment_buffer: &mut Vec<u8>,
    data: &mut [u8],
    decrypt: bool,
) {
    match mode {
        BlockMode::Cfb(1) => {
            let mut encrypted = vec![0u8; feedback.len()];
            for byte in data {
                let input = *byte;
                let mut output = 0u8;
                for bit in (0..8).rev() {
                    cipher.encrypt_block(feedback, &mut encrypted);
                    let in_bit = (input >> bit) & 1;
                    let out_bit = in_bit ^ (encrypted[0] >> 7);
                    output |= out_bit << bit;
                    let value = if decrypt { in_bit } else { out_bit };
                    let mut carry = value;
                    for feedback_byte in feedback.iter_mut().rev() {
                        let next_carry = *feedback_byte >> 7;
                        *feedback_byte = (*feedback_byte << 1) | carry;
                        carry = next_carry;
                    }
                }
                *byte = output;
            }
        }
        BlockMode::Cfb(bits) => {
            let segment = bits / 8;
            let block_len = cipher.block_len();
            if segment == block_len {
                let mut offset = 0;
                while offset < data.len() {
                    if *keystream_pos == keystream.len() {
                        keystream.resize(block_len, 0);
                        cipher.encrypt_block(feedback, keystream);
                        *keystream_pos = 0;
                        segment_buffer.clear();
                    }
                    let count = (keystream.len() - *keystream_pos).min(data.len() - offset);
                    if decrypt {
                        // Keep the pre-XOR ciphertext: it becomes the next
                        // feedback block.
                        let input = data[offset..offset + count].to_vec();
                        for i in 0..count {
                            data[offset + i] ^= keystream[*keystream_pos + i];
                        }
                        segment_buffer.extend_from_slice(&input);
                    } else {
                        for i in 0..count {
                            data[offset + i] ^= keystream[*keystream_pos + i];
                        }
                        segment_buffer.extend_from_slice(&data[offset..offset + count]);
                    }
                    *keystream_pos += count;
                    offset += count;
                    if *keystream_pos == block_len {
                        feedback.copy_from_slice(segment_buffer);
                        segment_buffer.clear();
                        keystream.clear();
                        *keystream_pos = 0;
                    }
                }
                return;
            }
            let mut encrypted = vec![0u8; block_len];
            let mut offset = 0;
            while offset < data.len() {
                cipher.encrypt_block(feedback, &mut encrypted);
                let count = segment.min(data.len() - offset);
                if decrypt {
                    let input = data[offset..offset + count].to_vec();
                    for i in 0..count {
                        data[offset + i] ^= encrypted[i];
                    }
                    if count == block_len {
                        feedback.copy_from_slice(&input);
                    } else {
                        feedback.drain(..count);
                        feedback.extend_from_slice(&input);
                    }
                } else {
                    for i in 0..count {
                        data[offset + i] ^= encrypted[i];
                    }
                    if count == block_len {
                        feedback.copy_from_slice(&data[offset..offset + count]);
                    } else {
                        feedback.drain(..count);
                        feedback.extend_from_slice(&data[offset..offset + count]);
                    }
                }
                offset += count;
            }
        }
        BlockMode::Ctr | BlockMode::Ofb => {
            for byte in data {
                if *keystream_pos == keystream.len() {
                    keystream.resize(cipher.block_len(), 0);
                    cipher.encrypt_block(feedback, keystream);
                    *keystream_pos = 0;
                    if mode == BlockMode::Ofb {
                        feedback.copy_from_slice(keystream);
                    } else {
                        for value in feedback.iter_mut().rev() {
                            let (next, carry) = value.overflowing_add(1);
                            *value = next;
                            if !carry {
                                break;
                            }
                        }
                    }
                }
                *byte ^= keystream[*keystream_pos];
                *keystream_pos += 1;
            }
        }
    }
}

fn md5_bytes(data: &[u8]) -> Zeroizing<Vec<u8>> {
    use md5::Digest as _;
    Zeroizing::new(md5::Md5::digest(data).to_vec())
}

fn derive_key(password: &[u8], length: usize) -> Zeroizing<Vec<u8>> {
    if length == 0 {
        return Zeroizing::new(password.to_vec());
    }
    let mut out = Zeroizing::new(Vec::with_capacity(length));
    let mut previous = Zeroizing::new(Vec::new());
    while out.len() < length {
        let mut input = previous.clone();
        input.extend_from_slice(password);
        previous = md5_bytes(&input);
        out.extend_from_slice(&previous);
    }
    out.truncate(length);
    out
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    // HMAC accepts arbitrary key lengths, so construction is infallible in
    // practice; fall back to a zero MAC instead of panicking the relay task
    // on the unreachable error path.
    let Ok(mut mac) = HmacSha1::new_from_slice(key) else {
        return [0u8; 20];
    };
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn ota_mac(key: &[u8], iv: &[u8], data: &[u8]) -> [u8; OTA_MAC_LEN] {
    let mut hmac_key = Vec::with_capacity(iv.len() + key.len());
    hmac_key.extend_from_slice(iv);
    hmac_key.extend_from_slice(key);
    let digest = hmac_sha1(&hmac_key, data);
    digest[..OTA_MAC_LEN]
        .try_into()
        .unwrap_or([0u8; OTA_MAC_LEN])
}

fn chunk_mac(iv: &[u8], sequence: u32, data: &[u8]) -> [u8; OTA_MAC_LEN] {
    let mut key = Vec::with_capacity(iv.len() + 4);
    key.extend_from_slice(iv);
    key.extend_from_slice(&sequence.to_be_bytes());
    let digest = hmac_sha1(&key, data);
    digest[..OTA_MAC_LEN]
        .try_into()
        .unwrap_or([0u8; OTA_MAC_LEN])
}

/// Client-side legacy Shadowsocks handshake.
pub async fn legacy_connect(
    mut stream: BoxStream,
    target: &TargetAddr,
    method: LegacyMethod,
    password: &[u8],
) -> Result<BoxStream, ShadowsocksError> {
    warn_legacy(method);
    let key = derive_key(password, method.key_len());
    let mut iv = vec![0u8; method.iv_len()];
    rand::thread_rng().fill_bytes(&mut iv);
    let mut header = encode_address(target)?;
    if method.ota {
        header[0] |= OTA_TAG;
        header.extend_from_slice(&ota_mac(&key, &iv, &header));
    }
    let mut state = CipherState::new(method, &key, &iv)?;
    state.apply(&mut header, false);
    let mut wire = iv.clone();
    wire.extend_from_slice(&header);
    stream.write_all(&wire).await?;
    stream.flush().await?;
    Ok(Box::new(LegacyStream::client(
        stream, method, key, iv, state,
    )?))
}

/// Server-side legacy Shadowsocks handshake.
pub async fn legacy_accept(
    mut stream: BoxStream,
    method: LegacyMethod,
    password: &[u8],
) -> Result<(BoxStream, TargetAddr), ShadowsocksError> {
    warn_legacy(method);
    let key = derive_key(password, method.key_len());
    let mut iv = vec![0u8; method.iv_len()];
    if !iv.is_empty() {
        stream.read_exact(&mut iv).await?;
    }
    let mut adapter = LegacyStream::server(stream, method, key.clone(), iv.clone())?;
    let mut first = [0u8; 1];
    adapter.read_exact(&mut first).await?;
    let mut header = first.to_vec();
    match first[0] & !OTA_TAG {
        1 => header.resize(7, 0),
        3 => {
            let mut len = [0u8; 1];
            adapter.read_exact(&mut len).await?;
            header.push(len[0]);
            header.resize(4 + len[0] as usize, 0);
        }
        4 => header.resize(19, 0),
        _ => {
            return Err(ShadowsocksError::InvalidAddress(
                "unknown legacy address type".into(),
            ))
        }
    }
    let already_read = if first[0] & !OTA_TAG == 3 { 2 } else { 1 };
    if header.len() > already_read {
        adapter.read_exact(&mut header[already_read..]).await?;
    }
    if first[0] & OTA_TAG != 0 {
        let mut checksum = [0u8; OTA_MAC_LEN];
        adapter.read_exact(&mut checksum).await?;
        if checksum != ota_mac(&key, &iv, &header) {
            return Err(ShadowsocksError::InvalidOtaHmac);
        }
        adapter.enable_ota()?;
    } else if method.ota {
        return Err(ShadowsocksError::InvalidOtaHmac);
    }
    let mut address = header;
    address[0] &= !OTA_TAG;
    let (target, _) = decode_address(&address)?;
    Ok((Box::new(adapter), target))
}

/// Encode one pproxy `PacketCipher` datagram. OTA is a stream-handshake
/// extension and is intentionally ignored for datagrams, matching pproxy.
pub fn legacy_udp_encode(
    method: LegacyMethod,
    password: &[u8],
    target: &TargetAddr,
    payload: &[u8],
    iv: &[u8],
) -> Result<Vec<u8>, ShadowsocksError> {
    if iv.len() != method.iv_len() {
        return Err(ShadowsocksError::InvalidKeyLength);
    }
    let key = derive_key(password, method.key_len());
    let mut plaintext = encode_address(target)?;
    plaintext.extend_from_slice(payload);
    let mut state = CipherState::new(method, &key, iv)?;
    state.apply(&mut plaintext, false);
    let mut packet = iv.to_vec();
    packet.extend_from_slice(&plaintext);
    Ok(packet)
}

/// Decode one pproxy `PacketCipher` datagram.
pub fn legacy_udp_decode(
    method: LegacyMethod,
    password: &[u8],
    packet: &[u8],
) -> Result<(TargetAddr, Vec<u8>), ShadowsocksError> {
    if packet.len() < method.iv_len() {
        return Err(ShadowsocksError::DecryptionFailed(
            "packet too short".into(),
        ));
    }
    let iv = &packet[..method.iv_len()];
    let key = derive_key(password, method.key_len());
    let mut plaintext = packet[method.iv_len()..].to_vec();
    let mut state = CipherState::new(method, &key, iv)?;
    state.apply(&mut plaintext, true);
    let (target, address_len) = decode_address(&plaintext)?;
    Ok((target, plaintext[address_len..].to_vec()))
}

fn warn_legacy(method: LegacyMethod) {
    tracing::warn!(
        method = method.name(),
        "insecure legacy Shadowsocks cipher selected; compatibility mode only"
    );
}

struct LegacyStream {
    inner: BoxStream,
    method: LegacyMethod,
    key: Zeroizing<Vec<u8>>,
    read_iv: Zeroizing<Vec<u8>>,
    read_state: Option<CipherState>,
    write_iv: Zeroizing<Vec<u8>>,
    write_state: Option<CipherState>,
    ota_read: bool,
    ota_write: bool,
    ota_sequence_read: u32,
    ota_sequence_write: u32,
    ota_pending: Vec<u8>,
    plain: VecDeque<u8>,
    pending_write: Vec<u8>,
    pending_write_pos: usize,
    pending_input_len: usize,
}

impl LegacyStream {
    fn client(
        inner: BoxStream,
        method: LegacyMethod,
        key: Zeroizing<Vec<u8>>,
        iv: Vec<u8>,
        write_state: CipherState,
    ) -> Result<Self, ShadowsocksError> {
        let write_state = Some(write_state);
        let read_state = (method.iv_len() == 0)
            .then(|| CipherState::new(method, &key, &[]))
            .transpose()?;
        Ok(Self {
            inner,
            method,
            key,
            read_iv: Zeroizing::new(Vec::new()),
            read_state,
            write_iv: Zeroizing::new(iv),
            write_state,
            ota_read: method.ota,
            ota_write: method.ota,
            ota_sequence_read: 0,
            ota_sequence_write: 0,
            ota_pending: Vec::new(),
            plain: VecDeque::new(),
            pending_write: Vec::new(),
            pending_write_pos: 0,
            pending_input_len: 0,
        })
    }

    fn server(
        inner: BoxStream,
        method: LegacyMethod,
        key: Zeroizing<Vec<u8>>,
        iv: Vec<u8>,
    ) -> Result<Self, ShadowsocksError> {
        let read_state = Some(CipherState::new(method, &key, &iv)?);
        let write_state = (method.iv_len() == 0)
            .then(|| CipherState::new(method, &key, &[]))
            .transpose()?;
        Ok(Self {
            inner,
            method,
            key,
            read_iv: Zeroizing::new(iv),
            read_state,
            write_iv: Zeroizing::new(Vec::new()),
            write_state,
            ota_read: false,
            ota_write: false,
            ota_sequence_read: 0,
            ota_sequence_write: 0,
            ota_pending: Vec::new(),
            plain: VecDeque::new(),
            pending_write: Vec::new(),
            pending_write_pos: 0,
            pending_input_len: 0,
        })
    }

    fn enable_ota(&mut self) -> Result<(), ShadowsocksError> {
        self.ota_read = true;
        self.ota_write = true;
        if !self.plain.is_empty() {
            let buffered: Vec<u8> = self.plain.drain(..).collect();
            self.decode_plain(&buffered)?;
        }
        Ok(())
    }

    fn decode_plain(&mut self, data: &[u8]) -> Result<(), ShadowsocksError> {
        if !self.ota_read {
            self.plain.extend(data);
            return Ok(());
        }
        self.ota_pending.extend_from_slice(data);
        loop {
            if self.ota_pending.len() < 2 {
                break;
            }
            let length = u16::from_be_bytes([self.ota_pending[0], self.ota_pending[1]]) as usize;
            if length > MAX_OTA_CHUNK {
                return Err(ShadowsocksError::InvalidOtaHmac);
            }
            if self.ota_pending.len() < 2 + OTA_MAC_LEN + length {
                break;
            }
            let mac = &self.ota_pending[2..2 + OTA_MAC_LEN];
            let body = &self.ota_pending[2 + OTA_MAC_LEN..2 + OTA_MAC_LEN + length];
            if mac != chunk_mac(&self.read_iv, self.ota_sequence_read, body) {
                return Err(ShadowsocksError::InvalidOtaHmac);
            }
            self.plain.extend(body);
            self.ota_sequence_read = self.ota_sequence_read.wrapping_add(1);
            self.ota_pending.drain(..2 + OTA_MAC_LEN + length);
        }
        Ok(())
    }

    fn encode_write(&mut self, data: &[u8]) -> Result<Vec<u8>, ShadowsocksError> {
        let mut plain = Vec::new();
        if self.ota_write {
            for chunk in data.chunks(MAX_OTA_CHUNK) {
                plain.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
                plain.extend_from_slice(&chunk_mac(&self.write_iv, self.ota_sequence_write, chunk));
                plain.extend_from_slice(chunk);
                self.ota_sequence_write = self.ota_sequence_write.wrapping_add(1);
            }
        } else {
            plain.extend_from_slice(data);
        }
        let mut state = self
            .write_state
            .take()
            .ok_or(ShadowsocksError::InvalidKeyLength)?;
        state.apply(&mut plain, false);
        self.write_state = Some(state);
        Ok(plain)
    }
}

impl AsyncRead for LegacyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.plain.is_empty() {
            let count = output.remaining().min(self.plain.len());
            if count > 0 {
                let bytes: Vec<u8> = self.plain.drain(..count).collect();
                output.put_slice(&bytes);
            }
            return Poll::Ready(Ok(()));
        }
        let mut raw = [0u8; 8192];
        loop {
            let mut read = ReadBuf::new(&mut raw);
            match Pin::new(&mut self.inner).poll_read(cx, &mut read) {
                Poll::Ready(Ok(())) => {
                    let filled = read.filled();
                    if filled.is_empty() {
                        if self.ota_read && !self.ota_pending.is_empty() {
                            return Poll::Ready(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "truncated OTA chunk",
                            )));
                        }
                        return Poll::Ready(Ok(()));
                    }
                    if self.read_state.is_none() {
                        let needed = self.method.iv_len().saturating_sub(self.read_iv.len());
                        let take = needed.min(filled.len());
                        self.read_iv.extend_from_slice(&filled[..take]);
                        if self.read_iv.len() < self.method.iv_len() {
                            // The peer's IV is split across reads: keep polling.
                            // Returning Ready with zero bytes would signal EOF.
                            continue;
                        }
                        self.read_state =
                            match CipherState::new(self.method, &self.key, &self.read_iv) {
                                Ok(state) => Some(state),
                                Err(error) => {
                                    return Poll::Ready(Err(std::io::Error::new(
                                        std::io::ErrorKind::InvalidData,
                                        format!("invalid legacy cipher state: {error}"),
                                    )));
                                }
                            };
                        let tail = &filled[take..];
                        if !tail.is_empty() {
                            let mut data = tail.to_vec();
                            let Some(st) = self.read_state.as_mut() else {
                                return Poll::Ready(Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "missing legacy cipher state",
                                )));
                            };
                            st.apply(&mut data, true);
                            if let Err(error) = self.decode_plain(&data) {
                                return Poll::Ready(Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    error.to_string(),
                                )));
                            }
                        }
                    } else {
                        let mut data = filled.to_vec();
                        let Some(st) = self.read_state.as_mut() else {
                            return Poll::Ready(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "missing legacy cipher state",
                            )));
                        };
                        st.apply(&mut data, true);
                        if let Err(error) = self.decode_plain(&data) {
                            return Poll::Ready(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                error.to_string(),
                            )));
                        }
                    }
                    if !self.plain.is_empty() {
                        let count = output.remaining().min(self.plain.len());
                        if count > 0 {
                            let bytes: Vec<u8> = self.plain.drain(..count).collect();
                            output.put_slice(&bytes);
                        }
                        return Poll::Ready(Ok(()));
                    }
                    // Bytes were consumed but produced no plaintext yet (for
                    // example a partial OTA chunk); read more before reporting.
                }
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl AsyncWrite for LegacyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if data.len() > MAX_PENDING_WRITE {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "legacy cipher write exceeds maximum pending size",
            )));
        }
        if self.pending_write.is_empty() {
            if self.write_state.is_none() {
                let mut iv = vec![0u8; self.method.iv_len()];
                rand::thread_rng().fill_bytes(&mut iv);
                self.write_iv = Zeroizing::new(iv.clone());
                self.write_state = match CipherState::new(self.method, &self.key, &iv) {
                    Ok(state) => Some(state),
                    Err(error) => {
                        return Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            error.to_string(),
                        )))
                    }
                };
                self.pending_write.extend_from_slice(&iv);
            }
            let encoded = match self.encode_write(data) {
                Ok(encoded) => encoded,
                Err(error) => {
                    return Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        error.to_string(),
                    )))
                }
            };
            self.pending_write.extend_from_slice(&encoded);
            self.pending_input_len = data.len();
        }
        while self.pending_write_pos < self.pending_write.len() {
            let pos = self.pending_write_pos;
            let poll = {
                let this = self.as_mut().get_mut();
                let pending = &this.pending_write;
                let buf: &[u8] = &pending[pos..];
                Pin::new(&mut this.inner).poll_write(cx, buf)
            };
            match poll {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "legacy cipher stream write returned zero",
                    )))
                }
                Poll::Ready(Ok(count)) => self.pending_write_pos += count,
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Pending => return Poll::Pending,
            }
        }
        self.pending_write.clear();
        self.pending_write_pos = 0;
        let count = self.pending_input_len;
        self.pending_input_len = 0;
        Poll::Ready(Ok(count))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if !self.pending_write.is_empty() {
            match self.as_mut().poll_write(cx, &[]) {
                Poll::Ready(Ok(_)) => {}
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Pending => return Poll::Pending,
            }
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.as_mut().poll_flush(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut self.inner).poll_shutdown(cx),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eggress_core::{TargetAddr, TargetHost};

    #[test]
    fn inventory_parses_supported_and_rejects_unimplemented() {
        for name in [
            "table",
            "rc4",
            "rc4-md5",
            "aes-128-cfb",
            "aes-192-ctr",
            "aes-256-ofb",
            "chacha20",
            "chacha20-ietf",
            "xchacha20",
            "salsa20",
            "xsalsa20",
            "bf-cfb",
            "des-cfb",
            "camellia-256-cfb",
            "cast5-cfb",
            "idea-cfb",
            "rc2-cfb",
            "seed-cfb",
        ] {
            assert!(LegacyMethod::parse(name).is_ok(), "{name}");
        }
        for (name, key_len, iv_len) in [
            ("cast5-cfb", 16, 8),
            ("idea-cfb", 16, 8),
            ("rc2-cfb", 16, 8),
            ("seed-cfb", 16, 16),
        ] {
            let method = LegacyMethod::parse(name).unwrap();
            assert_eq!(method.key_len(), key_len, "{name} key length");
            assert_eq!(method.iv_len(), iv_len, "{name} IV length");
        }
        assert!(LegacyMethod::parse("totally-unknown").is_err());
        assert_eq!(
            LegacyMethod::parse("aes-128-cfb!-py").unwrap().name(),
            "aes-128-cfb"
        );
    }

    #[test]
    fn stream_vectors_are_fragmentation_invariant() {
        for name in [
            "table",
            "rc4",
            "aes-128-cfb",
            "aes-256-ctr",
            "chacha20-ietf",
            "salsa20",
            "cast5-cfb",
            "idea-cfb",
            "rc2-cfb",
            "seed-cfb",
        ] {
            let method = LegacyMethod::parse(name).unwrap();
            let key = derive_key(b"password", method.key_len());
            let iv = vec![0x42; method.iv_len()];
            let mut one = CipherState::new(method, &key, &iv).unwrap();
            let mut fragmented = CipherState::new(method, &key, &iv).unwrap();
            let mut expected = b"fragmented legacy stream".to_vec();
            one.apply(&mut expected, false);
            let mut actual = b"fragmented legacy stream".to_vec();
            for part in actual.chunks_mut(3) {
                fragmented.apply(part, false);
            }
            assert_eq!(actual, expected, "{name}");
        }
    }

    #[test]
    fn pproxy_279_known_answer_vectors() {
        let vectors = [
            ("table", "27d9dfedba923653ed5b"),
            ("rc4", "849d4c5c1622488a104c"),
            ("rc4-md5", "af2c1d52d408ffb80064"),
            ("aes-128-cfb", "3eec8e70b1e953623832"),
            ("aes-192-cfb", "62093dafda835e8313c3"),
            ("aes-256-cfb", "bfaee958b0b95fa74aa0"),
            ("aes-128-cfb1", "4677627f32b3058b8e0b"),
            ("aes-128-cfb8", "3e5d8a613d33b0f8f963"),
            ("aes-128-ctr", "3eec8e70b1e953623832"),
            ("aes-128-ofb", "3eec8e70b1e953623832"),
            ("bf-cfb", "3f0c01b840722fd13f30"),
            ("des-cfb", "ff267dc00a1129168a7d"),
            ("camellia-128-cfb", "628c21253f24401192c0"),
            ("camellia-192-cfb", "032ea7e4a7b9b90ed969"),
            ("camellia-256-cfb", "54a61435f2e9cbce5e95"),
            ("chacha20", "caedd6f6bf738c98bc0a"),
            ("chacha20-ietf", "cc501624fbddc83efb2b"),
            ("xchacha20", "8afbb4beda78b9ef2026"),
            ("salsa20", "c246e78cf40c5de9f948"),
        ];
        for (name, expected) in vectors {
            let method = LegacyMethod::parse(name).unwrap();
            let key = derive_key(b"password", method.key_len());
            let iv = (0..method.iv_len())
                .map(|value| value as u8)
                .collect::<Vec<_>>();
            let mut state = CipherState::new(method, &key, &iv).unwrap();
            let mut data = b"legacy-kat".to_vec();
            state.apply(&mut data, false);
            assert_eq!(hex_encode(&data), expected, "{name}");
        }
    }

    fn hex_encode(data: &[u8]) -> String {
        data.iter().map(|value| format!("{value:02x}")).collect()
    }

    #[test]
    fn new_legacy_cipher_known_answer_vectors() {
        let stream_vectors = [
            (
                "cast5-cfb",
                "00ec43a5c23f5ccff76e",
                "6f873de08e7c34f4ce64923cb052e615003d48fdc0a58dcf086cd9611fdbd6bb74a75c3359c62761",
            ),
            (
                "idea-cfb",
                "2cc33b9ed73f6f7b58c2",
                "43a845db9b7c074054a4feaf76eb30041e3c8adb7f3fa7929c58374659750782be61459eef2e19af",
            ),
            (
                "rc2-cfb",
                "5dc53ef17b66109a1e95",
                "32ae40b4372578a10cea4681d5b1be15917f5d5f894e0b7bf58f6b828767f350144962c90ec74727",
            ),
            (
                "seed-cfb",
                "19e64f6fae52babed6b5",
                "768d312ae211d285eca76a72fa30e44618d557e73c65b62ad24038c96090928f8e44dea15e9e306c",
            ),
        ];
        let stream40 = (0..40)
            .map(|index| (index * 11 + 3) as u8)
            .collect::<Vec<_>>();
        for (name, kat, stream_kat) in stream_vectors {
            let method = LegacyMethod::parse(name).unwrap();
            let key = derive_key(b"password", method.key_len());
            let iv = (0..method.iv_len())
                .map(|value| value as u8)
                .collect::<Vec<_>>();
            let mut state = CipherState::new(method, &key, &iv).unwrap();
            let mut data = b"legacy-kat".to_vec();
            state.apply(&mut data, false);
            assert_eq!(hex_encode(&data), kat, "{name} short stream");

            let mut state = CipherState::new(method, &key, &iv).unwrap();
            let mut data = stream40.clone();
            state.apply(&mut data, false);
            assert_eq!(hex_encode(&data), stream_kat, "{name} 40-byte stream");
        }

        let raw_vectors = [
            ("idea-cfb", "7950e5034f738c63"),
            ("rc2-cfb", "5026fa44af7a7468"),
            ("seed-cfb", "8849600b6edd1888eddc5987563db9ab"),
        ];
        for (name, expected) in raw_vectors {
            let method = LegacyMethod::parse(name).unwrap();
            let key = (0..method.key_len())
                .map(|index| (index * 7 + 1) as u8)
                .collect::<Vec<_>>();
            let block_len = if name == "seed-cfb" { 16 } else { 8 };
            let input = (0..block_len)
                .map(|index| (index * 3 + 5) as u8)
                .collect::<Vec<_>>();
            let cipher = BlockCipher::new(method, &key).unwrap();
            let mut output = vec![0; block_len];
            cipher.encrypt_block(&input, &mut output);
            assert_eq!(output, hex_decode(expected), "{name} raw block");
        }
    }

    fn hex_decode(input: &str) -> Vec<u8> {
        input
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let value = std::str::from_utf8(pair).unwrap();
                u8::from_str_radix(value, 16).unwrap()
            })
            .collect()
    }

    #[tokio::test]
    async fn ota_roundtrip_uses_framing_both_directions() {
        let method = LegacyMethod::parse("aes-128-cfb!").unwrap();
        let target = TargetAddr {
            host: TargetHost::Domain("example.com".into()),
            port: 443,
        };
        let (left, right) = tokio::io::duplex(8192);
        let server =
            tokio::spawn(async move { legacy_accept(Box::new(right), method, b"password").await });
        let mut client = legacy_connect(Box::new(left), &target, method, b"password")
            .await
            .unwrap();
        client.write_all(b"payload").await.unwrap();
        client.flush().await.unwrap();
        let (mut server_stream, received) = server.await.unwrap().unwrap();
        assert_eq!(received, target);
        let mut payload = vec![0; 7];
        server_stream.read_exact(&mut payload).await.unwrap();
        assert_eq!(payload, b"payload");

        // Server responses are OTA-framed too; the OTA client must decode them.
        server_stream.write_all(b"reply!!").await.unwrap();
        server_stream.flush().await.unwrap();
        let mut answer = vec![0; 7];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer, b"reply!!");
    }

    struct TrickleStream {
        bytes: VecDeque<u8>,
        max_per_read: usize,
    }

    impl AsyncRead for TrickleStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            let count = self.max_per_read.min(self.bytes.len()).min(buf.remaining());
            for _ in 0..count {
                let byte = self.bytes.pop_front().unwrap();
                buf.put_slice(&[byte]);
            }
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for TrickleStream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn legacy_client_waits_for_split_iv() {
        let method = LegacyMethod::parse("aes-128-cfb").unwrap();
        let key = derive_key(b"password", method.key_len());
        let client_iv = vec![0x11; method.iv_len()];
        let write_state = CipherState::new(method, &key, &client_iv).unwrap();
        let server_iv = vec![0x5a; method.iv_len()];
        let mut state = CipherState::new(method, &key, &server_iv).unwrap();
        let mut ciphertext = b"hello".to_vec();
        state.apply(&mut ciphertext, false);
        let mut wire = server_iv;
        wire.extend_from_slice(&ciphertext);

        let stream = TrickleStream {
            bytes: wire.into(),
            max_per_read: 4,
        };
        let mut client =
            LegacyStream::client(Box::new(stream), method, key, client_iv, write_state).unwrap();
        let mut out = [0u8; 5];
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.read_exact(&mut out),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&out, b"hello");
    }

    #[test]
    fn udp_packet_roundtrip_is_packet_local() {
        let method = LegacyMethod::parse("aes-128-cfb").unwrap();
        let target = TargetAddr {
            host: TargetHost::Domain("example.com".into()),
            port: 53,
        };
        let iv = vec![0x42; method.iv_len()];
        let packet = legacy_udp_encode(method, b"password", &target, b"payload", &iv).unwrap();
        let (decoded_target, payload) = legacy_udp_decode(method, b"password", &packet).unwrap();
        assert_eq!(decoded_target, target);
        assert_eq!(payload, b"payload");
    }
}
