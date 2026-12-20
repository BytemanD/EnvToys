//! Data models for the pip plugin; JSON field names stay compatible with the Kotlin app.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PythonEnvironment {
    pub id: String,
    pub name: String,
    pub python_path: String,
    pub python_version: String,
    pub pip_version: String,
    pub manager: String,
}

impl Default for PythonEnvironment {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            python_path: String::new(),
            python_version: String::new(),
            pip_version: String::new(),
            manager: "uv".to_string(),
        }
    }
}

impl PythonEnvironment {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        python_path: impl Into<String>,
        python_version: impl Into<String>,
        pip_version: impl Into<String>,
        manager: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            python_path: python_path.into(),
            python_version: python_version.into(),
            pip_version: pip_version.into(),
            manager: manager.into(),
        }
    }
}

/// Entry from `pip list --format=json` / `uv pip list --format=json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipPackage {
    pub name: String,
    pub version: String,
    #[serde(rename = "editable_project_location")]
    pub editable_project_location: Option<String>,
    pub location: Option<String>,
}

/// Entry from `pip list --outdated --format=json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutdatedPackage {
    pub name: String,
    pub version: String,
    #[serde(rename = "latest_version")]
    pub latest_version: String,
    #[serde(rename = "latest_filetype")]
    pub latest_filetype: Option<String>,
}

/// Row displayed in the package table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRow {
    pub name: String,
    pub version: String,
    pub latest_version: Option<String>,
    pub location: Option<String>,
}

impl PackageRow {
    pub fn upgradable(&self) -> bool {
        self.latest_version
            .as_deref()
            .is_some_and(|latest| !latest.trim().is_empty() && latest != self.version)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PyPiPackageInfo {
    pub name: String,
    pub latest_version: String,
    pub summary: String,
    pub requires_python: String,
    pub versions: Vec<String>,
}

/// Parsed metadata from `uv pip show --python <path> <name>`.
///
/// Missing fields stay empty; the UI skips empty values instead of inventing them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackageDetails {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub home_page: String,
    pub author: String,
    pub location: String,
    pub requires: String,
    pub required_by: String,
}

/// On-disk shape of `pip-envs.json`: `{ "envs": [ ... ] }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct EnvStore {
    pub envs: Vec<PythonEnvironment>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_environment_uses_camel_case_keys() {
        let env = PythonEnvironment::new("id-1", "My Venv", "C:/venv/Scripts/python.exe", "3.12.1", "uv 0.14.0", "uv");
        let value = serde_json::to_value(&env).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "id": "id-1",
                "name": "My Venv",
                "pythonPath": "C:/venv/Scripts/python.exe",
                "pythonVersion": "3.12.1",
                "pipVersion": "uv 0.14.0",
                "manager": "uv"
            })
        );
        let parsed: PythonEnvironment = serde_json::from_value(serde_json::json!({
            "id": "id-2",
            "name": "Other",
            "pythonPath": "/usr/bin/python3",
            "pythonVersion": "3.11.0",
            "pipVersion": "",
            "manager": "uv",
            "unknownField": 42
        }))
        .unwrap();
        assert_eq!(parsed.manager, "uv");
        assert_eq!(parsed.python_path, "/usr/bin/python3");

        let tolerant: PythonEnvironment =
            serde_json::from_str(r#"{"pythonPath":"/opt/py/bin/python"}"#).unwrap();
        assert_eq!(tolerant.python_path, "/opt/py/bin/python");
        assert_eq!(tolerant.manager, "uv");
    }

    #[test]
    fn pip_and_outdated_models_tolerate_extra_fields() {
        let installed: Vec<PipPackage> = serde_json::from_str(
            r#"[
                {"name":"requests","version":"2.31.0","editable_project_location":"/src/req","location":"/venv/lib/site-packages","installer":"pip"},
                {"name":"localpkg","version":"0.1.0","editable_project_location":"/src/local"}
            ]"#,
        )
        .unwrap();
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[0].editable_project_location.as_deref(), Some("/src/req"));
        assert_eq!(installed[0].location.as_deref(), Some("/venv/lib/site-packages"));
        assert_eq!(installed[1].editable_project_location.as_deref(), Some("/src/local"));
        assert_eq!(installed[1].location, None);

        let outdated: Vec<OutdatedPackage> = serde_json::from_str(
            r#"[{"name":"requests","version":"2.31.0","latest_version":"2.32.3","latest_filetype":"wheel","extra":true}]"#,
        )
        .unwrap();
        assert_eq!(outdated[0].latest_version, "2.32.3");
        assert_eq!(outdated[0].latest_filetype.as_deref(), Some("wheel"));
    }

    #[test]
    fn package_row_upgradable_and_serde() {
        let row = PackageRow {
            name: "requests".into(),
            version: "2.31.0".into(),
            latest_version: Some("2.32.3".into()),
            location: Some("/venv/site-packages".into()),
        };
        assert!(row.upgradable());
        let value = serde_json::to_value(&row).unwrap();
        assert_eq!(value["latestVersion"], "2.32.3");
        assert_eq!(value["location"], "/venv/site-packages");

        let same = PackageRow {
            latest_version: Some("2.31.0".into()),
            ..row.clone()
        };
        assert!(!same.upgradable());
        for latest in [None, Some(String::new()), Some("   ".to_string())] {
            let none = PackageRow {
                latest_version: latest,
                ..row.clone()
            };
            assert!(!none.upgradable());
        }
    }

    #[test]
    fn pypi_info_uses_camel_case_keys() {
        let info = PyPiPackageInfo {
            name: "requests".into(),
            latest_version: "2.32.3".into(),
            summary: "HTTP for Humans".into(),
            requires_python: ">=3.8".into(),
            versions: vec!["2.32.3".into(), "2.31.0".into()],
        };
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(value["latestVersion"], "2.32.3");
        assert_eq!(value["requiresPython"], ">=3.8");
        assert_eq!(value["versions"][0], "2.32.3");
    }

    #[test]
    fn env_store_roundtrip_and_tolerant_defaults() {
        assert_eq!(serde_json::from_str::<EnvStore>("{}").unwrap().envs, Vec::new());
        assert_eq!(
            serde_json::from_str::<EnvStore>(r#"{"envs":[],"unknown":true}"#).unwrap().envs,
            Vec::new()
        );
        let env = PythonEnvironment::new("id", "Name", "/path/python", "3.12", "uv 0.14.0", "uv");
        let store = EnvStore { envs: vec![env.clone()] };
        let json = serde_json::to_string(&store).unwrap();
        assert!(json.contains("\"envs\""));
        assert!(json.contains("\"pythonPath\""));
        let back: EnvStore = serde_json::from_str(&json).unwrap();
        assert_eq!(back.envs, vec![env]);
    }
}
