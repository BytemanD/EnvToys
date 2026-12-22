//! 进程提权状态检测。
//!
//! 应用清单保持 asInvoker：普通双击启动为 Medium IL；需要管理员的服务操作
//! 由使用者右键「以管理员身份运行」启动。这里在操作入口判断当前令牌是否
//! 已提权，非提权时给出明确提示，而不是让命令走到 WinSW 自动分叉后挂起。

/// 当前进程是否持有管理员（High IL）令牌。
///
/// Windows 委托 [`token_privilege::is_elevated`] 查询进程令牌的
/// TokenIsElevated 字段；查询失败时按非提权处理并落日志，避免把异常误判成
/// 有权限。非 Windows 平台直接视为已具备权限，避免把开发/测试环境误判成无权限。
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        match token_privilege::is_elevated() {
            Ok(elevated) => elevated,
            Err(err) => {
                tracing::error!(error = %err, "查询进程提权状态失败");
                false
            }
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elevated_check_does_not_panic() {
        // 只校验可调用且返回布尔；具体取值由运行环境决定，不断言 true/false。
        let _ = is_elevated();
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_treated_as_elevated() {
        assert!(is_elevated());
    }
}
