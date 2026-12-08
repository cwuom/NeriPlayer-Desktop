// 网易云客户端日志上传用的 NCBL v3 信封（对齐 Android NeteaseClientLogCipher）
//
// 布局参照 NeteaseCloudMusicApiEnhanced/api-enhanced 的 util/ncbl.js：
// 70 字节固定头，之后是用包裹密钥加密的元数据块，再之后是按 32 KiB 分帧的 ChaCha20 密文。
// 日志体必须是有效的 Zstandard 帧：Android 实测 gzip 体会被服务端回执接收但不入账。

use neri_common::error::{AppError, AppResult};
use rand::{Rng, RngCore};
use rsa::BigUint;

const MAGIC: &[u8; 4] = b"NCBL";
const VERSION: u32 = 3;
const FIXED_HEADER_SIZE: usize = 70;
const META_BLOCK_TYPE: u16 = 0x4343;
const FRAME_SIZE: usize = 0x8000;
const MAX_BODY_SIZE: usize = 512 * 1024;
const ZSTD_MAGIC: u32 = 0xFD2F_B528;
const ZSTD_MAX_BLOCK_SIZE: usize = 128 * 1024;

// 服务端用这把 256 位 RSA 公钥的私钥还原 ChaCha20 密钥
const RSA_MODULUS_HEX: &[u8] = b"fd90bd466ff9bc8a3fec2fbcf263b90d5c564879fa5d7aab89b31c1d5cb4139d";
const RSA_EXPONENT: u32 = 65537;

/// 一次加密用到的随机输入；测试固定它来比对独立实现生成的样本
#[derive(Clone)]
pub struct ClientLogEntropy {
    pub key: [u8; 32],
    pub uuid: [u8; 16],
    pub base_sequence: u16,
}

impl ClientLogEntropy {
    pub fn random() -> Self {
        let mut rng = rand::thread_rng();
        let mut key = [0u8; 32];
        let mut uuid = [0u8; 16];
        rng.fill_bytes(&mut key);
        rng.fill_bytes(&mut uuid);
        // 与官方一致按 UUID v4 设置版本和变体位
        uuid[6] = (uuid[6] & 0x0f) | 0x40;
        uuid[8] = (uuid[8] & 0x3f) | 0x80;
        Self {
            key,
            uuid,
            base_sequence: rng.gen(),
        }
    }
}

pub fn encode(meta: &[u8], body: &[u8], entropy: &ClientLogEntropy) -> AppResult<Vec<u8>> {
    if body.len() > MAX_BODY_SIZE {
        return Err(AppError::Crypto("NCBL body too large".into()));
    }
    let mut key = entropy.key;
    // 密钥按大端整数必须小于模数，官方客户端以首字节不超过 0xa2 保证
    if key[0] >= 0xa3 {
        key[0] = 0xa2;
    }
    let wrapped_key = wrap_key(&key);
    let nonce: [u8; 12] = entropy.uuid[..12].try_into().expect("12-byte nonce");
    let counter = u32::from_le_bytes(entropy.uuid[12..].try_into().expect("4-byte counter")) >> 2;

    let meta_cipher = chacha20(&wrapped_key, counter, &nonce, meta);
    let header_size = FIXED_HEADER_SIZE + 4 + meta_cipher.len();
    let header_size =
        u16::try_from(header_size).map_err(|_| AppError::Crypto("NCBL meta too large".into()))?;

    let frame = zstd_raw_frame(body);
    let frames = chunks(&frame, FRAME_SIZE);
    let trailing_size: usize = frames.iter().map(|frame| 6 + frame.len()).sum();
    let base_sequence = u32::from(entropy.base_sequence);
    let last_sequence = base_sequence + frames.len() as u32 - 1;

    let mut out = Vec::with_capacity(usize::from(header_size) + trailing_size);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&entropy.uuid);
    out.extend_from_slice(&wrapped_key);
    out.extend_from_slice(&base_sequence.to_le_bytes());
    out.extend_from_slice(&last_sequence.to_le_bytes());
    out.extend_from_slice(&(trailing_size as u32).to_le_bytes());
    out.extend_from_slice(&META_BLOCK_TYPE.to_le_bytes());
    out.extend_from_slice(&(meta_cipher.len() as u16).to_le_bytes());
    out.extend_from_slice(&meta_cipher);
    for (index, frame) in frames.iter().enumerate() {
        out.extend_from_slice(&(frame.len() as u16).to_le_bytes());
        out.extend_from_slice(&(base_sequence + index as u32).to_le_bytes());
        // 每帧都从同一计数器起算，与官方实现一致
        out.extend_from_slice(&chacha20(&key, counter, &nonce, frame));
    }
    Ok(out)
}

