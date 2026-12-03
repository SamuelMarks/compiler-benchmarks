//! Automated AST audit enforcing 100% Rust documentation coverage.
//!
//! Verifies file, module, type, field, variant, function, method, and parameter docs,
//! with optional `README.md` `% doc coverage` shield updates via `CBENCH_UPDATE_DOC_SHIELD`.

use std::fs;
use std::path::{Path, PathBuf};

use compiler_benchmarks::io::StdFileSystem;
use compiler_benchmarks::{
    CoveragePercentage, CoverageShieldKind, Error, Result, sync_readme_shield,
};
use syn::visit::{self, Visit};
use syn::{
    AttrStyle, Attribute, Expr, ExprLit, Field, FnArg, ImplItem, ImplItemFn, ItemConst, ItemEnum,
    ItemFn, ItemImpl, ItemMod, ItemStatic, ItemStruct, ItemTrait, ItemType, Lit, Meta, Pat,
    Signature, TraitItem, TraitItemFn, Variant,
};

/// Collects every `.rs` source file recursively beneath `dir`.
///
/// # Arguments
///
/// * `dir` - Root directory to scan recursively for Rust source files.
/// * `out` - Accumulator vector receiving discovered `.rs` file paths.
///
/// # Errors
///
/// Returns [`Error::Io`] if reading any directory entry fails.
fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry_res in fs::read_dir(dir)? {
        let entry = entry_res?;
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(&path, out)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// Extracts concatenated documentation text of the requested attribute style (`//!` vs `///`).
///
/// # Arguments
///
/// * `attrs` - Slice of `syn` attributes attached to an AST node.
/// * `inner` - `true` to inspect inner `//!` file/module docs; `false` for outer `///` item docs.
///
/// # Returns
///
/// Returns the newline-joined documentation text extracted from matching `#[doc = "..."]` attributes.
fn extract_docs(attrs: &[Attribute], inner: bool) -> String {
    let mut lines = Vec::new();
    for attr in attrs {
        let style_matches = match attr.style {
            AttrStyle::Inner(_) => inner,
            AttrStyle::Outer => !inner,
        };
        if !style_matches || !attr.path().is_ident("doc") {
            continue;
        }
        if let Meta::NameValue(nv) = &attr.meta
            && let Expr::Lit(ExprLit {
                lit: Lit::Str(lit_str),
                ..
            }) = &nv.value
        {
            lines.push(lit_str.value());
        }
    }
    lines.join("\n")
}

/// Extracts typed non-`self` parameter identifiers from a function signature.
///
/// # Arguments
///
/// * `sig` - Parsed `syn` function signature to inspect.
///
/// # Returns
///
/// Returns the ordered list of parameter names declared by `sig`.
fn extract_param_names(sig: &Signature) -> Vec<String> {
    let mut names = Vec::new();
    for input in &sig.inputs {
        if let FnArg::Typed(pat_type) = input {
            match &*pat_type.pat {
                Pat::Ident(pat_ident) => {
                    names.push(pat_ident.ident.to_string());
                }
                _ => {
                    names.push("<destructured_pattern>".to_string());
                }
            }
        }
    }
    names
}

/// AST visitor recording total auditable items, documented items, and specific violations.
struct DocAuditVisitor {
    /// Display path of the source file currently being audited.
    file_label: String,
    /// Total number of auditable AST items and function parameters inspected.
    total_items: u64,
    /// Number of AST items and function parameters with complete documentation.
    documented_items: u64,
    /// Accumulated human-readable documentation violations.
    violations: Vec<String>,
}

impl DocAuditVisitor {
    /// Checks that an AST item possesses non-empty outer `///` documentation.
    ///
    /// # Arguments
    ///
    /// * `attrs` - Attributes attached to the AST node.
    /// * `kind` - Category label of the item (e.g., `"struct"`, `"field"`).
    /// * `name` - Identifier of the item being checked.
    fn require_outer_doc(&mut self, attrs: &[Attribute], kind: &str, name: &str) {
        self.total_items += 1;
        let doc = extract_docs(attrs, false);
        if doc.trim().is_empty() {
            self.violations.push(format!(
                "{}: missing /// doc on {kind} `{name}`",
                self.file_label
            ));
        } else {
            self.documented_items += 1;
        }
    }

    /// Checks function-level `///` docs and verifies every parameter appears under `# Arguments`.
    ///
    /// # Arguments
    ///
    /// * `attrs` - Attributes attached to the function or method.
    /// * `sig` - Signature of the function or method.
    /// * `context` - Enclosing type/trait prefix for diagnostic clarity.
    fn check_callable(&mut self, attrs: &[Attribute], sig: &Signature, context: &str) {
        let fn_name = if context.is_empty() {
            sig.ident.to_string()
        } else {
            format!("{context}::{}", sig.ident)
        };
        let doc = extract_docs(attrs, false);
        let has_fn_doc = !doc.trim().is_empty();
        self.total_items += 1;
        if has_fn_doc {
            self.documented_items += 1;
        } else {
            self.violations.push(format!(
                "{}: missing /// doc on function `{fn_name}`",
                self.file_label
            ));
        }

        let params = extract_param_names(sig);
        if !params.is_empty() {
            let has_args_section = doc.contains("# Arguments");
            if has_fn_doc && !has_args_section {
                self.violations.push(format!(
                    "{}: function `{fn_name}` has parameters {params:?} but no `# Arguments` section",
                    self.file_label
                ));
            }
            for param in params {
                self.total_items += 1;
                let needle = format!("`{param}`");
                if has_fn_doc && has_args_section && doc.contains(&needle) {
                    self.documented_items += 1;
                } else if has_fn_doc {
                    self.violations.push(format!(
                        "{}: function `{fn_name}` missing argument doc for `{param}`",
                        self.file_label
                    ));
                }
            }
        }
    }

    /// Checks every field in a struct or enum variant for outer `///` documentation.
    ///
    /// # Arguments
    ///
    /// * `fields` - Iterator of `syn` fields to inspect.
    /// * `owner` - Qualified struct or variant name owning the fields.
    fn check_fields<'a>(&mut self, fields: impl IntoIterator<Item = &'a Field>, owner: &str) {
        for (idx, field) in fields.into_iter().enumerate() {
            let label = field
                .ident
                .as_ref()
                .map_or_else(|| format!("{owner}.{idx}"), |id| format!("{owner}.{id}"));
            self.require_outer_doc(&field.attrs, "field", &label);
        }
    }
}

