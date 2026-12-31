//! 用户级环境变量：直接写 `HKCU\Environment`，保留 `REG_EXPAND_SZ` 语义并广播变更。
//!
//! 不用 `setx`：它会把用户级 PATH 写成 `REG_SZ`（其余 `%VAR%` 条目随之失效），
//! 且在 1024 字符处静默截断。注册表直写可以只追加自己要的条目、保持原类型不变。

use std::io::ErrorKind;
use std::path::Path;

use winreg::RegKey;
use winreg::RegValue;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, RegType};

/// 用户级环境变量所在的注册表键。
const ENV_KEY: &str = "Environment";
const JAVA_HOME_VALUE: &str = "JAVA_HOME";
const MAVEN_HOME_VALUE: &str = "MAVEN_HOME";
const GOROOT_VALUE: &str = "GOROOT";
const GOPROXY_VALUE: &str = "GOPROXY";
const PATH_VALUE: &str = "Path";
/// 追加到用户级 PATH 的条目；保持字面量，由系统在使用时展开。
const JAVA_BIN_ENTRY: &str = "%JAVA_HOME%\\bin";
const MAVEN_BIN_ENTRY: &str = "%MAVEN_HOME%\\bin";
const GO_BIN_ENTRY: &str = "%GOROOT%\\bin";

/// 一次写入的结果，供状态栏提示与排查。
#[derive(Clone, Debug)]
pub struct UserEnvOutcome {
    /// 写入 `JAVA_HOME` 的目录。
    pub java_home: String,
    /// 本次是否真的往 PATH 追加了条目（已存在时不重复追加）。
    pub path_added: bool,
    /// 写入前的用户级 PATH，便于回滚或对比。
    pub previous_path: String,
}

/// 一次通用 `*HOME` 环境变量写入的结果。
#[derive(Clone, Debug)]
pub struct HomeEnvOutcome {
    pub name: &'static str,
    pub value: String,
    pub path_added: bool,
    pub previous_path: String,
}

/// 写入用户级 `JAVA_HOME`，并确保用户级 PATH 含 `%JAVA_HOME%\bin`。
///
/// 只改当前用户（不需要管理员权限），系统级变量与服务运行环境不受影响。
pub fn apply_java_home(home: &Path) -> Result<UserEnvOutcome, String> {
    let outcome = apply_home_env(
        JAVA_HOME_VALUE,
        JAVA_BIN_ENTRY,
        home,
        |dir| {
            if !dir.join("bin").join("java.exe").is_file() {
                return Err(format!(
                    "{} 下没有 bin\\java.exe，不是有效 JDK 目录",
                    dir.display()
                ));
            }
            Ok(())
        },
    )?;
    Ok(UserEnvOutcome {
        java_home: outcome.value,
        path_added: outcome.path_added,
        previous_path: outcome.previous_path,
    })
}

/// 写入用户级 `MAVEN_HOME`，并确保用户级 PATH 含 `%MAVEN_HOME%\bin`。
pub fn apply_maven_home(home: &Path) -> Result<HomeEnvOutcome, String> {
    apply_home_env(
        MAVEN_HOME_VALUE,
        MAVEN_BIN_ENTRY,
        home,
        |dir| {
            if !dir.join("bin").join("mvn.cmd").is_file() && !dir.join("bin").join("mvn").is_file() {
                return Err(format!(
                    "{} 下没有 bin\\mvn.cmd，不是有效 Maven 目录",
                    dir.display()
                ));
            }
            Ok(())
        },
    )
}

/// 读取当前生效的用户级 `MAVEN_HOME`：优先注册表，回退到本进程环境变量。
pub fn read_maven_home() -> Option<String> {
    read_home_env(MAVEN_HOME_VALUE)
}

/// 没有默认 Maven 时清除用户级 `MAVEN_HOME`，保留 PATH 中的条目避免误伤其它配置。
pub fn clear_maven_home() -> Result<(), String> {
    delete_user_env_value(MAVEN_HOME_VALUE)
}

/// 写入用户级 `GOROOT`，并确保用户级 PATH 含 `%GOROOT%\bin`。
///
/// 与 JAVA_HOME 一致：只改当前用户，无需管理员权限；不碰系统级变量，也不改 `GOPATH` / `GOPROXY`。
pub fn apply_goroot(goroot: &Path) -> Result<HomeEnvOutcome, String> {
    apply_home_env(
        GOROOT_VALUE,
        GO_BIN_ENTRY,
        goroot,
        |dir| {
            if !dir.join("bin").join(go_exe_name()).is_file() {
                return Err(format!(
                    "{} 下没有 {}，不是有效 GOROOT 目录",
                    dir.display(),
                    go_exe_name()
                ));
            }
            Ok(())
        },
    )
}

