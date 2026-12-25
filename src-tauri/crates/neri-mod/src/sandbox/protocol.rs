//! 应用和隔离进程之间的管道。每一帧是长度、JSON 头和正文：
//! 正文可能有几兆，单独放在后面，不必再转义一遍

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::engine::Failure;

/// 一条消息最多这么长。汉字在 UTF-8 里是三个字节，脚本那边按字数限制在 8 MB
const MAX_FRAME_BYTES: u32 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub(crate) enum ToChild {
    /// 正文是 `IsolateBoot`
    Start {
        session: u64,
    },
    Deliver {
        session: u64,
        kind: String,
    },
    Stop {
        session: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub(crate) enum ToHost {
    Ready,
    Message {
        session: u64,
        method: String,
        empty: bool,
    },
    Fault {
        session: u64,
        failure: Failure,
    },
    /// 开始或结束执行代码。进程整个没了的时候，靠它知道是谁
    Turn {
        session: u64,
        running: bool,
    },
    /// 超过硬上限还停不下来，进程马上要自己结束
    Stuck {
        session: u64,
    },
    Gone {
        session: u64,
    },
}

pub(crate) fn write_frame<H: Serialize>(
    output: &mut impl Write,
    head: &H,
    body: &str,
) -> io::Result<()> {
    let head = serde_json::to_vec(head)?;
    let mut frame = Vec::with_capacity(8 + head.len() + body.len());
    frame.extend_from_slice(&(head.len() as u32).to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&head);
    frame.extend_from_slice(body.as_bytes());
    output.write_all(&frame)?;
    output.flush()
}

/// 对面关掉了管道时返回空
pub(crate) fn read_frame<H: DeserializeOwned>(
    input: &mut impl Read,
) -> io::Result<Option<(H, String)>> {
    let mut sizes = [0; 8];
    match input.read_exact(&mut sizes) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let size =
        |at: usize| u32::from_le_bytes([sizes[at], sizes[at + 1], sizes[at + 2], sizes[at + 3]]);
    let (head, body) = (size(0), size(4));
    if head > MAX_FRAME_BYTES || body > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame is too large",
        ));
    }
    let mut head = vec![0; head as usize];
    input.read_exact(&mut head)?;
    let mut text = vec![0; body as usize];
    input.read_exact(&mut text)?;
    let text = String::from_utf8(text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(Some((serde_json::from_slice(&head)?, text)))
}