impl<'ast> Visit<'ast> for DocAuditVisitor {
    /// Audits module items and recurses into inline module bodies.
    ///
    /// # Arguments
    ///
    /// * `node` - Module AST node.
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        let mod_name = node.ident.to_string();
        let outer = extract_docs(&node.attrs, false);
        let is_empty_inline = node
            .content
            .as_ref()
            .is_some_and(|(_, items)| items.is_empty());
        if !is_empty_inline {
            self.total_items += 1;
            let inner_doc = extract_docs(&node.attrs, true);
            if outer.trim().is_empty() && inner_doc.trim().is_empty() {
                self.violations.push(format!(
                    "{}: missing /// doc on mod `{mod_name}`",
                    self.file_label
                ));
            } else {
                self.documented_items += 1;
            }
        }
        visit::visit_item_mod(self, node);
    }

    /// Audits struct declarations and all struct fields.
    ///
    /// # Arguments
    ///
    /// * `node` - Struct AST node.
    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        let name = node.ident.to_string();
        self.require_outer_doc(&node.attrs, "struct", &name);
        self.check_fields(&node.fields, &name);
        visit::visit_item_struct(self, node);
    }

    /// Audits enum declarations, variants, and variant fields.
    ///
    /// # Arguments
    ///
    /// * `node` - Enum AST node.
    fn visit_item_enum(&mut self, node: &'ast ItemEnum) {
        let name = node.ident.to_string();
        self.require_outer_doc(&node.attrs, "enum", &name);
        for variant in &node.variants {
            self.check_variant(&name, variant);
        }
        visit::visit_item_enum(self, node);
    }

    /// Audits trait declarations and trait items.
    ///
    /// # Arguments
    ///
    /// * `node` - Trait AST node.
    fn visit_item_trait(&mut self, node: &'ast ItemTrait) {
        let trait_name = node.ident.to_string();
        self.require_outer_doc(&node.attrs, "trait", &trait_name);
        for item in &node.items {
            match item {
                TraitItem::Fn(TraitItemFn { attrs, sig, .. }) => {
                    self.check_callable(attrs, sig, &trait_name);
                }
                TraitItem::Type(ty) => {
                    self.require_outer_doc(
                        &ty.attrs,
                        "associated type",
                        &format!("{trait_name}::{}", ty.ident),
                    );
                }
                TraitItem::Const(c) => {
                    self.require_outer_doc(
                        &c.attrs,
                        "associated const",
                        &format!("{trait_name}::{}", c.ident),
                    );
                }
                _ => {}
            }
        }
        visit::visit_item_trait(self, node);
    }

    /// Audits type alias declarations.
    ///
    /// # Arguments
    ///
    /// * `node` - Type alias AST node.
    fn visit_item_type(&mut self, node: &'ast ItemType) {
        self.require_outer_doc(&node.attrs, "type alias", &node.ident.to_string());
        visit::visit_item_type(self, node);
    }

    /// Audits constant declarations.
    ///
    /// # Arguments
    ///
    /// * `node` - Const AST node.
    fn visit_item_const(&mut self, node: &'ast ItemConst) {
        self.require_outer_doc(&node.attrs, "const", &node.ident.to_string());
        visit::visit_item_const(self, node);
    }

    /// Audits static declarations.
    ///
    /// # Arguments
    ///
    /// * `node` - Static AST node.
    fn visit_item_static(&mut self, node: &'ast ItemStatic) {
        self.require_outer_doc(&node.attrs, "static", &node.ident.to_string());
        visit::visit_item_static(self, node);
    }

    /// Audits free functions and their parameters.
    ///
    /// # Arguments
    ///
    /// * `node` - Free function AST node.
    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        self.check_callable(&node.attrs, &node.sig, "");
        visit::visit_item_fn(self, node);
    }

    /// Audits inherent and trait implementation methods, constants, and associated types.
    ///
    /// # Arguments
    ///
    /// * `node` - Implementation block AST node.
    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        let context = "impl";
        for item in &node.items {
            match item {
                ImplItem::Fn(ImplItemFn { attrs, sig, .. }) => {
                    self.check_callable(attrs, sig, context);
                }
                ImplItem::Const(c) => {
                    self.require_outer_doc(&c.attrs, "impl const", &c.ident.to_string());
                }
                ImplItem::Type(ty) => {
                    self.require_outer_doc(&ty.attrs, "impl type", &ty.ident.to_string());
                }
                _ => {}
            }
        }
        visit::visit_item_impl(self, node);
    }
}