/// 读取当前生效的用户级 `GOROOT`：优先注册表，回退到本进程环境变量。
pub fn read_goroot() -> Option<String> {
    read_home_env(GOROOT_VALUE)
}

/// 清除用户级 `GOROOT`，保留 PATH 中的条目避免误伤其它配置。
pub fn clear_goroot() -> Result<(), String> {
    delete_user_env_value(GOROOT_VALUE)
}

/// 读取当前生效的用户级 `GOPROXY`：优先注册表，回退到本进程环境变量。
pub fn read_go_proxy() -> Option<String> {
    read_home_env(GOPROXY_VALUE)
}

/// 写入用户级 `GOPROXY`（如 `https://goproxy.cn,direct`），只影响当前用户。
pub fn apply_go_proxy(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("GOPROXY 不能为空；如需恢复默认请点「清除」".to_string());
    }
    if !is_valid_go_proxy(trimmed) {
        return Err("GOPROXY 格式不正确：应为逗号分隔的 http(s) 地址、direct 或 off".to_string());
    }
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(ENV_KEY, KEY_READ | KEY_WRITE)
        .map_err(|err| format!("打开用户环境变量注册表失败：{err}"))?;
    key.set_raw_value(
        GOPROXY_VALUE,
        &encode_string(trimmed, RegType::REG_SZ),
    )
    .map_err(|err| format!("写入用户级 GOPROXY 失败：{err}"))?;
    broadcast_environment_change();
    Ok(trimmed.to_string())
}

/// 清除用户级 `GOPROXY`，让 Go 回到默认（`https://proxy.golang.org,direct`）。
pub fn clear_go_proxy() -> Result<(), String> {
    delete_user_env_value(GOPROXY_VALUE)
}

fn go_exe_name() -> &'static str {
    if cfg!(windows) { "go.exe" } else { "go" }
}

/// 校验 GOPROXY 语法：逗号分隔，每段只能是 `direct`、`off` 或 http(s) URL。
fn is_valid_go_proxy(value: &str) -> bool {
    value
        .split(',')
        .map(str::trim)
        .all(|item| {
            item == "direct"
                || item == "off"
                || ((item.starts_with("https://") || item.starts_with("http://"))
                    && !item.chars().any(char::is_whitespace))
        })
}

fn delete_user_env_value(name: &'static str) -> Result<(), String> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(ENV_KEY, KEY_READ | KEY_WRITE)
        .map_err(|err| format!("打开用户环境变量注册表失败：{err}"))?;
    match key.delete_value(name) {
        Ok(()) => {
            broadcast_environment_change();
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("清除用户级 {name} 失败：{err}")),
    }
}

/// 通用 `*HOME` 写入：写变量值、按需以 `REG_EXPAND_SZ` 追加 PATH 并广播变更。
fn apply_home_env(
    name: &'static str,
    bin_entry: &str,
    home: &Path,
    validate: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<HomeEnvOutcome, String> {
    validate(home)?;
    let home_str = home.to_string_lossy().to_string();

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(ENV_KEY, KEY_READ | KEY_WRITE)
        .map_err(|err| format!("打开用户环境变量注册表失败：{err}"))?;

    key.set_value(name, &home_str)
        .map_err(|err| format!("写入用户级 {name} 失败：{err}"))?;

    let previous_path = read_path(&key)?;
    let path_added = !contains_entry(&previous_path, bin_entry);
    if path_added {
        let updated = append_entry(&previous_path, bin_entry);
        key.set_raw_value(
            PATH_VALUE,
            &encode_string(&updated, RegType::REG_EXPAND_SZ),
        )
        .map_err(|err| format!("写入用户级 PATH 失败：{err}"))?;
    }

    broadcast_environment_change();

    Ok(HomeEnvOutcome {
        name,
        value: home_str,
        path_added,
        previous_path,
    })
}

fn read_home_env(name: &str) -> Option<String> {
    let from_registry = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(ENV_KEY, KEY_READ)
        .ok()
        .and_then(|key| key.get_raw_value(name).ok())
        .map(|raw| decode_string(&raw.bytes));
    from_registry
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
}

/// 读取当前生效的用户级 `JAVA_HOME`：优先注册表，回退到本进程环境变量。
///
/// 服务部署（Nacos WinSW XML）用它在用户没显式配置 JDK 时兜底。
pub fn read_java_home() -> Option<String> {
    read_home_env(JAVA_HOME_VALUE)
}

/// 没有默认 JDK 时清除用户级 `JAVA_HOME`，保留 PATH 中的条目避免误伤其它配置。
pub fn clear_java_home() -> Result<(), String> {
    delete_user_env_value(JAVA_HOME_VALUE)
}

fn read_path(key: &RegKey) -> Result<String, String> {    match key.get_raw_value(PATH_VALUE) {
        Ok(raw) => Ok(decode_string(&raw.bytes)),
        // PATH 不存在时按空值处理，写入后即只有我们这一条。
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!("读取用户级 PATH 失败：{err}")),
    }
}

