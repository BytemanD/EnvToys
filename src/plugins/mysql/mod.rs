//! MySQL 模块：离线 zip 部署、WinSW 服务生命周期管理与多版本共存。
//!
//! 与 Nacos 保持同一分层与交互方式：`models` 数据结构、`config_service` 偏好读写、
//! `service` 命令封装 / 解压 / 初始化 / xml 生成，`store` SQLite 持久化，
//! `table` DataTable 代理，`view` 界面状态与异步调度。

pub mod config_service;
pub mod feed;
pub mod models;
pub mod service;
pub mod store;
pub mod table;
pub mod view;