impl DocAuditVisitor {
    /// Audits a single enum variant and all of its fields.
    ///
    /// # Arguments
    ///
    /// * `enum_name` - Name of the enclosing enum.
    /// * `variant` - Variant AST node to inspect.
    fn check_variant(&mut self, enum_name: &str, variant: &Variant) {
        let qualified = format!("{enum_name}::{}", variant.ident);
        self.require_outer_doc(&variant.attrs, "variant", &qualified);
        self.check_fields(&variant.fields, &qualified);
    }
}

/// Enforces 100% AST documentation coverage across `src/` and `tests/`.
///
/// Also updates the `% doc coverage` shield in `README.md` when `CBENCH_UPDATE_DOC_SHIELD`
/// is present in the process environment.
#[test]
fn enforce_hundred_percent_doc_coverage() -> Result<()> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_rust_files(&manifest_dir.join("src"), &mut files)?;
    collect_rust_files(&manifest_dir.join("tests"), &mut files)?;
    files.sort();

    let mut total_items: u64 = 0;
    let mut documented_items: u64 = 0;
    let mut all_violations = Vec::new();

    for path in &files {
        let rel = path
            .strip_prefix(&manifest_dir)
            .map_or_else(|_| path.display().to_string(), |p| p.display().to_string());
        let content = fs::read_to_string(path)?;
        let parsed = syn::parse_file(&content).map_err(|err| Error::ConfigValidation {
            message: format!("failed to parse {rel}: {err}"),
        })?;

        total_items += 1;
        let file_doc = extract_docs(&parsed.attrs, true);
        if file_doc.trim().is_empty() {
            all_violations.push(format!("{rel}: missing top-of-file //! documentation"));
        } else {
            documented_items += 1;
        }

        let mut visitor = DocAuditVisitor {
            file_label: rel,
            total_items: 0,
            documented_items: 0,
            violations: Vec::new(),
        };
        visitor.visit_file(&parsed);
        total_items += visitor.total_items;
        documented_items += visitor.documented_items;
        all_violations.extend(visitor.violations);
    }

    let percentage = CoveragePercentage::from_counts(documented_items, total_items)?;
    if std::env::var_os("CBENCH_UPDATE_DOC_SHIELD").is_some() {
        let fs = StdFileSystem::new();
        let readme_path = manifest_dir.join("README.md");
        sync_readme_shield(
            &fs,
            &readme_path,
            CoverageShieldKind::DocCoverage,
            percentage,
        )?;
    }

    if !all_violations.is_empty() {
        return Err(Error::ConfigValidation {
            message: format!(
                "documentation audit found {} violation(s) ({}% documented):\n{}",
                all_violations.len(),
                percentage.format_value(),
                all_violations.join("\n")
            ),
        });
    }

    Ok(())
}
