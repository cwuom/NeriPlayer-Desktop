//! 随应用附带的模组，和手机端是同一份脚本，在 NeriPlayer-Core

/// 洛雪脚本的总开关，自己不运行代码
pub const LX_HOST: &str = "neri.lx";
/// 节日外观，第一次默认打开
pub(crate) const FESTIVAL: &str = "neri.festival";
/// 应用给自带模组的权限不用再问，不能让外来的文件用这样的标识
pub(crate) const RESERVED_PREFIX: &str = "neri.";

macro_rules! bundled {
    ($($id:literal => $file:literal),* $(,)?) => {
        const SCRIPTS: &[(&str, &str)] = &[
            $(($id, include_str!(concat!(env!("NERI_CORE_DIR"), "/mod/assets/mod/bundled/", $file)))),*
        ];
    };
}

bundled! {
    "neri.lx" => "neri.lx.js",
    "neri.festival" => "neri.festival.js",
    "neri.aurora" => "neri.aurora.js",
    "neri.starfield" => "neri.starfield.js",
    "neri.snow" => "neri.snow.js",
    "neri.rain" => "neri.rain.js",
    "neri.sakura" => "neri.sakura.js",
    "neri.fireflies" => "neri.fireflies.js",
    "neri.fireworks" => "neri.fireworks.js",
    "neri.sky-lanterns" => "neri.sky-lanterns.js",
    "neri.cover-ripple" => "neri.cover-ripple.js",
}

pub(crate) fn ids() -> impl Iterator<Item = &'static str> {
    SCRIPTS.iter().map(|(id, _)| *id)
}

pub(crate) fn script(id: &str) -> Option<&'static str> {
    SCRIPTS
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, script)| *script)
}
