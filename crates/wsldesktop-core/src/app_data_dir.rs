use std::path::{Path, PathBuf};

use crate::error::{DomainError, DomainResult, ErrorKind, IoOperation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppDataSource {
    CommandLine,
    Environment,
    Portable,
    LocalAppData,
}

#[derive(Clone, Debug)]
pub struct AppDataDirOptions {
    exe_dir: PathBuf,
    local_app_data: PathBuf,
    cli_path: Option<PathBuf>,
    env_path: Option<PathBuf>,
    portable_flag: bool,
    data_dir_exists: bool,
}

impl AppDataDirOptions {
    pub fn new(exe_dir: impl Into<PathBuf>, local_app_data: impl Into<PathBuf>) -> Self {
        Self {
            exe_dir: exe_dir.into(),
            local_app_data: local_app_data.into(),
            cli_path: None,
            env_path: None,
            portable_flag: false,
            data_dir_exists: false,
        }
    }

    pub fn with_cli_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.cli_path = Some(path.into());
        self
    }

    pub fn with_env_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.env_path = Some(path.into());
        self
    }

    pub fn with_portable_flag(mut self, exists: bool) -> Self {
        self.portable_flag = exists;
        self
    }

    pub fn with_data_dir_exists(mut self, exists: bool) -> Self {
        self.data_dir_exists = exists;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDataDir {
    path: PathBuf,
    source: AppDataSource,
}

impl AppDataDir {
    pub fn resolve(options: &AppDataDirOptions) -> DomainResult<Self> {
        let (path, source) = if let Some(path) = &options.cli_path {
            (path.clone(), AppDataSource::CommandLine)
        } else if let Some(path) = &options.env_path {
            (path.clone(), AppDataSource::Environment)
        } else if options.portable_flag || options.data_dir_exists {
            require_path(&options.exe_dir)?;
            (options.exe_dir.join("data"), AppDataSource::Portable)
        } else {
            require_path(&options.local_app_data)?;
            (
                options.local_app_data.join("WSLDesktop"),
                AppDataSource::LocalAppData,
            )
        };
        require_path(&path)?;
        Ok(Self { path, source })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn source(&self) -> AppDataSource {
        self.source
    }

    pub fn is_portable(&self) -> bool {
        self.source == AppDataSource::Portable
    }

    pub fn prepare(&self) -> DomainResult<()> {
        std::fs::create_dir_all(&self.path)
            .map_err(|error| DomainError::io(IoOperation::CreateDirectory, &self.path, &error))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElevatedIpcDir(PathBuf);

impl ElevatedIpcDir {
    pub fn new(local_app_data: impl AsRef<Path>) -> DomainResult<Self> {
        require_path(local_app_data.as_ref())?;
        Ok(Self(
            local_app_data.as_ref().join("WSLDesktop/elevated-ipc"),
        ))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

fn require_path(path: &Path) -> DomainResult<()> {
    if path.as_os_str().is_empty() {
        return Err(DomainError::new(ErrorKind::InvalidPath {
            path: path.to_owned(),
        }));
    }
    Ok(())
}
