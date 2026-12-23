//! 设备端推理：卡拉 OK 人声分离与歌词逐字对齐
//!
//! 模型由用户按需下载，推理运行库随安装包分发、第一次用到时才加载；两个功能都没开时不占内存也不占处理器。
//! 频谱前后处理和对齐算法是与移动端共用的 C++（`native/`），这里负责调度、内存与文件。

pub mod align;
pub mod assets;
pub mod karaoke;
mod native;
pub mod priority;
pub mod runtime;
