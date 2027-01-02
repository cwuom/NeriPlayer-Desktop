//! 启动一个模组要交给隔离环境的东西：运行库、模组自己的代码，和它一开始就要知道的事

use serde::Serialize;

use crate::isolate::{IsolateBoot, IsolateScript, MINIMUM_INTERVAL_MS};
use crate::manifest::{ModKind, API_LEVEL};
use crate::pack::{ModCode, Words, ENTRY};
use crate::runtime::json::Fields;
use crate::runtime::CallError;
use crate::store::InstalledMod;

macro_rules! scripts {
    ($($file:literal),*) => {
        &[$((concat!("neri:", $file), include_str!(concat!(env!("NERI_CORE_DIR"), "/mod/assets/mod/", $file)))),*]
    };
}

const MOD_RUNTIME: &[(&str, &str)] = scripts![
    "core.js",
    "web.js",
    "pages.js",
    "surfaces.js",
    "source.js",
    "neri.js"
];
const LX_RUNTIME: &[(&str, &str)] = scripts!["core.js", "web.js", "lx.js"];

/// 手机上有而电脑上没有的能力，`neri.has` 会说没有，脚本照着它自己的办法走
const ABSENT: &[&str] = &[
    "ui.vibrate",
    "gesture",
    "server",
    "power.changed",
    "audio.listen",
    "audio.chain",
    "audio.gain",
    "audio.peak",
    "audio.lowshelf",
    "audio.highshelf",
    "audio.lowpass",
    "audio.highpass",
    "audio.bandpass",
    "audio.notch",
    "audio.delay",
    "audio.chorus",
    "audio.reverb",
    "audio.compressor",
    "audio.limiter",
    "audio.saturation",
    "audio.tremolo",
    "audio.width",
    "audio.balance",
    "audio.pan",
    "audio.channels",
    "audio.crossfeed",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Boot<'a> {
    host_api: u32,
    api: u32,
    app_version: &'a str,
    language: &'a str,
    started_at: i64,
    minimum_interval: u64,
    absent: &'a [&'a str],
    #[serde(rename = "mod")]
    identity: Identity<'a>,
    settings: Fields,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    words: Option<Words>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<ScriptInfo<'a>>,
}

#[derive(Serialize)]
struct Identity<'a> {
    id: &'a str,
    name: &'a str,
    version: &'a str,
}

/// 洛雪脚本在 `lx.currentScriptInfo` 里读到的
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScriptInfo<'a> {
    name: &'a str,
    description: &'a str,
    version: &'a str,
    author: &'a str,
    homepage: &'a str,
    raw_script: &'a str,
}

pub(super) fn boot(
    installed: &InstalledMod,
    code: &dyn ModCode,
    settings: Fields,
    app_version: &str,
    language: &str,
    started_at: i64,
) -> Result<IsolateBoot, CallError> {
    let manifest = &installed.manifest;
    let is_lx = manifest.kind == ModKind::Lx;
    let script = code.script()?;
    let words = if code.is_package() {
        let words = code.words(language);
        Some(words.map_err(|error| CallError::new(error.to_string()))?)
    } else {
        None
    };
    let boot = Boot {
        host_api: API_LEVEL,
        api: manifest.api,
        app_version,
        language,
        started_at,
        minimum_interval: MINIMUM_INTERVAL_MS,
        absent: ABSENT,
        identity: Identity {
            id: &manifest.id,
            name: &manifest.name,
            version: &manifest.version,
        },
        settings,
        files: code.is_package().then_some(installed.files.as_slice()),
        words,
        script: is_lx.then_some(ScriptInfo {
            name: &manifest.name,
            description: &manifest.description,
            version: &manifest.version,
            author: &manifest.author,
            homepage: &manifest.homepage,
            raw_script: &script,
        }),
    };
    let boot = serde_json::to_string(&boot).map_err(|error| CallError::new(error.to_string()))?;
    let runtime = if is_lx { LX_RUNTIME } else { MOD_RUNTIME };
    let mut scripts: Vec<IsolateScript> = runtime
        .iter()
        .map(|(file, source)| IsolateScript {
            file: (*file).to_owned(),
            source: (*source).to_owned(),
        })
        .collect();
    scripts.push(IsolateScript {
        file: ENTRY.to_owned(),
        source: script,
    });
    // 洛雪脚本不是模块，按模块执行会多出严格模式，有些就跑不起来了
    let files = if is_lx { None } else { code.importable()? };
    Ok(IsolateBoot {
        boot,
        scripts,
        files,
    })
}
