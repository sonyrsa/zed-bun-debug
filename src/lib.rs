use std::fs;
use zed_extension_api::{
    self as zed, serde_json, DebugAdapterBinary, DebugConfig, DebugRequest, DebugScenario,
    DebugTaskDefinition, DownloadedFileType, GithubReleaseOptions, Result,
    StartDebuggingRequestArguments, StartDebuggingRequestArgumentsRequest, Worktree,
};

const GITHUB_REPO: &str = "sonyrsa/zed-bun-debug";
const SHIM_ASSET_NAME: &str = "bun-dap-shim.js";

struct BunDebugExtension {
    cached_shim_path: Option<String>,
}

impl BunDebugExtension {
    fn ensure_shim_path(&mut self) -> Result<String> {
        if let Some(path) = &self.cached_shim_path {
            if fs::metadata(path).is_ok_and(|stat| stat.is_file()) {
                return Ok(path.clone());
            }
        }

        let release = zed::latest_github_release(
            GITHUB_REPO,
            GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        )?;

        let asset = release
            .assets
            .iter()
            .find(|a| a.name == SHIM_ASSET_NAME)
            .ok_or_else(|| {
                format!(
                    "Release '{}' in {GITHUB_REPO} is missing asset '{SHIM_ASSET_NAME}'",
                    release.version
                )
            })?;

        let version_dir = format!("bun-dap-shim-{}", release.version);
        fs::create_dir_all(&version_dir)
            .map_err(|e| format!("Failed to create directory '{version_dir}': {e}"))?;

        let shim_path = format!("{version_dir}/{SHIM_ASSET_NAME}");

        if !fs::metadata(&shim_path).is_ok_and(|stat| stat.is_file()) {
            zed::download_file(
                &asset.download_url,
                &shim_path,
                DownloadedFileType::Uncompressed,
            )
            .map_err(|e| format!("Failed to download {SHIM_ASSET_NAME}: {e}"))?;

            if let Ok(entries) = fs::read_dir(".") {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("bun-dap-shim-") && name != version_dir {
                        let _ = fs::remove_dir_all(entry.path());
                    }
                }
            }
        }

        self.cached_shim_path = Some(shim_path.clone());
        Ok(shim_path)
    }
}

impl zed::Extension for BunDebugExtension {
    fn new() -> Self {
        Self {
            cached_shim_path: None,
        }
    }

    fn get_dap_binary(
        &mut self,
        _adapter_name: String,
        config: DebugTaskDefinition,
        user_provided_debug_adapter_path: Option<String>,
        _worktree: &Worktree,
    ) -> Result<DebugAdapterBinary> {
        let shim_path = match user_provided_debug_adapter_path {
            Some(path) => path,
            None => {
                let rel_path = self.ensure_shim_path()?;
                // WASI fs uses paths relative to the extension work dir, while the host spawns node outside it.
                let mut abs_path = std::env::current_dir()
                    .map_err(|e| format!("Failed to get extension working directory: {e}"))?
                    .join(&rel_path)
                    .to_string_lossy()
                    .to_string();
                if matches!(zed::current_platform().0, zed::Os::Windows) {
                    if let Some(stripped) = abs_path.strip_prefix('/') {
                        abs_path = stripped.to_string();
                    }
                }
                abs_path
            }
        };

        let node_bin = zed::node_binary_path()?;

        let parsed: serde_json::Value = serde_json::from_str(&config.config)
            .map_err(|e| format!("Invalid Bun debug config JSON: {e}"))?;

        let request = match parsed.get("request").and_then(|v| v.as_str()) {
            Some("attach") => StartDebuggingRequestArgumentsRequest::Attach,
            _ => StartDebuggingRequestArgumentsRequest::Launch,
        };

        Ok(DebugAdapterBinary {
            command: Some(node_bin),
            arguments: vec![shim_path],
            envs: vec![],
            cwd: None,
            connection: None,
            request_args: StartDebuggingRequestArguments {
                configuration: config.config,
                request,
            },
        })
    }

    fn dap_request_kind(
        &mut self,
        _adapter_name: String,
        config: serde_json::Value,
    ) -> Result<StartDebuggingRequestArgumentsRequest> {
        match config.get("request").and_then(|v| v.as_str()) {
            Some("attach") => Ok(StartDebuggingRequestArgumentsRequest::Attach),
            Some("launch") | None => Ok(StartDebuggingRequestArgumentsRequest::Launch),
            Some(other) => Err(format!(
                "Invalid request '{other}' for Bun adapter; expected 'launch' or 'attach'"
            )),
        }
    }

    fn dap_config_to_scenario(&mut self, config: DebugConfig) -> Result<DebugScenario> {
        let mut obj = serde_json::Map::new();
        match config.request {
            DebugRequest::Launch(launch) => {
                obj.insert("request".into(), "launch".into());
                obj.insert("program".into(), launch.program.into());
                if let Some(cwd) = launch.cwd {
                    obj.insert("cwd".into(), cwd.into());
                }
                if !launch.args.is_empty() {
                    obj.insert("args".into(), launch.args.into());
                }
            }
            DebugRequest::Attach(_) => {
                obj.insert("request".into(), "attach".into());
                obj.insert("url".into(), "ws://localhost:6499/".into());
            }
        }
        Ok(DebugScenario {
            adapter: config.adapter,
            label: config.label,
            build: None,
            config: serde_json::Value::Object(obj).to_string(),
            tcp_connection: None,
        })
    }
}

zed::register_extension!(BunDebugExtension);
