//! 脚本里 `neri.crypto`、`neri.bytes` 和洛雪接口用到的编码、摘要与加解密，写法与 Android 一致

use std::io::Read;

use aes::cipher::{
    block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit, StreamCipher,
};
use aes::{Aes128, Aes192, Aes256};
use aes_gcm::aead::{consts::U12, AeadInPlace, KeyInit};
use aes_gcm::{AesGcm, Nonce, Tag};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use md5::Md5;
use rand::RngCore;
use rsa::pkcs8::DecodePublicKey;
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, Oaep, Pkcs1v15Encrypt, RsaPublicKey};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

const MAX_RANDOM_BYTES: i64 = 65_536;
const MAX_INFLATED_BYTES: u64 = 16 * 1024 * 1024;
const GCM_TAG_BYTES: usize = 16;

type Answer = Result<Vec<u8>, String>;

pub(crate) fn apply(operation: &str, text: Option<&str>, inputs: [Option<&[u8]>; 3]) -> Answer {
    let [first, second, third] = inputs;
    let text = || text.ok_or("missing text argument");
    let data = || first.ok_or("missing binary argument");
    let key = || second.ok_or("missing binary argument");
    let (group, name) = operation.split_once('.').unwrap_or((operation, ""));
    match (group, name) {
        ("utf8", "encode") => Ok(text()?.as_bytes().to_vec()),
        ("hex", "encode") => Ok(hex::encode(data()?).into_bytes()),
        ("hex", "decode") => hex::decode(text()?).map_err(|error| match error {
            hex::FromHexError::OddLength => "hex text must have an even length".into(),
            _ => "invalid hex text".into(),
        }),
        ("base64", "encode") => Ok(encode_base64(data()?).into_bytes()),
        ("base64", "decode") => decode_base64(text()?),
        ("digest", _) => digest(name, data()?),
        ("hmac", _) => hmac(name, data()?, key()?),
        ("cipher", "encrypt" | "decrypt") => cipher(
            name == "encrypt",
            &text()?.to_ascii_lowercase(),
            data()?,
            key()?,
            third,
        ),
        ("rsa", _) => rsa_encrypt(name, text()?, data()?),
        ("random", _) => random(text()?),
        ("zlib", "deflate") => deflate(data()?),
        ("zlib", "inflate") => inflate(data()?),
        _ => Err(format!("unknown operation: {operation}")),
    }
}

