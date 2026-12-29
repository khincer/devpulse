use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Result as IoResult},
    path::{Component, Path, PathBuf},
};

use devpulse_core::{
    CoreError, TerraformDependency, TerraformNode, TerraformNodeKind, TerraformTopology,
    TerraformTopologyWarning as Warning,
};
use hcl_edit::{
    Ident,
    expr::{Expression, ForExpr, Traversal, TraversalOperator},
    structure::{Block, BlockLabel, Body, Structure},
    template::ForTemplateExpr,
    visit::{self, Visit},
};
use zeroize::Zeroizing;

use crate::{environment::open_local_file, terraform_discovery::discover_terraform_modules};

const MAX_DIRECTORY_ENTRIES: usize = 4_096;
const MAX_FILES: usize = 64;
const MAX_FILE_BYTES: usize = 128 * 1024;
const MAX_MODULE_BYTES: usize = 1024 * 1024;
const MAX_NODES: usize = 256;
const MAX_EDGES: usize = 1024;
const MAX_LABEL_BYTES: usize = 128;
const MAX_PATH_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerraformRootStatus {
    ConfigurationRead,
    Warnings,
    NoRootConfiguration,
}

/// What a project-wide check found. Configuration being present says nothing about whether it
/// is initialized or deployed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerraformInspection {
    pub root: TerraformRootStatus,
    /// Directories below the root that hold configuration, reusable modules included.
    pub nested: u32,
    pub incomplete: bool,
}

struct ModuleInspection {
    found_native_files: bool,
    topology: TerraformTopology,
}

pub fn inspect_terraform_root(root: &Path) -> Result<TerraformRootStatus, CoreError> {
    let module = module_path(root, "")?;
    let inspection = inspect_module(root, &module)?;
    Ok(if !inspection.topology.warnings.is_empty() {
        TerraformRootStatus::Warnings
    } else if inspection.found_native_files {
        TerraformRootStatus::ConfigurationRead
    } else {
        TerraformRootStatus::NoRootConfiguration
    })
}

pub fn inspect_terraform_project(root: &Path) -> Result<TerraformInspection, CoreError> {
    let modules = discover_terraform_modules(root)?;
    let nested = modules
        .directories
        .iter()
        .filter(|directory| !directory.is_empty())
        .count();
    Ok(TerraformInspection {
        root: if nested < modules.directories.len() {
            inspect_terraform_root(root)?
        } else {
            TerraformRootStatus::NoRootConfiguration
        },
        nested: nested as u32,
        incomplete: modules.incomplete,
    })
}

pub async fn inspect_terraform_topology(
    root: &Path,
    module_dir: Option<&str>,
) -> Result<TerraformTopology, CoreError> {
    let module = module_path(root, module_dir.unwrap_or_default())?;
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        inspect_module(&root, &module).map(|result| result.topology)
    })
    .await
    .map_err(|_| CoreError::InvalidProjectFolder)?
}

fn module_path(root: &Path, requested: &str) -> Result<PathBuf, CoreError> {
    #[cfg(windows)]
    if !crate::folders::local_drive(root) {
        return Err(CoreError::InvalidProjectFolder);
    }
    if !root.is_absolute()
        || requested.len() > MAX_PATH_BYTES
        || requested.chars().any(|c| c == ':' || c.is_control())
    {
        return Err(CoreError::InvalidProjectFolder);
    }
    let mut module = root.to_owned();
    for component in Path::new(requested).components() {
        match component {
            Component::Normal(part) => module.push(part),
            Component::CurDir => {}
            _ => return Err(CoreError::InvalidProjectFolder),
        }
    }
    Ok(module)
}

