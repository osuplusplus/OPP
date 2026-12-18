//! 外部系统适配层：网络、平台、持久化、日志与便携更新。

pub(crate) use opp_core::infrastructure::{
    community_client, flights, http, lazy_mutex, local_database, logging, osu_api, platform, proxy,
    tasks,
};

#[cfg(windows)]
pub(crate) mod desktop_shortcut;
// 出站 HTTP 代理自动发现（环境变量 / 系统代理 / 本机 7890）。
pub(crate) mod portable_update;

// 日志改造示例仅参与测试编译，保持与真实 API 的类型同步检查。
#[cfg(test)]
#[allow(dead_code)]
mod logging_examples;