/// 判断 PATH 里是否已有同义条目（大小写不敏感，忽略结尾反斜杠）。
fn contains_entry(path: &str, entry: &str) -> bool {
    let target = normalize_entry(entry);
    path.split(';')
        .any(|item| normalize_entry(item) == target)
}

fn normalize_entry(item: &str) -> String {
    let unified = item.trim().replace('/', "\\");
    unified.trim_end_matches('\\').to_ascii_lowercase()
}

fn append_entry(path: &str, entry: &str) -> String {
    let trimmed = path.trim_end_matches(';');
    if trimmed.is_empty() {
        entry.to_string()
    } else {
        format!("{trimmed};{entry}")
    }
}

/// 按 Windows 环境变量的约定编码：UTF-16LE + 结尾 NUL。
fn encode_string(text: &str, vtype: RegType) -> RegValue<'static> {
    let mut bytes: Vec<u8> = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    RegValue {
        bytes: bytes.into(),
        vtype,
    }
}

fn decode_string(bytes: &[u8]) -> String {
    let mut data = bytes;
    while data.len() >= 2 && data[data.len() - 2..] == [0, 0] {
        data = &data[..data.len() - 2];
    }
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// 广播 `WM_SETTINGCHANGE`：让新开的资源管理器 / 终端读到新的环境变量。
///
/// 已经在运行的进程仍需重启；广播失败不影响写入结果，这里不返回错误。
fn broadcast_environment_change() {
    use windows_sys::Win32::Foundation::LPARAM;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    let payload: Vec<u16> = "Environment\0".encode_utf16().collect();
    let mut result: usize = 0;
    // SAFETY: 只把一段以 NUL 结尾的 UTF-16 字符串指针传给系统广播，
    // 缓冲区在调用期间保持有效；超时上限 200ms，避免某个窗口无响应拖住 UI。
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            payload.as_ptr() as LPARAM,
            SMTO_ABORTIFHUNG,
            200,
            &mut result,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_detection_is_case_and_slash_insensitive() {
        assert!(contains_entry(r"C:\tools;%JAVA_HOME%\bin", JAVA_BIN_ENTRY));
        assert!(contains_entry(r"%java_home%/bin/;C:\tools", JAVA_BIN_ENTRY));
        assert!(!contains_entry(r"C:\tools;%JAVA_HOME%\jre\bin", JAVA_BIN_ENTRY));
        assert!(!contains_entry("", JAVA_BIN_ENTRY));
        assert!(contains_entry(r"C:\tools;%MAVEN_HOME%\bin", MAVEN_BIN_ENTRY));
        assert!(contains_entry(r"%maven_home%/bin/;C:\tools", MAVEN_BIN_ENTRY));
        assert!(!contains_entry(r"C:\tools;%MAVEN_HOME%\boot", MAVEN_BIN_ENTRY));
        assert!(contains_entry(r"C:\tools;%GOROOT%\bin", GO_BIN_ENTRY));
        assert!(contains_entry(r"%goroot%/bin/;C:\tools", GO_BIN_ENTRY));
        assert!(!contains_entry(r"C:\tools;%GOROOT%\pkg", GO_BIN_ENTRY));
    }

    #[test]
    fn go_proxy_validation_allows_urls_direct_and_off() {
        assert!(is_valid_go_proxy("https://goproxy.cn,direct"));
        assert!(is_valid_go_proxy("direct"));
        assert!(is_valid_go_proxy("off"));
        assert!(!is_valid_go_proxy(""));
        assert!(!is_valid_go_proxy("ftp://example.com"));
        assert!(!is_valid_go_proxy("https://goproxy.cn;evil"));
        assert!(!is_valid_go_proxy("https://goproxy.cn, bad url"));
    }

    #[test]
    fn append_handles_empty_and_trailing_separator() {
        assert_eq!(append_entry("", JAVA_BIN_ENTRY), JAVA_BIN_ENTRY);
        assert_eq!(
            append_entry(r"C:\tools;", JAVA_BIN_ENTRY),
            r"C:\tools;%JAVA_HOME%\bin"
        );
        assert_eq!(
            append_entry(r"C:\tools", JAVA_BIN_ENTRY),
            r"C:\tools;%JAVA_HOME%\bin"
        );
    }

    #[test]
    fn string_roundtrip_strips_trailing_nul() {
        let encoded = encode_string(r"C:\jdk-21;%JAVA_HOME%\bin", RegType::REG_EXPAND_SZ);
        assert_eq!(decode_string(&encoded.bytes), r"C:\jdk-21;%JAVA_HOME%\bin");
        assert_eq!(encoded.vtype, RegType::REG_EXPAND_SZ);
    }
}
