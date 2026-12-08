// 网易云音乐 API 加密模块
// 实现 WEAPI / EAPI / LinuxAPI 三种加密模式

use aes::cipher::{
    block_padding::Pkcs7, generic_array::GenericArray, BlockDecrypt, BlockEncrypt, BlockEncryptMut,
    KeyInit, KeyIvInit,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use md5::{Digest, Md5};
use neri_common::error::{AppError, AppResult};
use rand::Rng;
use rsa::BigUint;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

// 网易云固定密钥
const PRESET_KEY: &[u8; 16] = b"0CoJUm6Qyw8W8jud";
const IV: &[u8; 16] = b"0102030405060708";
const EAPI_KEY: &[u8; 16] = b"e82ckenh8dichen8";
const LINUX_KEY: &[u8; 16] = b"rFgB&h#%2?^eDg:Q";

// RSA 公钥
const RSA_PUB_KEY_HEX: &str = "010001";
const RSA_MODULUS_HEX: &str = "\
00e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7b72\
5152b3ab17a876aea8a5aa76d2e417629ec4ee341f56135fccf695280104e0312\
ecbda92557c93870114af6c9d05c4f7f0c3685b7a46bee255932575cce10b424d\
813cfe4875d3e82047b97ddef52741d546b8e289dc6935b3ece0462db0a22b8e7";

/// AES-128-CBC 加密
fn aes_cbc_encrypt(data: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> Vec<u8> {
    let mut buf = vec![0u8; data.len() + 16];
    buf[..data.len()].copy_from_slice(data);
    let ct = Aes128CbcEnc::new(key.into(), iv.into())
        .encrypt_padded_mut::<Pkcs7>(&mut buf, data.len())
        .expect("CBC encrypt failed");
    ct.to_vec()
}

/// AES-128-ECB 加密（手动 PKCS7 填充 + 逐块加密）
fn aes_ecb_encrypt(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let cipher = aes::Aes128::new(GenericArray::from_slice(key));

    // PKCS7 填充
    let pad_len = 16 - (data.len() % 16);
    let mut padded = data.to_vec();
    padded.extend(std::iter::repeat_n(pad_len as u8, pad_len));

    // 逐块加密
    for chunk in padded.chunks_exact_mut(16) {
        let block = GenericArray::from_mut_slice(chunk);
        cipher.encrypt_block(block);
    }
    padded
}

/// AES-128-ECB 解密（手动逐块解密 + PKCS7 去填充）
fn aes_ecb_decrypt(data: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return None;
    }
    let cipher = aes::Aes128::new(GenericArray::from_slice(key));
    let mut buf = data.to_vec();

    // 逐块解密
    for chunk in buf.chunks_exact_mut(16) {
        let block = GenericArray::from_mut_slice(chunk);
        cipher.decrypt_block(block);
    }

    // 去 PKCS7 填充
    let pad = *buf.last()? as usize;
    if pad == 0 || pad > 16 {
        return None;
    }
    if buf.len() < pad {
        return None;
    }
    // 验证填充
    if buf[buf.len() - pad..].iter().any(|&b| b as usize != pad) {
        return None;
    }
    buf.truncate(buf.len() - pad);
    Some(buf)
}

/// 解密 EAPI 响应：AES-128-ECB 解密 -> 提取 JSON 段
pub fn eapi_decrypt(hex_data: &[u8]) -> Option<String> {
    // 响应可能是 raw bytes（非 hex），直接尝试解密
    let decrypted = aes_ecb_decrypt(hex_data, EAPI_KEY)?;
    let text = String::from_utf8_lossy(&decrypted);

    // EAPI 格式：url-36cd479b6b5-json-36cd479b6b5-md5
    // 提取中间的 JSON 段
    let parts: Vec<&str> = text.split("-36cd479b6b5-").collect();
    if parts.len() >= 2 {
        Some(parts[1].to_string())
    } else {
        // 如果没有分隔符，整体可能就是 JSON
        Some(text.into_owned())
    }
}

/// 生成 16 字节随机密钥
fn random_key() -> [u8; 16] {
    let charset = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::thread_rng();
    let mut key = [0u8; 16];
    for b in &mut key {
        *b = charset[rng.gen_range(0..charset.len())];
    }
    key
}

/// WEAPI 加密：双重 AES-CBC + RSA
pub fn weapi_encrypt(json: &str) -> (String, String) {
    let sec_key = random_key();

    // 第一层 AES-CBC
    let first = aes_cbc_encrypt(json.as_bytes(), PRESET_KEY, IV);
    let first_b64 = B64.encode(&first);

    // 第二层 AES-CBC
    let second = aes_cbc_encrypt(first_b64.as_bytes(), &sec_key, IV);
    let params = B64.encode(&second);

    // RSA 加密 reversed key（无填充，直接模幂）
    let mut reversed = sec_key;
    reversed.reverse();

    let modulus = BigUint::parse_bytes(RSA_MODULUS_HEX.replace(['\n', ' '], "").as_bytes(), 16)
        .expect("Invalid modulus");
    let exponent = BigUint::parse_bytes(RSA_PUB_KEY_HEX.as_bytes(), 16).expect("Invalid exponent");

    let m = BigUint::from_bytes_be(&reversed);
    let c = m.modpow(&exponent, &modulus);
    let enc_sec_key = format!("{:0>256x}", c);

    (params, enc_sec_key)
}

/// EAPI 加密
pub fn eapi_encrypt(url: &str, json: &str) -> String {
    // 对齐 Android NeteaseCrypto.eApiEncrypt：digest 与载荷都用 /api 路径，
    // 传入 /eapi 路径时先替换（幂等，传 /api 也安全）
    let path = url.replace("/eapi", "/api");
    let message = format!("nobody{}use{}md5forencrypt", path, json);
    let digest = format!("{:x}", Md5::digest(message.as_bytes()));
    let data = format!("{}-36cd479b6b5-{}-36cd479b6b5-{}", path, json, digest);
    let encrypted = aes_ecb_encrypt(data.as_bytes(), EAPI_KEY);
    hex::encode_upper(&encrypted)
}

/// LinuxAPI 加密
pub fn linux_encrypt(json: &str) -> String {
    let encrypted = aes_ecb_encrypt(json.as_bytes(), LINUX_KEY);
    hex::encode(&encrypted)
}

// 网页搜索模块的 p4m.sk："fuck" + 模板节点 xname 属性 "~#$%^&*(" + "458"
const ABROAD_SEARCH_KEY: &[u8] = b"fuck~#$%^&*(458";
const ABROAD_BLOCK_SIZE: usize = 64;
const ABROAD_LENGTH_BYTES: usize = 4;

// 即 AES 逆 S 盒，网页端每个字节查表两次
const ABROAD_INVERSE_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

/// 海外出口的搜索结果 `{"abroad":true,"result":"<hex>"}`：网页端用 core.js 的 settmusic 解开，
/// 这里是同一算法的移植（对齐 Android NeteaseAbroadCipher）
pub fn abroad_decrypt_search_result(cipher_hex: &str) -> AppResult<String> {
    abroad_decrypt(cipher_hex, ABROAD_SEARCH_KEY)
}

fn abroad_decrypt(cipher_hex: &str, key: &[u8]) -> AppResult<String> {
    let cipher = hex::decode(cipher_hex.trim())
        .map_err(|_| AppError::Crypto("NetEase abroad payload is not valid hex".into()))?;
    let plain = abroad_decrypt_blocks(&cipher, key)?;
    let (body, suffix) = plain.split_at(plain.len() - ABROAD_LENGTH_BYTES);
    let declared = i32::from_be_bytes(suffix.try_into().expect("4-byte length suffix"));
    let length = usize::try_from(declared)
        .ok()
        .filter(|length| *length <= body.len())
        .ok_or_else(|| {
            AppError::Crypto(format!(
                "NetEase abroad payload declares invalid length {declared}"
            ))
        })?;
    // 网页端用 decodeURIComponent 解码，遇到非法 UTF-8 直接报错，这里保持一致
    String::from_utf8(body[..length].to_vec())
        .map_err(|_| AppError::Crypto("NetEase abroad payload is not valid UTF-8".into()))
}

/// 不按尾部长度截断，供只拿到部分密文时核对前几个分组
fn abroad_decrypt_blocks(cipher: &[u8], key: &[u8]) -> AppResult<Vec<u8>> {
    if cipher.is_empty() || !cipher.len().is_multiple_of(ABROAD_BLOCK_SIZE) {
        return Err(AppError::Crypto(format!(
            "NetEase abroad payload size {} is not a multiple of {ABROAD_BLOCK_SIZE}",
            cipher.len()
        )));
    }
    let expanded: [u8; ABROAD_BLOCK_SIZE] =
        std::array::from_fn(|index| key.get(index % key.len().max(1)).copied().unwrap_or(0));
    let mut chain = expanded;
    let mut plain = Vec::with_capacity(cipher.len());
    for block in cipher.chunks_exact(ABROAD_BLOCK_SIZE) {
        for (index, &byte) in block.iter().enumerate() {
            let substituted =
                ABROAD_INVERSE_SBOX[usize::from(ABROAD_INVERSE_SBOX[usize::from(byte)])];
            let unchained = (substituted ^ chain[index]).wrapping_sub(chain[index]);
            plain.push(unchained ^ expanded[index]);
        }
        chain.copy_from_slice(block);
    }
    Ok(plain)
}

#[cfg(test)]
pub(crate) mod abroad_tests {
    use super::*;

    const ABROAD_PLAIN: &str = concat!(
        r#"{"songs":[{"name":"晴天","id":186001,"ar":[{"id":6452,"name":"周杰伦"}],"al":{"id":18905,"#,
        r#""name":"叶惠美","picUrl":"https://p1.music.126.net/x.jpg"},"dt":269000}],"songCount":1}"#
    );
    pub(crate) const ABROAD_CIPHER: &str = concat!(
        "35b1748964af8a7c1d883e3abf4d0338b10b0b6eead0f4a88695890d3b81b3e8427b50cbdeded4bb8a910d0a6735b1621",
        "33bbaddffc4de3a3abf4d0338b10b0b4c056db9f7fcf4990489aae56e068a57b1c2743ba4f4383b7926ffdefb2daf1ea",
        "8d898a6dc98120b813dc1e554c549bce281d345bff18bbf0d0906ed0921cb18f9ae52ebe88ec1d1903e1f6249f1dd9b16",
        "8522d3128530633104aa18723bdbd2667265c3a39084eb4ecaa03d4704dd70890ed7514e3b0666c5adcc9bc3d335d7"
    );
    // issue #796 里海外用户贴出的密文被截断，只有完整的前两个分组
    const ISSUE_796_PREFIX: &str = concat!(
        "35b174dd82395f392e111c29b13b2f62648c0b4d553e6d3da095aa876fb649b10b6420a6f6a57e5f95dd0d2be8400824",
        "4734aeec7cd4bbe0d60d0afda4f4526994a53035630acdd35e09c5dd89c2c3a00b99ebd521da66cfde86393a3b3b9ce8",
        "edefe03a35ffd4e9a576d2ed174439076209c840eecf2f9c22c7ff58fdb1bc3a"
    );

    #[test]
    fn decrypts_a_payload_produced_by_the_web_settmusic_algorithm() {
        assert_eq!(
            abroad_decrypt_search_result(ABROAD_CIPHER).unwrap(),
            ABROAD_PLAIN
        );
        assert_eq!(
            abroad_decrypt_search_result(&ABROAD_CIPHER.to_uppercase()).unwrap(),
            ABROAD_PLAIN
        );
    }

    #[test]
    fn decrypts_the_first_blocks_of_the_payload_reported_from_an_overseas_network() {
        let blocks = hex::decode(ISSUE_796_PREFIX).unwrap();
        let plain = abroad_decrypt_blocks(&blocks, ABROAD_SEARCH_KEY).unwrap();
        let plain = String::from_utf8_lossy(&plain);
        assert!(
            plain.starts_with(
                r#"{"searchQcReminder":null,"songs":[{"name":"City Blue","id":3457169400"#
            ),
            "{plain}"
        );
    }

    #[test]
    fn rejects_malformed_payloads_instead_of_returning_garbage() {
        let without_last_char = &ABROAD_CIPHER[..ABROAD_CIPHER.len() - 1];
        let without_last_byte = &ABROAD_CIPHER[..ABROAD_CIPHER.len() - 2];
        let not_hex = format!("zz{}", &ABROAD_CIPHER[2..]);
        let one_block = &ABROAD_CIPHER[..128];
        for cipher in [
            "",
            without_last_char,
            without_last_byte,
            &not_hex,
            one_block,
        ] {
            assert!(
                abroad_decrypt_search_result(cipher).is_err(),
                "{}",
                &cipher[..cipher.len().min(16)]
            );
        }
    }

    #[test]
    fn wrong_key_fails_the_length_or_utf8_check() {
        assert!(abroad_decrypt(ABROAD_CIPHER, b"another-key").is_err());
    }
}
