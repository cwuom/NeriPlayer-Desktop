//! 脚本在一个单独的进程里执行，全部模组共用它。它卡死或崩溃时只影响模组，正在放的歌不受影响；
//! 没有模组在运行时这个进程也不存在

mod child;
mod lockdown;
mod protocol;

use std::collections::HashSet;
use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

use parking_lot::Mutex;

pub use child::run_sandbox;
use protocol::{read_frame, write_frame, ToChild, ToHost};

use crate::engine::Failure;
use crate::isolate::IsolateBoot;

/// 主程序带着它启动时应当只调用 [`run_sandbox`]，在做任何别的事情之前
pub const SANDBOX_ARGUMENT: &str = "--neri-mod-sandbox";

/// 隔离进程说的话，按到达的先后在同一条线程上调用
pub(crate) trait SandboxEvents: Send + Sync {
    fn message(&self, session: u64, method: &str, payload: Option<&str>);
    fn fault(&self, session: u64, failure: Failure, message: &str);
    /// 进程没了。`suspects` 是那一刻正在执行代码的，卡死时只有卡住的那一个
    fn died(&self, suspects: Vec<u64>);
}

/// 怎样得到一对管道。测试里在同一个进程内连起来
pub(crate) trait Launcher: Send + Sync {
    fn launch(&self) -> std::io::Result<Connection>;
}

pub(crate) struct Connection {
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
    process: Option<Child>,
}

/// 用应用自己的可执行文件再启动一个进程
pub struct ProcessLauncher {
    program: PathBuf,
}

impl ProcessLauncher {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }
}

impl Launcher for ProcessLauncher {
    fn launch(&self) -> std::io::Result<Connection> {
        let mut command = Command::new(&self.program);
        command
            .arg(SANDBOX_ARGUMENT)
            // 应用的环境变量里可能有代理的账号密码，它用不着
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for name in ["SystemRoot", "PATH", "LD_LIBRARY_PATH", "TEMP", "TZ"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let mut process = command.spawn()?;
        let missing = || std::io::Error::other("the script process has no pipes");
        let output = process.stdin.take().ok_or_else(missing)?;
        let input = process.stdout.take().ok_or_else(missing)?;
        Ok(Connection {
            input: Box::new(input),
            output: Box::new(output),
            process: Some(process),
        })
    }
}

/// 应用这一头。发送交给单独的线程，管道满了也不会拖住调用它的人
pub(crate) struct Sandbox {
    frames: Sender<(ToChild, String)>,
    process: Arc<Mutex<Option<Child>>>,
}

impl Sandbox {
    pub(crate) fn connect(
        launcher: &dyn Launcher,
        events: Arc<dyn SandboxEvents>,
    ) -> std::io::Result<Self> {
        let Connection {
            input,
            mut output,
            process,
        } = launcher.launch()?;
        let process = Arc::new(Mutex::new(process));
        let (frames, waiting) = channel::<(ToChild, String)>();
        std::thread::Builder::new()
            .name("neri-mod-send".into())
            .spawn(move || {
                for (head, body) in waiting {
                    if write_frame(&mut output, &head, &body).is_err() {
                        break;
                    }
                }
            })?;
        let owner = process.clone();
        std::thread::Builder::new()
            .name("neri-mod-receive".into())
            .spawn(move || {
                let suspects = receive(input, &*events);
                if let Some(mut process) = owner.lock().take() {
                    // 读不下去了但进程还在的话，它已经没有用了
                    let _ = process.kill();
                    let _ = process.wait();
                }
                events.died(suspects);
            })?;
        Ok(Self { frames, process })
    }

    pub(crate) fn start(&self, session: u64, boot: &IsolateBoot) -> std::io::Result<()> {
        self.send(ToChild::Start { session }, serde_json::to_string(boot)?);
        Ok(())
    }

    pub(crate) fn deliver(&self, session: u64, kind: &str, payload: String) {
        let kind = kind.to_owned();
        self.send(ToChild::Deliver { session, kind }, payload);
    }

    pub(crate) fn stop(&self, session: u64) {
        self.send(ToChild::Stop { session }, String::new());
    }

    fn send(&self, head: ToChild, body: String) {
        let _ = self.frames.send((head, body));
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // 管道关掉以后它会自己结束，正在执行的那一轮不等了
        if let Some(process) = self.process.lock().as_mut() {
            let _ = process.kill();
        }
    }
}

/// 一直读到管道关闭，返回那时正在执行代码的
fn receive(input: Box<dyn Read + Send>, events: &dyn SandboxEvents) -> Vec<u64> {
    let mut input = BufReader::new(input);
    let mut running = HashSet::new();
    let mut stuck = None;
    // 读不懂的内容和进程崩了一样处理
    while let Ok(Some((head, body))) = read_frame::<ToHost>(&mut input) {
        match head {
            ToHost::Ready => {}
            ToHost::Message {
                session,
                method,
                empty,
            } => events.message(session, &method, (!empty).then_some(body.as_str())),
            ToHost::Fault { session, failure } => events.fault(session, failure, &body),
            ToHost::Turn {
                session,
                running: on,
            } => {
                if on {
                    running.insert(session);
                } else {
                    running.remove(&session);
                }
            }
            ToHost::Stuck { session } => stuck = Some(session),
            ToHost::Gone { session } => {
                running.remove(&session);
            }
        }
    }
    match stuck {
        Some(session) => vec![session],
        None => running.into_iter().collect(),
    }
}

/// 在同一个进程里跑隔离环境，测试用。卡死时不会结束进程，只会断开
#[cfg(test)]
pub(crate) struct LocalLauncher;

#[cfg(test)]
impl Launcher for LocalLauncher {
    fn launch(&self) -> std::io::Result<Connection> {
        let (child_input, output) = std::io::pipe()?;
        let (input, child_output) = std::io::pipe()?;
        std::thread::spawn(move || {
            let output: Arc<Mutex<Box<dyn Write + Send>>> =
                Arc::new(Mutex::new(Box::new(child_output)));
            let limit = std::time::Duration::from_secs(12);
            let watchdog = child::Watchdog::start(output.clone(), limit, |_| {});
            let _ = child::serve(&mut BufReader::new(child_input), &output, &watchdog);
        });
        Ok(Connection {
            input: Box::new(input),
            output: Box::new(output),
            process: None,
        })
    }
}
