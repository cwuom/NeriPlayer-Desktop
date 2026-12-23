//! 推理运行库：随包的动态库，第一次载入模型时才加载
//!
//! 库由 `scripts/neural/build-runtime.sh` 构建，接口见 `native/runtime/neri_neural.h`。

use std::ffi::{c_char, CString};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;

/// 覆盖默认搜索路径的目录（开发、测试时使用）
pub const NEURAL_DIR_ENV: &str = "NERI_NEURAL_DIR";
/// 与 `neri_neural.h` 的 `NERI_NEURAL_ABI` 一致
const ABI: u32 = 1;
const ERROR_CAPACITY: usize = 512;

#[cfg(target_os = "windows")]
const LIBRARY_NAME: &str = "neri_neural.dll";
#[cfg(target_os = "macos")]
const LIBRARY_NAME: &str = "libneri_neural.dylib";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const LIBRARY_NAME: &str = "libneri_neural.so";

#[repr(C)]
struct RawModel {
    _opaque: [u8; 0],
}

type AbiFn = unsafe extern "C" fn() -> u32;
type OpenFn = unsafe extern "C" fn(*const c_char, u32, *mut c_char, usize) -> *mut RawModel;
type LenFn = unsafe extern "C" fn(*const RawModel) -> usize;
type InputFn = unsafe extern "C" fn(*mut RawModel) -> *mut f32;
type RunFn = unsafe extern "C" fn(*mut RawModel, *mut c_char, usize) -> *const f32;
type CloseFn = unsafe extern "C" fn(*mut RawModel);

struct Runtime {
    open: OpenFn,
    input_len: LenFn,
    output_len: LenFn,
    input: InputFn,
    run: RunFn,
    close: CloseFn,
    /// 函数指针指向它，进程结束前不能卸载
    _library: libloading::Library,
}

static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();
static BUNDLED: OnceLock<Bundled> = OnceLock::new();

/// 应用告诉加载器的随附运行库位置
#[derive(PartialEq)]
enum Bundled {
    Directory(PathBuf),
    /// 随附的文件不完整或新旧混杂，不能加载
    Disabled,
}

/// 安装包里随附运行库的目录（应用资源目录下的 `neural/`），要在第一次载入模型前设置
pub fn set_bundled_directory(directory: PathBuf) {
    set_bundled(Bundled::Directory(directory));
}

/// 不加载随附的运行库，可执行文件旁边的也不找，要在第一次载入模型前调用；
/// 环境变量指定的目录不受影响
pub fn disable_bundled() {
    set_bundled(Bundled::Disabled);
}

fn set_bundled(bundled: Bundled) {
    if BUNDLED.set(bundled).is_err() {
        log::warn!(target: "neural", "runtime directory was already set");
    }
}

/// 这个安装包有没有带运行库，不会为此加载；加载过一次而且失败了，也算没有
pub fn is_usable() -> bool {
    if let Some(loaded) = RUNTIME.get() {
        return loaded.is_ok();
    }
    candidate_directories(BUNDLED.get())
        .iter()
        .any(|directory| directory.join(LIBRARY_NAME).is_file())
}

/// 运行库能不能用；第一次调用时加载
pub fn ensure_available() -> Result<(), String> {
    runtime().map(|_| ())
}

