pub mod typescript;

use anyhow::{Result, bail};
use std::path::Path;

use crate::engine::Changes;

#[derive(Debug, Clone, Copy)]
pub enum TargetLang {
    TypeScript,
    Tsx,
}

#[derive(Debug, Clone, Copy)]
pub struct LensOptions {
    pub unwrap_try: bool,
    pub strip_noise: bool,
    pub fold_imports: bool,
    pub annotate: bool,
}

impl TargetLang {
    pub fn from_path(path: &Path) -> Result<Self> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("ts") => Ok(Self::TypeScript),
            Some("tsx") => Ok(Self::Tsx),
            other => bail!("Unsupported file extension: {:?}", other),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::TypeScript => "ts",
            Self::Tsx => "tsx",
        }
    }
}

pub fn collect_changes(lang: TargetLang, source: &str, opts: &LensOptions) -> Result<Changes> {
    match lang {
        TargetLang::TypeScript => typescript::collect_changes(source, false, opts),
        TargetLang::Tsx => typescript::collect_changes(source, true, opts),
    }
}
