//! 构建脚本：将 EnvToys 品牌图标作为 Win32 资源 #1 嵌入可执行文件。
//!
//! Windows 平台下 GPUI 从 exe 模块读取资源 ID 1 作为窗口标题栏与任务栏图标；
//! 图标复用 `logo/icons` 下已批准的设计产物，不另造品牌。非 Windows 平台跳过。
//!
//! 权限清单保持链接器默认的 asInvoker：需要管理员的服务操作由使用者右键
//! 「以管理员身份运行」启动应用，代码侧在入口做提权检测与提示，不在清单里
//! 强制 requireAdministrator。

use std::path::PathBuf;
use std::process::Command;

#[cfg(windows)]
fn sdk_rc_exe() -> Option<PathBuf> {
    let roots = [
        PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"),
        PathBuf::from(r"C:\Program Files\Windows Kits\10\bin"),
    ];
    let mut best: Option<PathBuf> = None;
    for root in roots {
        let Ok(versions) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in versions.flatten() {
            let candidate = entry.path().join("x64").join("rc.exe");
            if candidate.exists() {
                best = Some(candidate);
            }
        }
    }
    best
}

fn main() {
    let res_dir = PathBuf::from("resources");
    let rc_file = res_dir.join("app.rc");
    let res_file = res_dir.join("app.res");

    println!("cargo:rerun-if-changed={}", rc_file.display());
    println!("cargo:rerun-if-changed=logo/icons/envtoys-app.ico");

    #[cfg(windows)]
    {
        let Some(rc_exe) = sdk_rc_exe() else {
            panic!("未找到 Windows SDK rc.exe，无法编译图标资源");
        };
        let output = Command::new(&rc_exe)
            .arg("/nologo")
            .arg("/fo")
            .arg(res_file.as_os_str())
            .arg(rc_file.as_os_str())
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("启动 rc.exe 失败");
        if !output.status.success() {
            panic!(
                "rc.exe 编译图标资源失败: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let res_abs = res_file
            .canonicalize()
            .expect("app.res 路径解析失败");
        println!("cargo:rustc-link-arg={}", res_abs.display());
    }
}
