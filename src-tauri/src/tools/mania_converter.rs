use std::path::{Path, PathBuf};

use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::{LogSpan, finish_span, global};

use super::mania_lanes::{self, ManiaLaneChart};

use super::models::{ManiaConversionItem, ManiaConversionResult};

fn convert_one(input: String) -> ManiaConversionItem {
    let path = PathBuf::from(&input);
    let invalid = |message: &str| ManiaConversionItem {
        input: input.clone(),
        status: "failed".into(),
        output: None,
        message: Some(message.into()),
    };
    if !path.is_file() {
        return invalid("文件不存在或不可读取");
    }
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mcz"))
    {
        return invalid("仅支持 .mcz 文件");
    }
    let output = path.with_extension("osz");
    if output.exists() {
        return ManiaConversionItem {
            input,
            status: "skipped".into(),
            output: Some(output.display().to_string()),
            message: Some("目标 .osz 已存在，未覆盖".into()),
        };
    }
    match mania_converter::malody_func::process_mcz_file(Path::new(&path), false) {
        Ok((output, _)) => ManiaConversionItem {
            input,
            status: "completed".into(),
            output: Some(output.display().to_string()),
            message: None,
        },
        Err(error) => ManiaConversionItem {
            input,
            status: "failed".into(),
            output: None,
            message: Some(error.to_string()),
        },
    }
}

#[tauri::command]
/// 供前端调用的 Tauri 命令：完成该功能模块的业务操作。
/// 前端输入在命令层反序列化；失败统一通过 `CommandResult` 返回可展示的原因。
pub async fn convert_mania_beatmaps(paths: Vec<String>) -> CommandResult<ManiaConversionResult> {
    if paths.is_empty() {
        return Err(CommandError::new(
            "NO_CONVERSION_INPUT",
            "请先选择至少一个 .mcz 文件",
        ));
    }
    let items = crate::infrastructure::tasks::background("tools", move || {
        paths.into_iter().map(convert_one).collect()
    })
    .await
    .map_err(|error| CommandError::new("CONVERSION_TASK_FAILED", error.to_string()))?;
    Ok(ManiaConversionResult { items })
}

fn read_mania_chart(path: &Path, span: Option<&LogSpan>) -> CommandResult<String> {
    let result = mania_lanes::read_chart(path);
    if let Some(span) = span {
        span.fs_op("read", path, &result);
    }
    result.map_err(|error| CommandError::from_error("MANIA_CHART_READ_FAILED", error))
}

#[tauri::command]
pub async fn inspect_mania_lanes(path: String) -> CommandResult<ManiaLaneChart> {
    crate::infrastructure::tasks::blocking_io("inspect_mania_lanes", move || {
        let span = global().map(|logger| logger.operation("tools", "inspect_mania_lanes"));
        let result = read_mania_chart(Path::new(&path), span.as_ref()).and_then(|source| {
            mania_lanes::inspect(&source)
                .map_err(|error| CommandError::new("MANIA_CHART_INVALID", error))
        });
        finish_span(span, result)
    })
    .await?
}

#[tauri::command]
pub async fn reduce_mania_lanes(path: String, keep: Vec<usize>) -> CommandResult<String> {
    crate::infrastructure::tasks::blocking_io("reduce_mania_lanes", move || {
        let span = global().map(|logger| logger.operation("tools", "reduce_mania_lanes"));
        let path = Path::new(&path);
        let result = (|| {
            let source = read_mania_chart(path, span.as_ref())?;
            let (contents, suffix) = mania_lanes::reduce(&source, &keep)
                .map_err(|error| CommandError::new("MANIA_CHART_INVALID", error))?;
            let output = mania_lanes::write_copy(path, &contents, &suffix);
            if let Some(span) = &span {
                span.fs_op("write_copy", path, &output);
            }
            output
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        CommandError::new("MANIA_OUTPUT_EXISTS", "相同删轨方案的谱面已存在，未覆盖")
                    } else {
                        CommandError::from_error("MANIA_CHART_WRITE_FAILED", error)
                    }
                })
        })();
        finish_span(span, result)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::convert_one;

    #[test]
    fn rejects_non_mcz_files() {
        let result = convert_one("C:/missing/chart.osu".into());
        assert_eq!(result.status, "failed");
        assert!(result.message.is_some());
    }
}
