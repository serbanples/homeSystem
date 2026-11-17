//! Client-supplied paths. Everything that touches the filesystem goes through
//! [`DrivePath`] (lexical validation) and then `Storage::locate` (symlink-safe
//! resolution), so a path can never escape its space.

use std::path::{Path, PathBuf};

use hs_core::AppError;

const MAX_COMPONENT_BYTES: usize = 255;
const MAX_PATH_BYTES: usize = 4096;

/// A validated path inside a space: `/` or `/a/b/c` with no `.`, `..`, empty or
/// control-character components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrivePath {
    components: Vec<String>,
}

impl DrivePath {
    pub fn root() -> Self {
        Self {
            components: Vec::new(),
        }
    }

    pub fn parse(raw: &str) -> Result<Self, AppError> {
        let invalid = |why: &str| {
            AppError::bad_request(format!("invalid path: {why}")).with_field("path", why)
        };
        if !raw.starts_with('/') {
            return Err(invalid("must start with '/'"));
        }
        if raw.len() > MAX_PATH_BYTES {
            return Err(invalid("too long"));
        }
        let mut components = Vec::new();
        for part in raw.split('/').filter(|p| !p.is_empty()) {
            if part == "." || part == ".." {
                return Err(invalid("'.' and '..' are not allowed"));
            }
            if part.len() > MAX_COMPONENT_BYTES {
                return Err(invalid("a name is longer than 255 bytes"));
            }
            if part.chars().any(|c| c.is_control() || c == '\\') {
                return Err(invalid("names can't contain control characters or '\\'"));
            }
            components.push(part.to_owned());
        }
        Ok(Self { components })
    }

    pub fn is_root(&self) -> bool {
        self.components.is_empty()
    }

    /// Last component; `None` for the root.
    pub fn name(&self) -> Option<&str> {
        self.components.last().map(String::as_str)
    }

    /// Parent folder; `None` for the root.
    pub fn parent(&self) -> Option<Self> {
        (!self.is_root()).then(|| Self {
            components: self.components[..self.components.len() - 1].to_vec(),
        })
    }

    pub fn join(&self, name: &str) -> Self {
        let mut components = self.components.clone();
        components.push(name.to_owned());
        Self { components }
    }

    /// `other` (relative to `self`) appended to `self`.
    pub fn append(&self, other: &Self) -> Self {
        let mut components = self.components.clone();
        components.extend(other.components.iter().cloned());
        Self { components }
    }

    /// `self` relative to `base`, if it is `base` or inside it.
    pub fn strip_prefix(&self, base: &Self) -> Option<Self> {
        self.starts_with(base).then(|| Self {
            components: self.components[base.components.len()..].to_vec(),
        })
    }

    /// True if `self` is `other` or inside it.
    pub fn starts_with(&self, other: &Self) -> bool {
        self.components.starts_with(&other.components)
    }

    /// Lexical join onto `root` (no filesystem access, no symlink checks).
    pub fn under(&self, root: &Path) -> PathBuf {
        let mut path = root.to_path_buf();
        path.extend(&self.components);
        path
    }
}

impl std::fmt::Display for DrivePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_root() {
            return f.write_str("/");
        }
        for c in &self.components {
            write!(f, "/{c}")?;
        }
        Ok(())
    }
}
