//! 编译原生 DSP 引擎与 FFmpeg 运行时加载垫片；静态库随本 crate 链接进宿主

use std::collections::HashMap;
use std::env;
use std::fmt::Write;
use std::path::{Path, PathBuf};

fn main() {
    require_static_crt_on_msvc();
    build_ffmpeg_shim();
    let core = shared_core();
    let params_check = generate_dsp_params(&core);
    build_native_dsp(&core, &params_check);
}

/// cc 按 crt-static 决定用 /MT 还是 /MD。/MD 编出的 C++ 会让 exe 依赖系统里的 MSVCP140.dll，
/// 用户没装或装了旧版 VC++ 运行库时程序直接打不开，所以 MSVC 构建必须静态链接运行库
fn require_static_crt_on_msvc() {
    let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|target_env| target_env == "msvc");
    let crt_static = env::var("CARGO_CFG_TARGET_FEATURE")
        .is_ok_and(|features| features.split(',').any(|feature| feature == "crt-static"));
    if msvc && !crt_static {
        panic!(
            "MSVC builds must link the C runtime statically (-C target-feature=+crt-static). \
             The repository's .cargo/config.toml sets it; a RUSTFLAGS environment variable \
             overrides that file, so add the flag there too."
        );
    }
}

/// 编译 FFmpeg 运行时加载垫片：只依赖仓库里固定版本的头文件，不需要构建机上装 FFmpeg
fn build_ffmpeg_shim() {
    println!("cargo:rerun-if-changed=native/ffmpeg/neri_ffmpeg.cpp");
    println!("cargo:rerun-if-changed=native/ffmpeg/include");
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let include = Path::new(&manifest_dir).join("native/ffmpeg/include");
    let mut build = cc::Build::new();
    build.cpp(true).file("native/ffmpeg/neri_ffmpeg.cpp");
    // cc 默认开 /W4 或 -Wall -Wextra；FFmpeg 头文件按外部头处理，告警只针对垫片自己的代码
    if build.get_compiler().is_like_msvc() {
        disable_constexpr_mutex(&mut build);
        build
            .flag("/std:c++17")
            .flag("/utf-8")
            .flag("/external:W0")
            .flag(format!("/external:I{}", include.display()));
    } else {
        build
            .flag("-std=c++17")
            .flag("-isystem")
            .flag(include.display().to_string());
    }
    build.compile("neri_ffmpeg");
    if env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux") {
        println!("cargo:rustc-link-lib=dl");
    }
}

/// 音效引擎与手机端共用，源码在 NeriPlayer-Core；这里只有给 Rust 用的 C 接口。
/// 电脑上不提供模组的效果链（neri_dsp_chain），不编进来
fn build_native_dsp(core: &Path, params_check: &Path) {
    println!("cargo:rerun-if-changed=native/dsp");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .include(core)
        .include(core.join("tests"))
        .file(params_check)
        .file("native/dsp/neri_dsp_bridge.cpp")
        .file("native/dsp/tests/host_test_bridge.cpp");
    for source in [
        "engine",
        "primitives",
        "filter_stages",
        "space_stages",
        "dynamics_stages",
    ] {
        build.file(core.join(format!("dsp/neri_dsp_{source}.cpp")));
    }
    if build.get_compiler().is_like_msvc() {
        disable_constexpr_mutex(&mut build);
        build.flag("/std:c++17").flag("/utf-8").flag("/EHsc");
    } else {
        build.flag("-std=c++17");
    }
    build.compile("neri_dsp");
}

/// 参数按下标平铺成一个数组传给 C++，下标只在头文件里写一次，这里转成 Rust 常量。
/// 值只有加法、乘法和前面出现过的名字；枚举没写值时比上一项大一。
/// 返回一份 C++ 文件，里面让编译器逐个核对这里算出来的值
fn generate_dsp_params(core: &Path) -> PathBuf {
    let header = std::fs::read_to_string(core.join("dsp/neri_dsp_params.h")).expect("params");
    let mut values = HashMap::<&str, usize>::new();
    let mut next = 0;
    let mut output = String::new();
    let mut check = String::from("#include \"dsp/neri_dsp_params.h\"\n");
    for line in header.lines() {
        let line = line.split("//").next().unwrap_or_default().trim();
        let line = line.strip_prefix("constexpr int ").unwrap_or(line);
        let line = line.trim_end_matches([',', ';']);
        let (name, value) = match line.split_once(" = ") {
            Some((name, value)) => (name, Some(value)),
            None => (line, None),
        };
        let word = |name: &str| name.chars().all(|letter| letter.is_ascii_alphanumeric());
        if !name.starts_with('k') || !word(name) {
            continue;
        }
        let number = value.map_or(next, |sum| {
            let factor = |name: &str| name.parse().unwrap_or_else(|_| values[name]);
            sum.split(" + ")
                .map(|product| product.split(" * ").map(factor).product::<usize>())
                .sum()
        });
        values.insert(name, number);
        next = number + 1;
        writeln!(
            output,
            "pub const {}: usize = {number};",
            constant_name(name)
        )
        .unwrap();
        writeln!(check, "static_assert(neri::dsp::{name} == {number});").unwrap();
    }
    assert!(
        values.contains_key("kParamCount"),
        "neri_dsp_params.h was not understood"
    );
    let target = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(target.join("dsp_params.rs"), output).expect("write dsp_params.rs");
    let check_file = target.join("dsp_params_check.cpp");
    std::fs::write(&check_file, check).expect("write dsp_params_check.cpp");
    check_file
}

/// `kGraphicEqGain0` 变成 `GRAPHIC_EQ_GAIN_0`
fn constant_name(name: &str) -> String {
    let mut result = String::new();
    for letter in name.trim_start_matches('k').chars() {
        if !letter.is_ascii_lowercase() && !result.is_empty() {
            result.push('_');
        }
        result.push(letter.to_ascii_uppercase());
    }
    result
}

fn shared_core() -> PathBuf {
    println!("cargo:rerun-if-env-changed=NERI_CORE_DIR");
    let root = env::var_os("NERI_CORE_DIR").expect("NERI_CORE_DIR is set by .cargo/config.toml");
    let native = Path::new(&root).join("native");
    if !native.join("dsp").is_dir() {
        panic!("vendor/NeriPlayer-Core is empty, run: git submodule update --init --recursive");
    }
    println!("cargo:rerun-if-changed={}", native.display());
    native
}

/// VS 2022 17.10 起 std::mutex 的构造函数改成 constexpr，不再调用运行库初始化；
/// 用户机器上的 MSVCP140.dll 早于 14.40 时，第一次 lock 就会访问违例（0xc0000005）。
/// 现在标准库静态链接、与头文件同版本，已不受影响；保留旧构造方式，免得以后改回动态链接时再踩一次。
fn disable_constexpr_mutex(build: &mut cc::Build) {
    build.define("_DISABLE_CONSTEXPR_MUTEX_CONSTRUCTOR", None);
}
