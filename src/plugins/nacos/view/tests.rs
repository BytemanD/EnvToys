//! Nacos 视图层单元测试。

use super::*;
use crate::core::winsw::GRACE_PERIOD;
use crate::plugins::nacos::table::{row_action_disabled, start_disabled, stop_disabled};
use std::time::Duration;

#[test]
fn disabled_matrix_by_status() {
    // 本行进行中：所有行按钮均禁用，与服务状态无关。
    for status in [
        ServiceStatus::Unknown,
        ServiceStatus::Running,
        ServiceStatus::Stopped,
        ServiceStatus::Starting,
        ServiceStatus::Stopping,
    ] {
        assert!(start_disabled(true, status));
        assert!(stop_disabled(true, status));
        assert!(row_action_disabled(true, status));
    }

    // Running：启动禁用，关闭可点，卸载 / 删除可点。
    assert!(start_disabled(false, ServiceStatus::Running));
    assert!(!stop_disabled(false, ServiceStatus::Running));
    assert!(!row_action_disabled(false, ServiceStatus::Running));

    // Stopped：关闭禁用，启动可点，卸载 / 删除可点。
    assert!(!start_disabled(false, ServiceStatus::Stopped));
    assert!(stop_disabled(false, ServiceStatus::Stopped));
    assert!(!row_action_disabled(false, ServiceStatus::Stopped));

    // Unknown：启动 / 关闭 / 卸载 / 删除均可点。
    assert!(!start_disabled(false, ServiceStatus::Unknown));
    assert!(!stop_disabled(false, ServiceStatus::Unknown));
    assert!(!row_action_disabled(false, ServiceStatus::Unknown));

    // 过渡态：启停与卸载 / 删除全部禁用。
    for status in [ServiceStatus::Starting, ServiceStatus::Stopping] {
        assert!(start_disabled(false, status));
        assert!(stop_disabled(false, status));
        assert!(row_action_disabled(false, status));
    }
}

#[test]
fn success_terminal_is_action_specific() {
    assert!(is_success_terminal(
        InstanceAction::Start,
        ServiceStatus::Running
    ));
    assert!(!is_success_terminal(
        InstanceAction::Start,
        ServiceStatus::Stopped
    ));
    assert!(is_success_terminal(
        InstanceAction::Stop,
        ServiceStatus::Stopped
    ));
    assert!(!is_success_terminal(
        InstanceAction::Stop,
        ServiceStatus::Running
    ));
    for status in [
        ServiceStatus::Unknown,
        ServiceStatus::Starting,
        ServiceStatus::Stopping,
    ] {
        assert!(!is_success_terminal(InstanceAction::Start, status));
        assert!(!is_success_terminal(InstanceAction::Stop, status));
    }
    assert!(!is_non_terminal(ServiceStatus::Running));
    assert!(!is_non_terminal(ServiceStatus::Stopped));
    assert!(is_non_terminal(ServiceStatus::Starting));
    assert!(is_non_terminal(ServiceStatus::Stopping));
    assert!(is_non_terminal(ServiceStatus::Unknown));
}

#[test]
fn stale_terminal_state_ignored_during_grace_then_converges() {
    let early = Duration::from_secs(2);
    let late = GRACE_PERIOD + Duration::from_secs(1);

    // WinSW --no-wait 启动后首轮仍报 Stopped：宽限期内继续轮询并显示「启动中」。
    assert!(should_continue_polling(
        InstanceAction::Start,
        ServiceStatus::Stopped,
        early,
        POLL_TIMEOUT
    ));
    assert_eq!(
        display_status_during_action(InstanceAction::Start, ServiceStatus::Stopped, early),
        ServiceStatus::Starting
    );
    // 宽限期后仍 Stopped 才判启动失败。
    assert!(!should_continue_polling(
        InstanceAction::Start,
        ServiceStatus::Stopped,
        late,
        POLL_TIMEOUT
    ));
    assert_eq!(
        display_status_during_action(InstanceAction::Start, ServiceStatus::Stopped, late),
        ServiceStatus::Stopped
    );

    // WinSW --no-wait 关闭后首轮仍报 Running：宽限期内继续轮询并显示「关闭中」。
    assert!(should_continue_polling(
        InstanceAction::Stop,
        ServiceStatus::Running,
        early,
        POLL_TIMEOUT
    ));
    assert_eq!(
        display_status_during_action(InstanceAction::Stop, ServiceStatus::Running, early),
        ServiceStatus::Stopping
    );
    // 宽限期后仍 Running 才判关闭未完成。
    assert!(!should_continue_polling(
        InstanceAction::Stop,
        ServiceStatus::Running,
        late,
        POLL_TIMEOUT
    ));
    assert_eq!(
        display_status_during_action(InstanceAction::Stop, ServiceStatus::Running, late),
        ServiceStatus::Running
    );
}

#[test]
fn target_terminal_and_timeout_end_polling() {
    for (action, target) in [
        (InstanceAction::Start, ServiceStatus::Running),
        (InstanceAction::Stop, ServiceStatus::Stopped),
    ] {
        assert!(!should_continue_polling(
            action,
            target,
            Duration::from_secs(1),
            POLL_TIMEOUT
        ));
        assert_eq!(
            display_status_during_action(action, target, Duration::from_secs(1)),
            target
        );
        for transient in [
            ServiceStatus::Starting,
            ServiceStatus::Stopping,
            ServiceStatus::Unknown,
        ] {
            assert!(should_continue_polling(
                action,
                transient,
                GRACE_PERIOD + Duration::from_secs(1),
                POLL_TIMEOUT
            ));
            assert!(!should_continue_polling(
                action,
                transient,
                POLL_TIMEOUT,
                POLL_TIMEOUT
            ));
        }
    }
    assert!(GRACE_PERIOD < POLL_TIMEOUT);
    assert!(POLL_INTERVAL < GRACE_PERIOD);
}