fn inspect_module(root: &Path, module: &Path) -> Result<ModuleInspection, CoreError> {
    if !resolved_to_self(root) || !resolved_to_self(module) {
        return Err(CoreError::InvalidProjectFolder);
    }
    let entries = fs::read_dir(module).map_err(|_| CoreError::InvalidProjectFolder)?;
    let mut warnings = BTreeSet::new();
    let mut files = Vec::new();
    for (position, entry) in entries.enumerate() {
        if position == MAX_DIRECTORY_ENTRIES {
            warnings.insert(Warning::InputLimit);
            break;
        }
        let Ok(entry) = entry else {
            warnings.insert(Warning::UnreadableFile);
            continue;
        };
        let filename = entry.file_name();
        let encoded = filename.as_encoded_bytes();
        if encoded.starts_with(b".")
            || !(encoded.ends_with(b".tf") || encoded.ends_with(b".tf.json"))
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            warnings.insert(Warning::UnreadableFile);
            continue;
        };
        if plain_directory(&metadata) {
            continue;
        }
        let Some(name) = filename.to_str() else {
            warnings.insert(Warning::UnreadableFile);
            continue;
        };
        if name.ends_with(".tf.json") || name == "override.tf" || name.ends_with("_override.tf") {
            warnings.insert(Warning::UnsupportedFiles);
        } else {
            files.push(filename);
        }
    }
    let found_native_files = !files.is_empty();
    files.sort_unstable();
    if files.len() > MAX_FILES {
        warnings.insert(Warning::InputLimit);
        files.truncate(MAX_FILES);
    }

    let mut declarations = BTreeMap::new();
    let mut remaining_bytes = MAX_MODULE_BYTES;
    for filename in files {
        let limit = remaining_bytes.min(MAX_FILE_BYTES);
        if limit == 0 {
            warnings.insert(Warning::InputLimit);
            break;
        }
        let path = module.join(filename);
        let Some(file) = open_local_file(&path) else {
            warnings.insert(Warning::UnreadableFile);
            continue;
        };
        let mut bytes = Zeroizing::new(Vec::new());
        let read: IoResult<_> = file.take(limit as u64 + 1).read_to_end(&mut bytes);
        if read.is_err() {
            warnings.insert(Warning::UnreadableFile);
            continue;
        }
        remaining_bytes = remaining_bytes.saturating_sub(bytes.len());
        if bytes.len() > limit {
            warnings.insert(Warning::InputLimit);
            continue;
        }
        let Some(body) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|source| source.trim_start_matches('\u{feff}').parse::<Body>().ok())
        else {
            warnings.insert(Warning::InvalidSyntax);
            continue;
        };
        collect_declarations(body, &mut declarations, &mut warnings);
    }
    if !resolved_to_self(module) {
        return Err(CoreError::InvalidProjectFolder);
    }
    Ok(ModuleInspection {
        found_native_files,
        topology: make_graph(declarations, warnings),
    })
}

fn plain_directory(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    metadata.is_dir()
}

fn resolved_to_self(path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|resolved| resolved == path)
}

fn collect_declarations(
    body: Body,
    declarations: &mut BTreeMap<String, (TerraformNodeKind, Body)>,
    warnings: &mut BTreeSet<Warning>,
) {
    for structure in body {
        let Structure::Block(block) = structure else {
            warnings.insert(Warning::UnsupportedDeclaration);
            continue;
        };
        let kind = match block.ident.as_str() {
            "resource" => TerraformNodeKind::Resource,
            "data" => TerraformNodeKind::DataSource,
            "module" => TerraformNodeKind::Module,
            "terraform" | "variable" | "locals" | "output" | "provider" => continue,
            _ => {
                warnings.insert(Warning::UnsupportedDeclaration);
                continue;
            }
        };
        let Some(address) = address(kind, &block.labels) else {
            warnings.insert(Warning::UnsupportedDeclaration);
            continue;
        };
        if declarations.contains_key(&address) {
            warnings.insert(Warning::DuplicateDeclaration);
        } else if declarations.len() >= MAX_NODES {
            warnings.insert(Warning::GraphLimit);
        } else {
            declarations.insert(address, (kind, block.body));
        }
    }
}

fn address(kind: TerraformNodeKind, labels: &[BlockLabel]) -> Option<String> {
    let parts: Vec<_> = labels.iter().map(BlockLabel::as_str).collect();
    if !parts
        .iter()
        .all(|part| part.len() <= MAX_LABEL_BYTES && Ident::try_new(*part).is_ok())
    {
        return None;
    }
    match (kind, parts.as_slice()) {
        (TerraformNodeKind::Resource, [ty, name]) if !is_reserved(ty) => {
            Some(format!("{ty}.{name}"))
        }
        (TerraformNodeKind::DataSource, [ty, name]) => Some(format!("data.{ty}.{name}")),
        (TerraformNodeKind::Module, [name]) => Some(format!("module.{name}")),
        _ => None,
    }
}

fn is_reserved(name: &str) -> bool {
    matches!(
        name,
        "var" | "local" | "path" | "count" | "each" | "self" | "terraform"
    )
}

