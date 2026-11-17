//! 可复用的 Ratatui 组件；终端生命周期、业务规则和后台调度由宿主负责。
//!
//! 文件树、文本阅读器、diff 展示与可选文件预览按 feature 独立启用。

#[cfg(any(feature = "tree", feature = "text"))]
pub mod text;

#[cfg(feature = "tree")]
pub mod tree;

#[cfg(feature = "text")]
pub mod reader;

#[cfg(feature = "diff")]
pub mod diff;

#[cfg(feature = "filesystem")]
pub mod preview;
