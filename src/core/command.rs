//! Cross-platform child process execution with captured output and timeouts.

use std::ffi::OsStr;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub command: Vec<String>,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }

    /// Human readable summary matching the Kotlin `CommandResult.summary()` format.
    pub fn summary(&self) -> String {
        let mut out = String::new();
        out.push_str("Command: ");
        out.push_str(&self.command.join(" "));
        out.push('\n');

        let exit_code = self
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "none".to_string());
        out.push_str("Exit: ");
        out.push_str(&exit_code);
        if self.timed_out {
            out.push_str(" (timeout)");
        }
        out.push('\n');

        let stdout = self.stdout.trim_end();
        if !stdout.trim().is_empty() {
            out.push_str("--- stdout ---\n");
            out.push_str(stdout);
            out.push('\n');
        }

        let stderr = self.stderr.trim_end();
        if !stderr.trim().is_empty() {
            out.push_str("--- stderr ---\n");
            out.push_str(stderr);
            out.push('\n');
        }

        out.trim().to_string()
    }
}

/// Run a command with the default 120 second timeout and no extra environment variables.
pub fn run_command(program: impl AsRef<OsStr>, args: &[&str]) -> CommandOutput {
    run_command_with_timeout(program, args, &[], DEFAULT_TIMEOUT)
}

/// Run a command, capturing stdout/stderr concurrently and killing it after `timeout`.
///
/// No shell is involved; arguments are passed directly to the child process.
/// 命令的可执行文件 / 参数 / 环境变量名 / 退出码 / 输出经 [`tracing`] 审计落盘。
pub fn run_command_with_timeout(
    program: impl AsRef<OsStr>,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout: Duration,
) -> CommandOutput {
    run_command_inner(program, args, envs, timeout, true)
}

/// 与 [`run_command_with_timeout`] 相同，但非零退出码不按失败记 ERROR。
///
/// 适用于以 stdout 文本判定结果、非零退出码属正常语义的命令
/// （如 WinSW `status`：Active 状态返回 1，Inactive (stopped) 返回 0）。
/// spawn 失败与超时仍记 ERROR。
pub fn run_command_text_status(
    program: impl AsRef<OsStr>,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout: Duration,
) -> CommandOutput {
    run_command_inner(program, args, envs, timeout, false)
}

fn run_command_inner(
    program: impl AsRef<OsStr>,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout: Duration,
    nonzero_is_error: bool,
) -> CommandOutput {
    let program = program.as_ref();
    let mut command_vec = Vec::with_capacity(args.len() + 1);
    command_vec.push(program.to_string_lossy().into_owned());
    command_vec.extend(args.iter().map(|arg| (*arg).to_string()));

    let masked_args: Vec<String> = args.iter().map(|arg| mask_arg(arg)).collect();
    let env_keys: Vec<&str> = envs.iter().map(|(key, _)| *key).collect();
    tracing::debug!(
        program = command_vec.first().map(String::as_str),
        args = ?masked_args,
        env_keys = ?env_keys,
        cwd = "inherit",
        "spawn external command"
    );

    let mut cmd = Command::new(program);
    cmd.args(args)
        .envs(envs.iter().map(|(key, value)| (*key, *value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::error!(
                program = command_vec.first().map(String::as_str),
                error = %err,
                "failed to spawn external command"
            );
            let output = CommandOutput {
                command: command_vec,
                exit_code: None,
                stdout: String::new(),
                stderr: err.to_string(),
                timed_out: false,
            };
            crate::core::operation_log::record_command_failure(&output);
            return output;
        }
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let (exit_code, stdout, stderr, timed_out, wait_error) = thread::scope(|scope| {
        let stdout_handle = stdout_pipe.map(|pipe| scope.spawn(move || read_lossy(pipe)));
        let stderr_handle = stderr_pipe.map(|pipe| scope.spawn(move || read_lossy(pipe)));

        let start = Instant::now();
        let mut timed_out = false;
        let mut exit_code = None;
        let mut wait_error = None;

        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code();
                    break;
                }
                Ok(None) => {
                    if start.elapsed() >= timeout {
                        timed_out = true;
                        exit_code = Some(-1);
                        kill_process_tree(&mut child);
                        break;
                    }
                    thread::sleep(POLL_INTERVAL);
                }
                Err(err) => {
                    wait_error = Some(err.to_string());
                    kill_process_tree(&mut child);
                    break;
                }
            }
        }

        let stdout = stdout_handle
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let stderr = stderr_handle
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        (exit_code, stdout, stderr, timed_out, wait_error)
    });

    if let Some(err) = wait_error {
        let output = CommandOutput {
            command: command_vec,
            exit_code: None,
            stdout,
            stderr: err,
            timed_out: false,
        };
        log_command_result(&output, true);
        return output;
    }

    if timed_out {
        let output = CommandOutput {
            command: command_vec,
            exit_code,
            stdout,
            stderr: format!("Command timed out after {}ms", timeout.as_millis()),
            timed_out: true,
        };
        log_command_result(&output, true);
        return output;
    }

    let output = CommandOutput {
        command: command_vec,
        exit_code,
        stdout,
        stderr,
        timed_out: false,
    };
    log_command_result(&output, nonzero_is_error);
    output
}

