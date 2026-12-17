//! 平台能力开关查询命令。

#[tauri::command]
pub fn get_capabilities() -> opp_core::infrastructure::platform::Capabilities {
    opp_core::infrastructure::platform::capabilities()
}
