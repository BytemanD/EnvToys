//! MySQL 视图层单元测试。

use super::*;
use crate::plugins::mysql::table::{row_action_disabled, start_disabled, stop_disabled};

#[test]
fn disabled_matrix_by_status() {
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

    assert!(start_disabled(false, ServiceStatus::Running));
    assert!(!stop_disabled(false, ServiceStatus::Running));
    assert!(!row_action_disabled(false, ServiceStatus::Running));

    assert!(!start_disabled(false, ServiceStatus::Stopped));
    assert!(stop_disabled(false, ServiceStatus::Stopped));
    assert!(!row_action_disabled(false, ServiceStatus::Stopped));

    assert!(!start_disabled(false, ServiceStatus::Unknown));
    assert!(!stop_disabled(false, ServiceStatus::Unknown));
    assert!(!row_action_disabled(false, ServiceStatus::Unknown));

    for status in [ServiceStatus::Starting, ServiceStatus::Stopping] {
        assert!(start_disabled(false, status));
        assert!(stop_disabled(false, status));
        assert!(row_action_disabled(false, status));
    }
}
