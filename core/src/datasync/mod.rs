//! WebDAV 数据同步。
//!
//! 本模块负责同步快照的结构定义和编解码：明文 JSON → gzip → [`wowtype_sync::envelope`] 加密信封，
//! 以及跨设备合并输入习惯、用户词的规则。上传/下载编排在后续任务里。

pub mod apply;
pub mod cli;
pub mod compact;
pub mod config;
pub mod custom;
pub mod dict;
pub mod lock;
pub mod merge;
pub mod schedule;
pub mod settings;
pub mod snapshot;
pub mod state;
pub mod storage;

#[cfg(test)]
mod test_support;
