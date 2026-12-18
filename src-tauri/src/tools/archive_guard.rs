//! 归档读入共享防护：压缩比异常判定、受限拷贝与受限读取。
//! 曲包安装（collections）、皮肤包解包（skin_workshop）、镜像元数据读取
//! （online_beatmaps）共用同一套阈值与工具，避免各处限额随时间漂移。

use std::io::Read;

/// 压缩比校验仅对展开后达到该体积的条目生效：纯文本 .osu 在几 KB 级别即可
/// 超过 200:1，不设大小门槛会误杀正常曲包。
pub const MIN_COMPRESSION_CHECK_BYTES: u64 = 4 * 1024 * 1024;
/// 超过体积门槛的条目允许的最大展开/压缩比。
pub const MAX_COMPRESSION_RATIO: u64 = 200;

/// 判定单个归档条目的压缩比是否可疑（疑似解压炸弹）。
pub fn is_suspicious_compression_ratio(uncompressed: u64, compressed: u64) -> bool {
    if uncompressed == 0 {
        return false;
    }
    if compressed == 0 {
        return true;
    }
    uncompressed >= MIN_COMPRESSION_CHECK_BYTES
        && uncompressed > compressed.saturating_mul(MAX_COMPRESSION_RATIO)
}

/// 把 reader 最多拷 `limit` 字节进 writer，返回实际写入字节数。
///
/// 读取按 `limit + 1` 截断：即使归档中央目录谎报了条目大小，实际写入也
/// 不会超过 `limit + 1`；调用方以返回值判断是否超限（`> limit`）。
pub fn copy_limited<R: Read + ?Sized, W: std::io::Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
    limit: u64,
) -> std::io::Result<u64> {
    std::io::copy(&mut reader.take(limit.saturating_add(1)), writer)
}

/// 最多读取 `limit + 1` 字节；调用方以返回长度判断是否超限。
pub fn read_limited<R: Read + ?Sized>(reader: &mut R, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_ratio_edges_match_guard_contract() {
        assert!(!is_suspicious_compression_ratio(0, 0));
        assert!(is_suspicious_compression_ratio(1024, 0));
        assert!(!is_suspicious_compression_ratio(20 * 1024, 90));
        assert!(is_suspicious_compression_ratio(10 * 1024 * 1024, 10 * 1024));
    }

    #[test]
    fn copy_limited_truncates_reads_at_limit_plus_one() {
        let source = vec![0u8; 4096];
        let mut sink = Vec::new();
        let written = copy_limited(&mut &source[..], &mut sink, 1000).unwrap();
        // 限额拷贝最多写 limit + 1 字节，调用方据此判定超限。
        assert_eq!(written, 1001);
        assert_eq!(sink.len(), 1001);
    }

    #[test]
    fn copy_limited_passes_through_small_entries() {
        let mut source = Vec::new();
        source.extend_from_slice(b"small payload");
        let mut sink = Vec::new();
        let written = copy_limited(&mut &source[..], &mut sink, 1024).unwrap();
        assert_eq!(written, source.len() as u64);
        assert_eq!(sink, source);
    }

    #[test]
    fn read_limited_reports_oversized_sources_by_length() {
        let source = vec![7u8; 2048];
        let bytes = read_limited(&mut &source[..], 1024).unwrap();
        assert!(bytes.len() as u64 > 1024);

        let small = b"tiny".to_vec();
        let bytes = read_limited(&mut &small[..], 1024).unwrap();
        assert_eq!(bytes, small);
    }
}