fn runtime() -> Result<&'static Runtime, String> {
    RUNTIME
        .get_or_init(|| {
            let result = load_first(&candidate_directories(BUNDLED.get()));
            if let Err(reason) = &result {
                log::warn!(target: "neural", "inference runtime is unavailable: {reason}");
            }
            result
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn load_first(directories: &[PathBuf]) -> Result<Runtime, String> {
    let mut failures = Vec::new();
    for path in directories
        .iter()
        .map(|directory| directory.join(LIBRARY_NAME))
    {
        if !path.is_file() {
            continue;
        }
        match load(&path) {
            Ok(runtime) => {
                log::info!(target: "neural", "inference runtime loaded from {}", path.display());
                return Ok(runtime);
            }
            Err(reason) => failures.push(format!("{}: {reason}", path.display())),
        }
    }
    if failures.is_empty() {
        failures.push(format!("{LIBRARY_NAME} was not found"));
    }
    Err(failures.join("; "))
}

fn load(path: &Path) -> Result<Runtime, String> {
    // SAFETY: 库是随包分发或开发者自己构建的，加载时没有副作用；符号签名由 ABI 版本保证
    unsafe {
        let library = libloading::Library::new(path).map_err(|error| error.to_string())?;
        let abi = symbol::<AbiFn>(&library, b"neri_neural_abi\0")?();
        if abi != ABI {
            return Err(format!("unsupported runtime ABI {abi}, expected {ABI}"));
        }
        Ok(Runtime {
            open: symbol(&library, b"neri_neural_open\0")?,
            input_len: symbol(&library, b"neri_neural_input_len\0")?,
            output_len: symbol(&library, b"neri_neural_output_len\0")?,
            input: symbol(&library, b"neri_neural_input\0")?,
            run: symbol(&library, b"neri_neural_run\0")?,
            close: symbol(&library, b"neri_neural_close\0")?,
            _library: library,
        })
    }
}

unsafe fn symbol<T: Copy>(library: &libloading::Library, name: &[u8]) -> Result<T, String> {
    library
        .get::<T>(name)
        .map(|symbol| *symbol)
        .map_err(|error| error.to_string())
}

fn candidate_directories(bundled: Option<&Bundled>) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    directories.extend(std::env::var_os(NEURAL_DIR_ENV).map(PathBuf::from));
    if let Some(Bundled::Directory(directory)) = bundled {
        directories.push(directory.clone());
    }
    if let Some(executable_dir) = std::env::current_exe()
        .ok()
        .filter(|_| bundled != Some(&Bundled::Disabled))
        .and_then(|path| path.parent().map(Path::to_path_buf))
    {
        directories.push(executable_dir.join("neural"));
        directories.push(executable_dir.clone());
        if cfg!(target_os = "macos") {
            // 安装包把动态库放进 Frameworks，签名应用时一并签名
            directories.push(executable_dir.join("../Frameworks"));
        }
    }
    if cfg!(debug_assertions) {
        // scripts/neural/build-runtime.sh 的输出目录
        let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        directories.push(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../.cache/neural-build")
                .join(platform),
        );
    }
    directories
}

/// 一个载入好的模型：写满 [`Model::input`]，再调用 [`Model::run`]
pub struct Model {
    runtime: &'static Runtime,
    raw: NonNull<RawModel>,
}

// SAFETY: 模型没有线程亲和性；所有使用都要 &mut，不会有两个线程同时进来
unsafe impl Send for Model {}

impl Model {
    /// `threads` 含调用线程本身；文件只映射进内存，运行期间不能被改写
    pub fn open(path: &Path, threads: usize) -> Result<Self, String> {
        let runtime = runtime()?;
        let encoded = path
            .to_str()
            .and_then(|text| CString::new(text).ok())
            .ok_or_else(|| format!("unsupported model path: {}", path.display()))?;
        let threads = u32::try_from(threads.max(1)).unwrap_or(1);
        let mut error = [0u8; ERROR_CAPACITY];
        // SAFETY: 路径以 NUL 结尾，错误缓冲的长度如实传入
        let raw = unsafe {
            (runtime.open)(
                encoded.as_ptr(),
                threads,
                error.as_mut_ptr().cast(),
                error.len(),
            )
        };
        NonNull::new(raw)
            .map(|raw| Self { runtime, raw })
            .ok_or_else(|| message(&error))
    }

    pub fn input_len(&self) -> usize {
        // SAFETY: raw 在 self 存活期间有效
        unsafe { (self.runtime.input_len)(self.raw.as_ptr()) }
    }

    pub fn output_len(&self) -> usize {
        // SAFETY: 同上
        unsafe { (self.runtime.output_len)(self.raw.as_ptr()) }
    }

    pub fn input(&mut self) -> &mut [f32] {
        let len = self.input_len();
        // SAFETY: 运行库保证返回的缓冲有 input_len 个已初始化的 f32，由 &mut self 独占
        unsafe { std::slice::from_raw_parts_mut((self.runtime.input)(self.raw.as_ptr()), len) }
    }

    /// 输出在下一次写输入或推理之前有效
    pub fn run(&mut self) -> Result<&[f32], String> {
        let mut error = [0u8; ERROR_CAPACITY];
        // SAFETY: 错误缓冲的长度如实传入；成功时输出有 output_len 个 f32，借用期间不能再次推理
        unsafe {
            let output =
                (self.runtime.run)(self.raw.as_ptr(), error.as_mut_ptr().cast(), error.len());
            if output.is_null() {
                return Err(message(&error));
            }
            Ok(std::slice::from_raw_parts(output, self.output_len()))
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: raw 只在这里释放一次
        unsafe { (self.runtime.close)(self.raw.as_ptr()) }
    }
}

fn message(buffer: &[u8]) -> String {
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    if end == 0 {
        return "the inference runtime reported no reason".into();
    }
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_library_is_reported_by_name() {
        let directory = tempfile::tempdir().unwrap();
        let error = load_first(&[directory.path().to_path_buf()]).err().unwrap();
        assert!(error.contains(LIBRARY_NAME), "{error}");
    }

    #[test]
    fn a_file_that_is_not_a_library_is_reported_with_its_path() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(LIBRARY_NAME), b"not a library").unwrap();
        let error = load_first(&[directory.path().to_path_buf()]).err().unwrap();
        assert!(
            error.contains(&directory.path().display().to_string()),
            "{error}"
        );
    }

    #[test]
    fn a_disabled_bundle_is_not_looked_for_next_to_the_executable() {
        let executable = std::env::current_exe().unwrap();
        let beside = executable.parent().unwrap();
        let given = PathBuf::from("/resources/neural");
        let found = |bundled: Option<&Bundled>| {
            candidate_directories(bundled)
                .iter()
                .any(|directory| directory.starts_with(beside) || *directory == given)
        };
        assert!(found(None));
        assert!(found(Some(&Bundled::Directory(given.clone()))));
        assert!(!found(Some(&Bundled::Disabled)));
    }

    #[test]
    fn error_text_stops_at_the_terminator() {
        assert_eq!(message(b"broken\0garbage"), "broken");
        assert_eq!(message(b"\0"), "the inference runtime reported no reason");
    }
}