pub(crate) fn wrap_key(key: &[u8; 32]) -> [u8; 32] {
    let modulus = BigUint::parse_bytes(RSA_MODULUS_HEX, 16).expect("valid NCBL modulus");
    let wrapped = BigUint::from_bytes_be(key)
        .modpow(&BigUint::from(RSA_EXPONENT), &modulus)
        .to_bytes_be();
    let mut out = [0u8; 32];
    out[32 - wrapped.len()..].copy_from_slice(&wrapped);
    out
}

/// RFC 8439 ChaCha20，32 位块计数器加 96 位 nonce
pub(crate) fn chacha20(key: &[u8; 32], counter: u32, nonce: &[u8; 12], input: &[u8]) -> Vec<u8> {
    let mut initial = [0u32; 16];
    initial[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    for (index, word) in key.chunks_exact(4).enumerate() {
        initial[4 + index] = u32::from_le_bytes(word.try_into().expect("key word"));
    }
    for (index, word) in nonce.chunks_exact(4).enumerate() {
        initial[13 + index] = u32::from_le_bytes(word.try_into().expect("nonce word"));
    }

    let mut output = Vec::with_capacity(input.len());
    for (block, chunk) in input.chunks(64).enumerate() {
        initial[12] = counter.wrapping_add(block as u32);
        let mut state = initial;
        for _ in 0..10 {
            quarter_round(&mut state, 0, 4, 8, 12);
            quarter_round(&mut state, 1, 5, 9, 13);
            quarter_round(&mut state, 2, 6, 10, 14);
            quarter_round(&mut state, 3, 7, 11, 15);
            quarter_round(&mut state, 0, 5, 10, 15);
            quarter_round(&mut state, 1, 6, 11, 12);
            quarter_round(&mut state, 2, 7, 8, 13);
            quarter_round(&mut state, 3, 4, 9, 14);
        }
        let mut key_stream = [0u8; 64];
        for (index, word) in state.iter().enumerate() {
            let value = word.wrapping_add(initial[index]);
            key_stream[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        output.extend(chunk.iter().zip(key_stream).map(|(byte, key)| byte ^ key));
    }
    output
}

fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

/// 只用 Raw 块的 Zstandard 帧（RFC 8878）。日志只有几百字节，压缩收益可以忽略，
/// 也不必依赖压缩库的输出细节
pub(crate) fn zstd_raw_frame(input: &[u8]) -> Vec<u8> {
    let blocks = chunks(input, ZSTD_MAX_BLOCK_SIZE);
    let mut out = Vec::with_capacity(9 + blocks.iter().map(|block| 3 + block.len()).sum::<usize>());
    out.extend_from_slice(&ZSTD_MAGIC.to_le_bytes());
    // Single_Segment 置位且内容大小占 4 字节：不需要窗口描述符
    out.push(0xA0);
    out.extend_from_slice(&(input.len() as u32).to_le_bytes());
    let last_index = blocks.len() - 1;
    for (index, block) in blocks.iter().enumerate() {
        let header = u32::from(index == last_index) | ((block.len() as u32) << 3);
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend_from_slice(block);
    }
    out
}

/// 空输入也返回一个空块：Zstd 帧至少要有一个块，NCBL 也至少要有一帧
fn chunks(bytes: &[u8], size: usize) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return vec![&[]];
    }
    bytes.chunks(size).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    // 样本由独立的 Python 实现生成（ChaCha20 用 cryptography 库，Zstd 帧用 zstandard 库解压确认），
    // 与 Android NeteaseClientLogCipherTest 共用
    fn fixed_entropy(base_sequence: u16) -> ClientLogEntropy {
        ClientLogEntropy {
            key: std::array::from_fn(|index| 0xB0 + index as u8),
            uuid: std::array::from_fn(|index| 0x10 + index as u8),
            base_sequence,
        }
    }

    const META: &[u8] = br#"{"MUSIC_U":"token","os":"pc"}"#;

    #[test]
    fn chacha20_matches_the_rfc_8439_encryption_example() {
        let plaintext =
            b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip \
for the future, sunscreen would be it.";
        let key = std::array::from_fn(|index| index as u8);
        let nonce = hex::decode("000000000000004a00000000").unwrap();

        let cipher = chacha20(&key, 1, nonce.as_slice().try_into().unwrap(), plaintext);

        assert_eq!(
            hex::encode(cipher),
            "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0bf91b65c5524733ab8f593dabcd62b357\
1639d624e65152ab8f530c359f0861d807ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab7793736\
5af90bbf74a35be6b40b8eedf2785e42874d"
        );
    }

    #[test]
    fn small_log_matches_the_independent_reference_byte_for_byte() {
        let body = "1700000000\u{1}_plv\u{1}{\"id\":\"186016\"}".as_bytes();

        let encoded = encode(META, body, &fixed_entropy(0x1234)).unwrap();

        assert_eq!(
            hex::encode(encoded),
            "4e43424c030000006700101112131415161718191a1b1c1d1e1f8238dfd506a64b25dc872decedbb447490dce212e2ef\
46ebb6c04ee5d3ba1fa634120000341200003100000043431d004368db6703e23931643487b5fb8b956d298eec593ab0\
8242d0de76b3942b00341200006ee8edbc902a0296698d9f4bbc210ac9dcc279070781ad55a42ff615569d34858a5e00\
a91e916173adb484"
        );
    }

    #[test]
    fn body_larger_than_one_frame_is_split_and_sequenced_like_the_reference() {
        let body: Vec<u8> = (0..0x8000 + 100)
            .map(|index| ((index * 7) & 0xff) as u8)
            .collect();

        let encoded = encode(META, &body, &fixed_entropy(0xffff)).unwrap();

        assert_eq!(encoded.len(), 32995);
        assert_eq!(
            u32::from_le_bytes(encoded[58..62].try_into().unwrap()),
            0xffff
        );
        assert_eq!(
            u32::from_le_bytes(encoded[62..66].try_into().unwrap()),
            0x10000
        );
        assert_eq!(
            hex::encode(Sha256::digest(&encoded)),
            "26e4235856ab3ffbe2100b0307b592461f73ddfc8befe98757dce039562467da"
        );
    }

    #[test]
    fn key_wrap_clamps_the_leading_byte_below_the_modulus() {
        let mut clamped = fixed_entropy(0).key;
        clamped[0] = 0xA2;

        assert_eq!(
            hex::encode(wrap_key(&clamped)),
            "8238dfd506a64b25dc872decedbb447490dce212e2ef46ebb6c04ee5d3ba1fa6"
        );
    }

    #[test]
    fn empty_body_still_produces_a_valid_zstd_frame_with_one_last_raw_block() {
        assert_eq!(hex::encode(zstd_raw_frame(&[])), "28b52ffda000000000010000");
    }

    #[test]
    fn zstd_raw_frame_splits_at_the_128_kib_block_limit() {
        let input: Vec<u8> = (0..128 * 1024 + 1).map(|index| index as u8).collect();

        let frame = zstd_raw_frame(&input);

        let read_u24 = |offset: usize| {
            u32::from_le_bytes([frame[offset], frame[offset + 1], frame[offset + 2], 0])
        };
        assert_eq!(frame.len(), 9 + 3 + 128 * 1024 + 3 + 1);
        // 第一块不是最后一块：Last_Block 位为 0，大小为 128 KiB
        assert_eq!(read_u24(9), (128 * 1024) << 3);
        assert_eq!(read_u24(9 + 3 + 128 * 1024), 1 | (1 << 3));
        assert_eq!(frame.last(), input.last());
    }

    #[test]
    fn random_entropy_sets_uuid_version_and_variant_bits() {
        let entropy = ClientLogEntropy::random();

        assert_eq!(entropy.uuid[6] & 0xf0, 0x40);
        assert_eq!(entropy.uuid[8] & 0xc0, 0x80);
    }

    #[test]
    fn oversized_bodies_are_rejected_instead_of_truncated() {
        assert!(encode(META, &vec![0; MAX_BODY_SIZE + 1], &fixed_entropy(0)).is_err());
    }
}
