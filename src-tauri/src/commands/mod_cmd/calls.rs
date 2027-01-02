use std::collections::{HashMap, HashSet};
use std::time::Duration;

use neri_mod::CallError;
use neri_platform::api::mod_media;
use serde::Deserialize;

use url::Url;

use super::{mods, parsed, system, ModResult};
use crate::commands::external_cmd::open_web_page;

/// 界面做不到时的说明，脚本里读到的就是它
#[derive(Deserialize)]
pub struct Refusal {
    message: String,
    code: Option<String>,
}

/// `waiting` 表示界面上有人在等结果
#[tauri::command]
pub async fn mod_call(
    mod_id: String,
    method: String,
    input: String,
    timeout_ms: u64,
    waiting: bool,
) -> ModResult<String> {
    let input = parsed(input)?;
    let timeout = Duration::from_millis(timeout_ms);
    let answer = mods()?
        .call(&mod_id, &method, &input, timeout, waiting)
        .await?;
    Ok(answer.get().to_owned())
}

/// 用户点了模组的东西，最多等五分钟
#[tauri::command]
pub async fn mod_tapped(mod_id: String, method: String, input: String) -> ModResult<String> {
    let input = parsed(input)?;
    let answer = mods()?.tapped(&mod_id, &method, &input).await?;
    Ok(answer.get().to_owned())
}

/// 通知订阅了的模组，不等它们处理
#[tauri::command]
pub fn mod_emit(hook: String, value: String) -> ModResult<()> {
    let value = parsed(value)?;
    mods()?.emit(&hook, value);
    Ok(())
}

/// 模组读好了，应用也用起来了。页面收进托盘后会重建、会再说一遍，只有每次启动的第一遍算数
#[tauri::command]
pub fn mod_report_start() -> ModResult<()> {
    mods()?.report_start();
    Ok(())
}

/// 只告诉一个模组，它没在运行就算了
#[tauri::command]
pub fn mod_tell(mod_id: String, name: String, value: String) -> ModResult<()> {
    let value = parsed(value)?;
    mods()?.tell(&mod_id, &name, &value);
    Ok(())
}

/// 界面关掉了这个模组开着的窗口或页面
#[tauri::command]
pub fn mod_abandon(mod_id: String) -> ModResult<()> {
    mods()?.abandon(&mod_id);
    Ok(())
}

/// 正在放的歌、开着的页面是这些模组的，它们不能因为闲置被关掉
#[tauri::command]
pub fn mod_set_busy(mod_ids: HashSet<String>) -> ModResult<()> {
    mods()?.set_busy(mod_ids);
    Ok(())
}

/// 界面对一次请求的回答，`value` 和 `refusal` 只有一个
#[tauri::command]
pub fn mod_answer(id: u64, value: Option<String>, refusal: Option<Refusal>) -> ModResult<()> {
    let answer = match refusal {
        Some(refusal) => Err(CallError {
            message: refusal.message,
            code: refusal.code,
            at: None,
        }),
        None => parsed(value.unwrap_or_else(|| "null".to_owned())),
    };
    system()?.bridge.answer(id, answer);
    Ok(())
}

const MAX_ADDRESS_CHARS: usize = 2048;

/// 在系统浏览器里打开模组给的网页。界面已经把完整地址给用户看过，他点了打开才会走到这里
#[tauri::command]
pub fn mod_open_page(url: String) -> ModResult<()> {
    let page = web_page(&url).ok_or_else(|| CallError::new("only web pages can be opened"))?;
    open_web_page(&page).map_err(|error| CallError::new(error.to_string()))
}

fn web_page(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let plain = url.username().is_empty() && url.password().is_none();
    let web = matches!(url.scheme(), "http" | "https") && url.has_host();
    (address.len() <= MAX_ADDRESS_CHARS && web && plain).then_some(url)
}

/// 模组给出的歌曲文件和封面地址，只留下它能访问的，写上归它管和要带的请求头。
/// 播放、下载和显示时按这个标记走它自己的联网范围
#[tauri::command]
pub fn mod_mark_media(
    mod_id: String,
    urls: Vec<String>,
    headers: HashMap<String, String>,
) -> ModResult<Vec<String>> {
    let mods = mods()?;
    let allowed = urls.iter().filter(|url| mods.allows_url(&mod_id, url));
    Ok(allowed
        .map(|url| mod_media::mark(url, &mod_id, &headers))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_are_opened() {
        assert!(web_page("https://a.example/x?y=1").is_some());
        assert!(web_page("http://192.168.1.2/").is_some());
        for address in [
            "file:///etc/hosts",
            "javascript:alert(1)",
            "https://user:secret@a.example/",
            "a.example",
        ] {
            assert!(web_page(address).is_none(), "{address}");
        }
        let long = format!("https://a.example/{}", "x".repeat(MAX_ADDRESS_CHARS));
        assert!(web_page(&long).is_none());
    }
}