/// Fire-and-forget：拉起子进程后立即返回，不收集退出码 / stdout / stderr，也不等待退出。
///
/// 用于 start / stop 这类命令：CLI 可能在服务到位后仍挂起，阻塞等待会推迟状态轮询；
/// 这里把 stdin/stdout/stderr 置空，子进程脱离父进程管道，退出后由系统回收。
/// 审计只记录 spawn 事件；spawn 是否成功由返回值告知。
pub fn spawn_detached(
    program: impl AsRef<OsStr>,
    args: &[&str],
    envs: &[(&str, &str)],
) -> bool {
    let program = program.as_ref();
    let mut command_vec = Vec::with_capacity(args.len() + 1);
    command_vec.push(program.to_string_lossy().into_owned());
    command_vec.extend(args.iter().map(|arg| (*arg).to_string()));
    let masked_args: Vec<String> = args.iter().map(|arg| mask_arg(arg)).collect();
    let env_keys: Vec<&str> = envs.iter().map(|(key, _)| *key).collect();

    let mut cmd = Command::new(program);
    cmd.args(args)
        .envs(envs.iter().map(|(key, value)| (*key, *value)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match cmd.spawn() {
        Ok(child) => {
            // 不持有等待句柄：丢弃 Child 即关闭进程句柄，子进程继续运行至自行退出。
            let _ = child.id();
            tracing::info!(
                program = command_vec.first().map(String::as_str),
                args = ?masked_args,
                env_keys = ?env_keys,
                "detached external command spawned"
            );
            true
        }
        Err(err) => {
            tracing::error!(
                program = command_vec.first().map(String::as_str),
                error = %err,
                "failed to spawn detached external command"
            );
            crate::core::operation_log::record(
                program.to_string_lossy().rsplit(['\\', '/']).next().unwrap_or("命令"),
                "命令失败",
                "",
                crate::core::operation_log::OperationOutcome::Error,
                &format!("无法启动子进程：{err}"),
                &format!("Command: {}\nerror: {err}", masked_args.join(" ")),
            );
            false
        }
    }
}

/// 命令结果审计：成功打 info（附输出长度），失败打 error（带 stdout/stderr 摘要）。
/// `nonzero_is_error = false` 时，非零退出码但正常结束的命令按 info 记录。
fn log_command_result(output: &CommandOutput, nonzero_is_error: bool) {
    let program = output
        .command
        .first()
        .cloned()
        .unwrap_or_default();

    let expected_nonzero = !nonzero_is_error
        && output.exit_code.is_some_and(|code| code != 0)
        && !output.timed_out;

    if output.success() || expected_nonzero {
        tracing::info!(
            program,
            exit = output.exit_code,
            stdout_len = output.stdout.len(),
            stderr_len = output.stderr.len(),
            timed_out = output.timed_out,
            "external command finished"
        );
        tracing::debug!(
            stdout = %truncate(&output.stdout, 4096),
            stderr = %truncate(&output.stderr, 4096),
            "external command output"
        );
    } else {
        tracing::error!(
            program,
            exit = output.exit_code,
            timed_out = output.timed_out,
            stdout = %truncate(&output.stdout, 1024),
            stderr = %truncate(&output.stderr, 1024),
            "external command failed"
        );
        crate::core::operation_log::record_command_failure(output);
    }
}

/// 参数脱敏：`--secret/token/password/passphrase/key=值` 形态只保留键名，值记 `<redacted>`。
/// 其余参数原样保留；环境变量值一律不进日志（只记键名）。
pub(crate) fn mask_arg(arg: &str) -> String {
    let Some((key, value)) = arg.split_once('=') else {
        return arg.to_string();
    };
    let lower = key.to_ascii_lowercase();
    let sensitive = [
        "secret", "token", "password", "passphrase", "secretkey", "secret-key",
    ]
    .iter()
    .any(|token| lower.contains(token));
    if sensitive {
        format!("{key}=<redacted>")
    } else {
        format!("{key}={value}")
    }
}

/// 摘要截断：超过 `max` 字节的文本截断并标注省略号；不做 Unicode 边界强保证。
fn truncate(text: &str, max: usize) -> String {
    let bytes = text.as_bytes();
    if bytes.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Terminate the child and its whole process tree, then reap it.
///
/// On Windows a plain `kill()` only terminates the direct child (e.g. `cmd`); a
/// grandchild such as `ping` keeps the captured pipes open and the reader threads
/// block until it exits. `taskkill /T` walks the tree so the pipes close promptly.
#[cfg(windows)]
fn kill_process_tree(child: &mut std::process::Child) {
    let pid = child.id();
    let mut kill = Command::new("taskkill");
    kill.args(["/F", "/T", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if kill.status().is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
}

#[cfg(not(windows))]
fn kill_process_tree(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn read_lossy(mut reader: impl Read) -> String {
    let mut buf = Vec::new();
    let _ = reader.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const ECHO_HELLO: (&str, &[&str]) = ("cmd", &["/C", "echo hello"]);
    #[cfg(not(windows))]
    const ECHO_HELLO: (&str, &[&str]) = ("sh", &["-c", "echo hello"]);

    #[cfg(windows)]
    const STDOUT_STDERR_EXIT: (&str, &[&str]) =
        ("cmd", &["/C", "echo hello & echo oops 1>&2 & exit /b 3"]);
    #[cfg(not(windows))]
    const STDOUT_STDERR_EXIT: (&str, &[&str]) =
        ("sh", &["-c", "echo hello; echo oops >&2; exit 3"]);

    #[test]
    fn summary_matches_kotlin_format() {
        let output = CommandOutput {
            command: vec!["pip".into(), "list".into()],
            exit_code: Some(2),
            stdout: "out\n\n".into(),
            stderr: " err \n".into(),
            timed_out: true,
        };
        assert_eq!(
            output.summary(),
            "Command: pip list\nExit: 2 (timeout)\n--- stdout ---\nout\n--- stderr ---\n err"
        );
        assert!(!output.success());

        let ok = CommandOutput {
            command: vec!["echo".into(), "hi".into()],
            exit_code: Some(0),
            stdout: "hi\n".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert!(ok.success());
        assert_eq!(ok.summary(), "Command: echo hi\nExit: 0\n--- stdout ---\nhi");

        let empty = CommandOutput {
            command: vec!["true".into()],
            exit_code: Some(0),
            stdout: "  \n".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(empty.summary(), "Command: true\nExit: 0");
    }

    #[test]
    fn captures_stdout_stderr_and_exit_code() {
        let (program, args) = STDOUT_STDERR_EXIT;
        let output = run_command_with_timeout(
            program,
            args,
            &[("DEV_INFRA_CMD_TEST", "works")],
            Duration::from_secs(30),
        );
        assert_eq!(output.exit_code, Some(3));
        assert!(!output.success());
        assert!(!output.timed_out);
        assert_eq!(output.stdout.trim(), "hello");
        assert_eq!(output.stderr.trim(), "oops");
        assert_eq!(output.command[0], program);
        assert_eq!(output.command[1], args[0]);
    }

    #[cfg(windows)]
    #[test]
    fn passes_extra_environment_variables() {
        let output = run_command_with_timeout(
            "cmd",
            &["/C", "echo %DEV_INFRA_CMD_TEST%"],
            &[("DEV_INFRA_CMD_TEST", "works")],
            Duration::from_secs(30),
        );
        assert!(output.success(), "{}", output.summary());
        assert_eq!(output.stdout.trim(), "works");
    }

    #[cfg(not(windows))]
    #[test]
    fn passes_extra_environment_variables() {
        let output = run_command_with_timeout(
            "sh",
            &["-c", "printf '%s' \"$DEV_INFRA_CMD_TEST\""],
            &[("DEV_INFRA_CMD_TEST", "works")],
            Duration::from_secs(30),
        );
        assert!(output.success(), "{}", output.summary());
        assert_eq!(output.stdout, "works");
    }

    #[test]
    fn run_command_captures_echo_and_nonzero_exit() {
        let (program, args) = ECHO_HELLO;
        let output = run_command(program, args);
        assert!(output.success(), "{}", output.summary());
        assert_eq!(output.stdout.trim(), "hello");
        assert!(output.stderr.is_empty());

        #[cfg(windows)]
        let failing = run_command("cmd", &["/C", "exit /b 7"]);
        #[cfg(not(windows))]
        let failing = run_command("sh", &["-c", "exit 7"]);
        assert_eq!(failing.exit_code, Some(7));
        assert!(!failing.success());
    }

    #[test]
    fn mask_arg_redacts_sensitive_values() {
        assert_eq!(mask_arg("--token=abc123"), "--token=<redacted>");
        assert_eq!(
            mask_arg("--secret-key=VGhpc0lzTXlDdXN0b21TZWNyZXQ="),
            "--secret-key=<redacted>"
        );
        assert_eq!(mask_arg("--password=hunter2"), "--password=<redacted>");
        // 非敏感参数与普通参数原样保留。
        assert_eq!(mask_arg("--package=uv"), "--package=uv");
        assert_eq!(mask_arg("--index-url=https://mirrors.tuna.tsinghua.edu.cn/uv"), "--index-url=https://mirrors.tuna.tsinghua.edu.cn/uv");
        assert_eq!(mask_arg("install"), "install");
    }

    #[test]
    fn truncate_keeps_short_text_and_marks_long_text() {
        assert_eq!(truncate("hello", 10), "hello");
        let long = "x".repeat(100);
        let out = truncate(&long, 10);
        assert!(out.ends_with("…"));
        assert!(out.len() < long.len());
    }

    #[test]
    fn spawn_error_has_no_exit_code_and_error_in_stderr() {
        let output = run_command(
            "envtoys-definitely-missing-binary-xyz",
            &["--version"],
        );
        assert_eq!(output.exit_code, None);
        assert!(!output.success());
        assert!(!output.timed_out);
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
        assert!(output.summary().starts_with("Command: envtoys-definitely-missing-binary-xyz --version\nExit: none"));
    }

    #[test]
    fn text_status_keeps_output_on_nonzero_exit() {
        #[cfg(windows)]
        let (program, args) = ("cmd", &["/C", "echo Active (running) & exit /b 1"][..]);
        #[cfg(not(windows))]
        let (program, args) = ("sh", &["-c", "echo 'Active (running)'; exit 1"][..]);

        let output = run_command_text_status(program, args, &[], Duration::from_secs(30));
        assert_eq!(output.exit_code, Some(1));
        assert!(!output.success());
        assert!(!output.timed_out);
        assert_eq!(output.stdout.trim(), "Active (running)");
    }

    #[test]
    fn timeout_kills_child_and_reports_timed_out() {
        #[cfg(windows)]
        let sleep_cmd: (&str, &[&str]) = ("cmd", &["/C", "ping -n 6 127.0.0.1 >nul"]);
        #[cfg(not(windows))]
        let sleep_cmd: (&str, &[&str]) = ("sh", &["-c", "sleep 5"]);
        let (program, args) = sleep_cmd;

        let start = Instant::now();
        let output = run_command_with_timeout(
            program,
            args,
            &[],
            Duration::from_millis(250),
        );
        let elapsed = start.elapsed();
        assert!(output.timed_out, "{}", output.summary());
        assert!(!output.success());
        assert!(matches!(output.exit_code, None | Some(-1)));
        assert!(output.stderr.contains("timed out"), "stderr: {}", output.stderr);
        assert!(output.stderr.contains("ms"), "stderr: {}", output.stderr);
        assert!(elapsed < Duration::from_secs(4), "elapsed: {elapsed:?}");
    }
}
