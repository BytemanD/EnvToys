//! HTTP 下载：候选地址回退、卡死 / 低速判定与流式 SHA-256 / SHA-512 计算。
//!
//! JDK 归档、Maven 归档、MySQL 归档与 WinSW 单文件下载共用同一套流式写入逻辑；
//! 各模块只负责生成候选地址、决定落盘位置与阈值。

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256, Sha512};

/// 下载策略：超时、卡死 / 低速阈值与最小体积，由调用方按文件体量决定。
#[derive(Debug, Clone)]
pub struct DownloadPolicy {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    /// 相邻两次成功读取的最大间隔，超过判定卡死并切换候选；`None` 关闭检测。
    pub stall_window: Option<Duration>,
    /// 低速窗口与窗口内最少字节数，低于阈值判定龟速并切换候选；`None` 关闭检测。
    pub slow_floor: Option<(Duration, u64)>,
    /// 小于该体积视为错误页 / 半截包；0 表示不校验。
    pub min_bytes: u64,
}

impl DownloadPolicy {
    /// 只设超时的宽松策略：其余检查全部关闭。
    pub fn timeouts(connect_timeout: Duration, read_timeout: Duration) -> Self {
        Self {
            connect_timeout,
            read_timeout,
            write_timeout: read_timeout,
            stall_window: None,
            slow_floor: None,
            min_bytes: 0,
        }
    }
}

/// 一次成功下载的结果。
#[derive(Debug, Clone)]
pub struct DownloadOutcome {
    pub size: u64,
    /// 下载内容的 SHA-256（小写十六进制）。
    pub sha256: String,
    /// 下载内容的 SHA-512（小写十六进制，供 Apache 归档校验）。
    pub sha512: String,
    /// 实际下载成功的候选地址（用于记录镜像来源）。
    pub url: String,
}

/// 按候选地址顺序下载到 `dest`，任一成功即返回；全部失败返回汇总错误。
///
/// 单个候选失败（请求错误、卡死、龟速、体积过小）会删除半截文件并尝试下一个，
/// 各候选的失败原因最终汇总在错误里，便于在 UI 上直接展示。
pub fn download_to_file(
    candidates: &[String],
    dest: &Path,
    policy: &DownloadPolicy,
) -> Result<DownloadOutcome, String> {
    if candidates.is_empty() {
        return Err("没有可用的下载地址".into());
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("创建下载目录失败：{err}"))?;
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(policy.connect_timeout)
        .timeout_read(policy.read_timeout)
        .timeout_write(policy.write_timeout)
        .build();
    let mut errors: Vec<String> = Vec::new();
    for (idx, url) in candidates.iter().enumerate() {
        tracing::info!(attempt = idx + 1, url, "download: trying candidate");
        match agent.get(url).call() {
            Ok(response) => match stream_to_file(response.into_reader(), dest, policy) {
                Ok(mut outcome) => {
                    outcome.url = url.clone();
                    tracing::info!(
                        attempt = idx + 1,
                        url,
                        size = outcome.size,
                        sha256 = %outcome.sha256,
                        "download: candidate succeeded"
                    );
                    return Ok(outcome);
                }
                Err(err) => {
                    let _ = std::fs::remove_file(dest);
                    tracing::warn!(url, error = %err, "download: candidate write failed");
                    errors.push(format!("{url}: {err}"));
                }
            },
            Err(err) => {
                tracing::warn!(url, error = %err, "download: candidate request failed");
                errors.push(format!("{url}: {err}"));
            }
        }
    }
    tracing::error!(errors = %errors.join("；"), "download: all candidates failed");
    Err(format!("所有下载源均失败：{}", errors.join("；")))
}

/// 流式写入文件并计算 size / SHA-256，避免整包读入内存。
fn stream_to_file(
    mut reader: impl Read,
    dest: &Path,
    policy: &DownloadPolicy,
) -> Result<DownloadOutcome, String> {
    let mut file = File::create(dest).map_err(|err| format!("创建临时文件失败：{err}"))?;
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut buf = [0u8; 128 * 1024];
    let mut total = 0u64;
    let mut last_read = SystemTime::now();
    let mut window_start = SystemTime::now();
    let mut window_bytes = 0u64;
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|err| format!("读取响应失败：{err}"))?;
        if read == 0 {
            break;
        }
        let now = SystemTime::now();
        if let Some(stall) = policy.stall_window
            && now.duration_since(last_read).unwrap_or_default() > stall
        {
            return Err(format!(
                "下载在 {} 秒内无新数据，判定卡死，切换下一镜像",
                stall.as_secs()
            ));
        }
        last_read = now;
        sha256.update(&buf[..read]);
        sha512.update(&buf[..read]);
        file.write_all(&buf[..read])
            .map_err(|err| format!("写入临时文件失败：{err}"))?;
        total += read as u64;
        window_bytes += read as u64;

        if let Some((window, floor)) = policy.slow_floor {
            let elapsed = now.duration_since(window_start).unwrap_or_default();
            if elapsed >= window {
                if window_bytes < floor {
                    let kb_s = (window_bytes as f64 / 1024.0) / elapsed.as_secs_f64().max(1.0);
                    return Err(format!("下载速度过低（约 {kb_s:.0} KB/s），切换下一镜像"));
                }
                window_start = now;
                window_bytes = 0;
            }
        }
    }
    file.flush()
        .map_err(|err| format!("落盘临时文件失败：{err}"))?;
    drop(file);
    if policy.min_bytes > 0 && total < policy.min_bytes {
        return Err(format!("响应体积过小（{total} 字节），可能为错误页"));
    }
    Ok(DownloadOutcome {
        size: total,
        sha256: hex::encode(sha256.finalize()),
        sha512: hex::encode(sha512.finalize()),
        url: String::new(),
    })
}