/// 脚本把每个字节写成一个字符交过来，拼回去按 UTF-8 读
pub(crate) fn decode_utf8(latin1: &str) -> String {
    let bytes: Vec<u8> = latin1.chars().map(|unit| unit as u32 as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn encode_base64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// 换行、补位和网址用的写法都收，很多接口给出的就是这样
pub(crate) fn decode_base64(text: &str) -> Answer {
    let plain: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
        .map(|byte| match byte {
            b'-' => b'+',
            b'_' => b'/',
            other => other,
        })
        .collect();
    let lenient = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    lenient
        .decode(plain)
        .map_err(|_| "invalid base64 text".into())
}

fn digest(algorithm: &str, data: &[u8]) -> Answer {
    Ok(match algorithm {
        "md5" => Md5::digest(data).to_vec(),
        "sha1" => Sha1::digest(data).to_vec(),
        "sha256" => Sha256::digest(data).to_vec(),
        "sha512" => Sha512::digest(data).to_vec(),
        _ => return Err(format!("unsupported digest: {algorithm}")),
    })
}

macro_rules! keyed {
    ($hash:ty, $key:expr, $data:expr) => {{
        let mut mac =
            <Hmac<$hash> as Mac>::new_from_slice($key).map_err(|error| error.to_string())?;
        mac.update($data);
        mac.finalize().into_bytes().to_vec()
    }};
}

fn hmac(algorithm: &str, key: &[u8], data: &[u8]) -> Answer {
    Ok(match algorithm {
        "md5" => keyed!(Md5, key, data),
        "sha1" => keyed!(Sha1, key, data),
        "sha256" => keyed!(Sha256, key, data),
        "sha512" => keyed!(Sha512, key, data),
        _ => return Err(format!("unsupported digest: {algorithm}")),
    })
}

fn cipher(encrypt: bool, mode: &str, data: &[u8], key: &[u8], iv: Option<&[u8]>) -> Answer {
    let unsupported = || format!("unsupported cipher: {mode}");
    let mut parts = mode.split('-');
    let (Some("aes"), Some(bits), Some(chaining), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(unsupported());
    };
    let size = match bits {
        "128" => 16,
        "192" => 24,
        "256" => 32,
        _ => return Err(unsupported()),
    };
    if key.len() != size {
        return Err(format!("{mode} needs a {size} byte key"));
    }
    let iv = match iv {
        Some(iv) => iv,
        None if chaining == "ecb" => &[],
        None => return Err("missing binary argument".into()),
    };
    let request = Aes {
        encrypt,
        data,
        key,
        iv,
    };
    match (chaining, size) {
        ("cbc", 16) => request.cbc::<Aes128>(),
        ("cbc", 24) => request.cbc::<Aes192>(),
        ("cbc", _) => request.cbc::<Aes256>(),
        ("ecb", 16) => request.ecb::<Aes128>(),
        ("ecb", 24) => request.ecb::<Aes192>(),
        ("ecb", _) => request.ecb::<Aes256>(),
        ("ctr", 16) => request.ctr::<Aes128>(),
        ("ctr", 24) => request.ctr::<Aes192>(),
        ("ctr", _) => request.ctr::<Aes256>(),
        ("gcm", 16) => request.gcm::<Aes128>(),
        ("gcm", 24) => request.gcm::<Aes192>(),
        ("gcm", _) => request.gcm::<Aes256>(),
        _ => Err(unsupported()),
    }
}

struct Aes<'a> {
    encrypt: bool,
    data: &'a [u8],
    key: &'a [u8],
    iv: &'a [u8],
}

const WRONG_PADDING: &str = "the data could not be decrypted, check the key, the iv and the mode";

impl Aes<'_> {
    fn wrong_iv<T: std::fmt::Display>(error: T) -> String {
        format!("the iv must be 16 bytes: {error}")
    }

    fn cbc<C>(self) -> Answer
    where
        C: aes::cipher::BlockCipher
            + aes::cipher::KeyInit
            + aes::cipher::BlockEncryptMut
            + aes::cipher::BlockDecryptMut,
    {
        if self.encrypt {
            cbc::Encryptor::<C>::new_from_slices(self.key, self.iv)
                .map(|cipher| cipher.encrypt_padded_vec_mut::<Pkcs7>(self.data))
                .map_err(Self::wrong_iv)
        } else {
            cbc::Decryptor::<C>::new_from_slices(self.key, self.iv)
                .map_err(Self::wrong_iv)?
                .decrypt_padded_vec_mut::<Pkcs7>(self.data)
                .map_err(|_| WRONG_PADDING.into())
        }
    }

    fn ecb<C>(self) -> Answer
    where
        C: aes::cipher::BlockCipher
            + aes::cipher::KeyInit
            + aes::cipher::BlockEncryptMut
            + aes::cipher::BlockDecryptMut,
    {
        if self.encrypt {
            aes::cipher::KeyInit::new_from_slice(self.key)
                .map(|cipher: ecb::Encryptor<C>| cipher.encrypt_padded_vec_mut::<Pkcs7>(self.data))
                .map_err(|error| error.to_string())
        } else {
            let cipher: ecb::Decryptor<C> = aes::cipher::KeyInit::new_from_slice(self.key)
                .map_err(|error| error.to_string())?;
            cipher
                .decrypt_padded_vec_mut::<Pkcs7>(self.data)
                .map_err(|_| WRONG_PADDING.into())
        }
    }

    fn ctr<C>(self) -> Answer
    where
        C: aes::cipher::BlockCipher
            + aes::cipher::KeyInit
            + aes::cipher::BlockEncryptMut
            + aes::cipher::BlockSizeUser<BlockSize = aes::cipher::consts::U16>,
    {
        let mut cipher =
            ctr::Ctr128BE::<C>::new_from_slices(self.key, self.iv).map_err(Self::wrong_iv)?;
        let mut data = self.data.to_vec();
        cipher.apply_keystream(&mut data);
        Ok(data)
    }

    fn gcm<C>(self) -> Answer
    where
        AesGcm<C, U12>: KeyInit + AeadInPlace<NonceSize = U12, TagSize = aes::cipher::consts::U16>,
    {
        if self.iv.len() != 12 {
            return Err(format!(
                "gcm needs an iv of 12 bytes, got {}",
                self.iv.len()
            ));
        }
        let cipher = <AesGcm<C, U12> as KeyInit>::new_from_slice(self.key)
            .map_err(|error| error.to_string())?;
        let nonce = Nonce::from_slice(self.iv);
        if self.encrypt {
            let mut data = self.data.to_vec();
            let tag = cipher
                .encrypt_in_place_detached(nonce, b"", &mut data)
                .map_err(|error| error.to_string())?;
            data.extend_from_slice(&tag);
            return Ok(data);
        }
        let end = self
            .data
            .len()
            .checked_sub(GCM_TAG_BYTES)
            .ok_or(WRONG_PADDING)?;
        let mut data = self.data[..end].to_vec();
        cipher
            .decrypt_in_place_detached(nonce, b"", &mut data, Tag::from_slice(&self.data[end..]))
            .map_err(|_| WRONG_PADDING)?;
        Ok(data)
    }
}

