//! WebDAV 数据同步。
//!
//! 本模块只负责同步快照的结构定义和编解码：明文 JSON → gzip → [`wowtype_sync::envelope`] 加密信封。
//! 合并、上传/下载编排在后续任务里。

pub mod snapshot;
