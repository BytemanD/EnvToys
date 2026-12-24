//! Apache Maven 多版本归档安装与管理模块。
//!
//! 与 JDK 同构：从 Apache 官方归档（或国内镜像 / 本地 zip）获取 `*-bin.zip`，
//! 校验官方 `.sha512`，解压到「存储目录」下的 `apps/maven`，写入 SQLite；
//! 默认版本写入用户级 `MAVEN_HOME` / PATH，并提供基础 `settings.xml` 管理。

pub mod config_service;
pub mod feed;
pub mod models;
pub mod service;
pub mod store;
pub mod table;
pub mod view;