/// 公钥可以是整段 PEM，也可以只有中间的 Base64。整段写成一行的也很常见
fn rsa_encrypt(padding: &str, key: &str, data: &[u8]) -> Answer {
    let body: String = key
        .split("-----")
        .filter(|part| !part.starts_with("BEGIN ") && !part.starts_with("END "))
        .collect();
    let key = decode_base64(&body)
        .ok()
        .and_then(|der| RsaPublicKey::from_public_key_der(&der).ok())
        .ok_or("invalid RSA public key")?;
    let mut random = rand::thread_rng();
    match padding {
        "encrypt" | "none" => raw_rsa(&key, data),
        "pkcs1" => key
            .encrypt(&mut random, Pkcs1v15Encrypt, data)
            .map_err(|error| error.to_string()),
        "oaep" => key
            .encrypt(&mut random, Oaep::new::<Sha1>(), data)
            .map_err(|error| error.to_string()),
        _ => Err(format!("unsupported padding: {padding}")),
    }
}

/// 不填充的 RSA，结果补到和模数一样长。网易云这类接口自己规定了填充方式
fn raw_rsa(key: &RsaPublicKey, data: &[u8]) -> Answer {
    let message = BigUint::from_bytes_be(data);
    if message >= *key.n() {
        return Err("message is too long for this RSA key".into());
    }
    let encrypted = message.modpow(key.e(), key.n()).to_bytes_be();
    let mut padded = vec![0; key.size().saturating_sub(encrypted.len())];
    padded.extend_from_slice(&encrypted);
    Ok(padded)
}

fn random(size: &str) -> Answer {
    let size = size.parse::<f64>().map_or(-1, |size| size as i64);
    if !(0..=MAX_RANDOM_BYTES).contains(&size) {
        return Err(format!("size must be between 0 and {MAX_RANDOM_BYTES}"));
    }
    let mut bytes = vec![0; size as usize];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    Ok(bytes)
}

fn deflate(data: &[u8]) -> Answer {
    let mut packed = Vec::new();
    flate2::read::ZlibEncoder::new(data, flate2::Compression::default())
        .read_to_end(&mut packed)
        .map_err(|error| error.to_string())?;
    Ok(packed)
}

fn inflate(data: &[u8]) -> Answer {
    let mut plain = Vec::new();
    let read = flate2::read::ZlibDecoder::new(data)
        .take(MAX_INFLATED_BYTES + 1)
        .read_to_end(&mut plain);
    match read {
        Ok(_) if plain.len() as u64 > MAX_INFLATED_BYTES => Err("output is too large".into()),
        Ok(_) => Ok(plain),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err("incomplete zlib data".into())
        }
        Err(error) => Err(error.to_string()),
    }
}