fn make_graph(
    declarations: BTreeMap<String, (TerraformNodeKind, Body)>,
    mut warnings: BTreeSet<Warning>,
) -> TerraformTopology {
    let mut dependencies = Vec::new();
    for (dependent, (_, body)) in &declarations {
        let mut references = References {
            known: &declarations,
            found: BTreeSet::new(),
            locals: Vec::new(),
        };
        references.visit_body(body);
        for dependency in references.found {
            if dependencies.len() >= MAX_EDGES {
                warnings.insert(Warning::GraphLimit);
                break;
            }
            dependencies.push(TerraformDependency {
                dependent: dependent.clone(),
                dependency,
            });
        }
    }
    let nodes = declarations
        .into_iter()
        .map(|(address, (kind, _))| TerraformNode { address, kind })
        .collect();
    TerraformTopology {
        nodes,
        dependencies,
        warnings: warnings.into_iter().collect(),
    }
}

struct References<'a> {
    known: &'a BTreeMap<String, (TerraformNodeKind, Body)>,
    found: BTreeSet<String>,
    locals: Vec<String>,
}

impl References<'_> {
    fn scoped(&mut self, key: Option<&str>, value: &str, visit: impl FnOnce(&mut Self)) {
        let previous_depth = self.locals.len();
        self.locals.extend(key.map(str::to_owned));
        self.locals.push(value.to_owned());
        visit(self);
        self.locals.truncate(previous_depth);
    }
}

impl Visit for References<'_> {
    fn visit_traversal(&mut self, traversal: &Traversal) {
        if let Some(target) = referenced_address(traversal, &self.locals)
            && self.known.contains_key(&target)
        {
            self.found.insert(target);
        }
        visit::visit_traversal(self, traversal);
    }

    fn visit_for_expr(&mut self, node: &ForExpr) {
        self.visit_expr(&node.intro.collection_expr);
        self.scoped(
            node.intro.key_var.as_ref().map(|key| key.as_str()),
            node.intro.value_var.as_str(),
            |refs| {
                if let Some(key) = &node.key_expr {
                    refs.visit_expr(key);
                }
                refs.visit_expr(&node.value_expr);
                if let Some(cond) = &node.cond {
                    refs.visit_expr(&cond.expr);
                }
            },
        );
    }

    fn visit_for_template_expr(&mut self, node: &ForTemplateExpr) {
        self.visit_expr(&node.collection_expr);
        self.scoped(
            node.key_var.as_ref().map(|key| key.as_str()),
            node.value_var.as_str(),
            |refs| refs.visit_template(&node.template),
        );
    }

    fn visit_block(&mut self, block: &Block) {
        let ("dynamic", [label]) = (block.ident.as_str(), block.labels.as_slice()) else {
            visit::visit_block(self, block);
            return;
        };
        let iterator = match block.body.get_attribute("iterator").map(|attr| &attr.value) {
            Some(Expression::Variable(iterator)) => iterator.as_str(),
            _ => label.as_str(),
        };
        if let Some(each) = block.body.get_attribute("for_each") {
            self.visit_expr(&each.value);
        }
        self.scoped(None, iterator, |refs| {
            for structure in &block.body {
                if matches!(structure, Structure::Attribute(attr) if matches!(attr.key.as_str(), "iterator" | "for_each"))
                {
                    continue;
                }
                refs.visit_structure(structure);
            }
        });
    }
}

fn referenced_address(traversal: &Traversal, locals: &[String]) -> Option<String> {
    let Expression::Variable(root) = &traversal.expr else {
        return None;
    };
    let root = root.as_str();
    if is_reserved(root) || locals.iter().any(|name| name == root) {
        return None;
    }
    let mut operators = traversal.operators.iter();
    let TraversalOperator::GetAttr(first) = operators.next()?.value() else {
        return None;
    };
    if root == "data" {
        let TraversalOperator::GetAttr(second) = operators.next()?.value() else {
            return None;
        };
        return Some(format!("data.{first}.{second}"));
    }
    Some(format!("{root}.{first}"))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn rejects_unc_roots_during_path_validation() {
        for root in [
            r"\\unreachable\share\project",
            r"\\?\UNC\unreachable\share\project",
        ] {
            assert_eq!(
                module_path(Path::new(root), ""),
                Err(CoreError::InvalidProjectFolder),
            );
        }
    }
}
