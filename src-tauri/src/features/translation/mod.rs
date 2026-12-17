//! 聊天翻译：多提供方文本翻译（Google 免费端点 / 腾讯云 / 百度 / OpenAI 兼容 LLM）。
//! 服务实现位于 opp-core，本目录只保留 Tauri 命令层。
pub(crate) mod commands;

pub use commands::{translate_texts, translation_set_credential, translation_test};
pub(crate) use opp_core::features::translation::*;
