//! JDK 多版本安装与管理模块。
//!
//! 采用 JetBrains 式归档安装：从目录源（或本地 zip）下载 zip、校验 SHA-256、
//! 解压到指定目录并写入 SQLite，不运行 exe 安装器、不写注册表。

pub mod config_service;
pub mod feed;
pub mod models;
pub mod service;
pub mod store;
pub mod table;
pub mod view;
