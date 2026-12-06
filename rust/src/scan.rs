//! From layout handles to `RequireJS` root ids, using only the shop's code (layout, templates, UI
//! components, the PHP and DI arguments of their classes, Page Builder content types).
//! A quoted token counts as an id only when it normalizes to a module file deployed in the theme.

use crate::di::Di;
use crate::graph::Graph;
use crate::layout::{self, Block, Declared, LayoutIndex, XmlCache};
use crate::lex::{self, PhpClass};
use crate::pagebuilder::PageBuilder;
use crate::shop::{self, Shop, read_opt};
use crate::sysconfig::SystemConfig;
use crate::ui::{self, ComponentDirs, Definitions};
use crate::xml::Element;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The class Magento renders every UI component through; its PHP names the JS app module.
const UI_RENDERER: &str = "Magento\\Ui\\TemplateEngine\\Xhtml\\Result";
/// The pool of layouts a UI component is rendered with (`generic`, `tabs`); their DI arguments
/// name the JS component of the layout.
const UI_LAYOUT_POOL: &str = "Magento\\Framework\\View\\Layout\\Pool";
/// The class a layout `<block>` without `class` gets.
const DEFAULT_BLOCK: &str = "Magento\\Framework\\View\\Element\\Template";
/// How far DI arguments are followed from a class (data provider → pool → modifiers).
const DI_DEPTH: u8 = 3;

/// Root ids with the first place each was found.
#[derive(Debug, Default, Clone)]
pub struct Found {
    pub ids: BTreeMap<String, String>,
}

impl Found {
    fn add(&mut self, id: String, source: &str) {
        self.ids.entry(id).or_insert_with(|| source.to_string());
    }

    fn merge(&mut self, other: &Found) {
        for (k, v) in &other.ids {
            self.ids.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// What the scan of one page handle saw.
#[derive(Debug, Default)]
pub struct HandleScan {
    pub handles: Vec<String>,
    pub found: Found,
}

/// One PHP class file as read: its text and its declarations.
#[derive(Debug, Default)]
struct PhpFile {
    src: String,
    info: PhpClass,
}

/// Answers that depend only on the files (never on which handle is being scanned), kept for the
/// whole scan: the same class, template and token come up for most page handles.
#[derive(Default)]
struct Known {
    /// PHP class files by path (`None`: unreadable).
    php: HashMap<PathBuf, Option<Rc<PhpFile>>>,
    /// Class → the values its file names (`Scanner::php_values`).
    values: HashMap<String, Rc<Vec<String>>>,
    /// (class, constant) → its value.
    consts: HashMap<(String, String), Option<String>>,
    /// Class → the `$_template` default of the class or its parents.
    default_templates: HashMap<String, Option<String>>,
    /// (module, path) → the template file.
    template_files: HashMap<(String, String), Option<PathBuf>>,
    /// Token → the id it names.
    ids: RefCell<HashMap<String, Option<String>>>,
}

/// Reads the shop's code for one area and theme.
pub struct Scanner<'a> {
    shop: &'a Shop,
    graph: &'a Graph,
    area: String,
    chain: Vec<(String, PathBuf)>,
    pub layouts: LayoutIndex,
    page_layouts: LayoutIndex,
    pub cache: XmlCache,
    di: Di,
    defs: Definitions,
    pb: PageBuilder,
    sysconfig: SystemConfig,
    ui_dirs: ComponentDirs,
    known: Known,
    templates: HashMap<PathBuf, Found>,
    classes: HashMap<String, Found>,
    components: HashMap<String, Found>,
    /// Templates named but not found (`module::path`).
    pub missing_templates: BTreeSet<String>,
}

fn template_parts<'t>(name: &'t str, hint: Option<&'t str>) -> Option<(&'t str, &'t str)> {
    match name.split_once("::") {
        Some((m, p)) => Some((m, p)),
        None => hint.map(|h| (h, name)),
    }
}

impl<'a> Scanner<'a> {
    pub fn new(shop: &'a Shop, graph: &'a Graph, area: &str, chain: Vec<(String, PathBuf)>) -> Scanner<'a> {
        let mut cache = XmlCache::default();
        let layouts = LayoutIndex::build(shop, area, &chain, "layout");
        let page_layouts = LayoutIndex::build(shop, area, &chain, "page_layout");
        let di = Di::load(shop, area, &mut cache);
        let defs = Definitions::load(shop, &mut cache);
        let pb = PageBuilder::load(shop, area, &mut cache);
        let sysconfig = if area == "adminhtml" { SystemConfig::load(shop, &mut cache) } else { SystemConfig::default() };
        let ui_dirs = ComponentDirs::new(shop, area, &chain);
        Scanner {
            shop,
            graph,
            area: area.to_string(),
            chain,
            layouts,
            page_layouts,
            cache,
            di,
            defs,
            pb,
            sysconfig,
            ui_dirs,
            known: Known::default(),
            templates: HashMap::new(),
            classes: HashMap::new(),
            components: HashMap::new(),
            missing_templates: BTreeSet::new(),
        }
    }

    /// The normalized id a token names, when a deployed module file exists for it, or else the
    /// `text!` id of the template it names (template pack).
    pub fn id_of(&self, token: &str) -> Option<String> {
        if let Some(known) = self.known.ids.borrow().get(token) {
            return known.clone();
        }
        let id = self.find_id(token);
        self.known.ids.borrow_mut().insert(token.to_string(), id.clone());
        id
    }

    fn find_id(&self, token: &str) -> Option<String> {
        if token.len() < 2
            || token.contains("::")
            || token.contains('\\')
            || token.contains('!')
            || token.starts_with('$')
            || token.starts_with("http")
            || token.starts_with('/')
        {
            return None;
        }
        let n = self.graph.resolver.normalize(token, None);
        if self.graph.has_module(&n) {
            return Some(n);
        }
        // a template name as UI components and their PHP write it (feature `template_pack`)
        self.graph.template_id(token)
    }

    fn is_class(&self, name: &str) -> bool {
        let n = name.trim_start_matches('\\');
        if !n.contains('\\') || n.contains('/') || n.contains(' ') {
            return false;
        }
        self.di.knows(n) || self.shop.class_file(&self.di.concrete(n)).is_some()
    }

    fn tokens_into(&self, text: &str, source: &str, f: &mut Found) {
        for t in lex::quoted_tokens(text) {
            if let Some(id) = self.id_of(t) {
                f.add(id, source);
            }
        }
    }

    fn template_file(&mut self, module: &str, path: &str) -> Option<PathBuf> {
        let key = (module.to_string(), path.to_string());
        if let Some(known) = self.known.template_files.get(&key) {
            return known.clone();
        }
        let file = self.find_template_file(module, path);
        self.known.template_files.insert(key, file.clone());
        file
    }

    fn find_template_file(&self, module: &str, path: &str) -> Option<PathBuf> {
        for (_, tdir) in self.chain.iter().rev() {
            let p = tdir.join(module).join("templates").join(path);
            if p.is_file() {
                return Some(p);
            }
        }
        let mdir = self.shop.module_dir(module)?;
        for sub in [self.area.as_str(), "base"] {
            let p = mdir.join("view").join(sub).join("templates").join(path);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    /// Ids in a template and the templates and block classes it names.
    pub fn template(&mut self, name: &str, hint: Option<&str>, depth: u8) -> Found {
        let Some((module, path)) = template_parts(name, hint) else { return Found::default() };
        let Some(file) = self.template_file(module, path) else {
            self.missing_templates.insert(format!("{module}::{path}"));
            return Found::default();
        };
        if let Some(f) = self.templates.get(&file) {
            return f.clone();
        }
        self.templates.insert(file.clone(), Found::default());
        let mut f = Found::default();
        let src = read_opt(&file).unwrap_or_default();
        let source = format!("template {module}::{path}");
        self.tokens_into(&src, &source, &mut f);
        if depth < 4 {
            for t in lex::quoted_tokens(&src) {
                if t.contains("::") && t.ends_with(".phtml") {
                    let sub = self.template(t, Some(module), depth + 1);
                    f.merge(&sub);
                }
            }
            for c in lex::php_class_refs(&src) {
                if c.contains("\\Block\\") && self.is_class(&c) {
                    let sub = self.block(&Block { class: Some(c), template: None, removed: false }, depth + 1);
                    f.merge(&sub);
                }
            }
        }
        self.templates.insert(file, f.clone());
        f
    }

    /// The value of `owner::name` (a string literal or `X::class`), looked up in the class and
    /// its parents.
    fn const_value(&mut self, owner: &str, name: &str) -> Option<String> {
        let key = (owner.to_string(), name.to_string());
        if let Some(known) = self.known.consts.get(&key) {
            return known.clone();
        }
        let value = self.find_const_value(owner, name);
        self.known.consts.insert(key, value.clone());
        value
    }

    fn find_const_value(&mut self, owner: &str, name: &str) -> Option<String> {
        let mut cur = Some(owner.to_string());
        for _ in 0..5 {
            let c = cur.take()?;
            let php = self.php_file(&self.shop.class_file(&self.di.concrete(&c))?)?;
            if let Some(v) = lex::php_const(&php.src, name) {
                return Some(v);
            }
            cur.clone_from(&php.info.extends);
        }
        None
    }

    /// A PHP class file, read and scanned for its declarations once (`None`: unreadable).
    fn php_file(&mut self, path: &Path) -> Option<Rc<PhpFile>> {
        if let Some(known) = self.known.php.get(path) {
            return known.clone();
        }
        let php = read_opt(path).map(|src| {
            let info = PhpClass::parse(&src);
            Rc::new(PhpFile { src, info })
        });
        self.known.php.insert(path.to_path_buf(), php.clone());
        php
    }

    /// What the file of `class` names: its string literals (concatenations joined), the values of
    /// the class constants it reads and its `X::class` references, sorted, each once.
    fn php_values(&mut self, php: &PhpFile, class: &str) -> Rc<Vec<String>> {
        if let Some(known) = self.known.values.get(class) {
            return known.clone();
        }
        let (src, info) = (php.src.as_str(), &php.info);
        let (mut values, consts) = lex::php_strings(src);
        values.extend(lex::quoted_tokens(src).into_iter().map(str::to_string));
        for (owner, name) in consts {
            let owner = match owner.as_str() {
                "self" | "static" => Some(class.to_string()),
                "parent" => info.extends.clone(),
                o => Some(info.resolve(o)),
            };
            if let Some(v) = owner.and_then(|o| self.const_value(&o, &name)) {
                values.push(v);
            }
        }
        values.extend(lex::php_class_refs(src));
        values.sort();
        values.dedup();
        let values = Rc::new(values);
        self.known.values.insert(class.to_string(), values.clone());
        values
    }

    /// Ids, templates, UI definitions (in UI context) and component classes named by one PHP
    /// source: its string literals (concatenations joined), the class constants it reads and
    /// its `X::class` references.
    fn php_into(&mut self, php: &PhpFile, class: &str, ui: bool, depth: u8, f: &mut Found) {
        let source = format!("php {class}");
        let module = shop::class_module(class);
        let values = self.php_values(php, class);
        for v in values.iter() {
            if let Some(id) = self.id_of(v) {
                f.add(id, &source);
            } else if v.ends_with(".phtml") && !v.contains(' ') {
                let sub = self.template(v, module.as_deref(), depth + 1);
                f.merge(&sub);
            } else if ui && self.defs.by_name.contains_key(v) {
                self.definition(v, f);
            } else if depth < DI_DEPTH && (v.contains("\\Block\\") || v.contains("\\Component\\") || v.contains("\\ViewModel\\")) && self.is_class(v) {
                let sub = self.class(v, depth + 1, ui);
                f.merge(&sub);
            }
        }
    }

    /// Ids in the PHP of a class and its parents, the templates it names, and the classes its DI
    /// arguments name (`DI_DEPTH` levels). In UI context, UI definition names count too, also in
    /// the DI arguments of its constructor's dependencies (the EAV form element mapper).
    pub fn class(&mut self, class: &str, depth: u8, ui: bool) -> Found {
        let name = class.trim_start_matches('\\').to_string();
        let key = format!("{name}|{ui}");
        if let Some(f) = self.classes.get(&key) {
            return f.clone();
        }
        self.classes.insert(key.clone(), Found::default());
        let mut f = Found::default();
        let concrete = self.di.concrete(&name);
        let mut cur = Some(concrete.clone());
        let mut level = 0;
        let mut ctor = Vec::new();
        while let Some(c) = cur.take() {
            level += 1;
            let Some(file) = self.shop.class_file(&c) else { break };
            // an unreadable file counts as an empty one
            let php = self.php_file(&file).unwrap_or_default();
            self.php_into(&php, &c, ui, depth, &mut f);
            if level == 1 {
                ctor = lex::constructor_types(&php.src);
            }
            if level < 6 {
                cur.clone_from(&php.info.extends);
            }
        }
        if depth < DI_DEPTH {
            let args: Vec<String> = {
                let is_class = |n: &str| self.is_class(n);
                [name.as_str(), concrete.as_str()].iter().flat_map(|c| self.di.argument_classes(c, &is_class)).collect::<BTreeSet<_>>().into_iter().collect()
            };
            for a in args {
                let sub = self.class(&a, depth + 1, ui);
                f.merge(&sub);
            }
        }
        for t in [name.as_str(), concrete.as_str()] {
            let source = format!("di {t}");
            for v in self.di.argument_strings(t) {
                if let Some(id) = self.id_of(&v) {
                    f.add(id, &source);
                }
            }
        }
        if ui {
            let mut tags = BTreeSet::new();
            for t in [name.as_str(), concrete.as_str()].into_iter().map(str::to_string).chain(ctor) {
                for v in self.di.argument_strings(&t) {
                    if self.defs.by_name.contains_key(&v) {
                        tags.insert(v);
                    }
                }
            }
            for t in tags {
                self.definition(&t, &mut f);
            }
        }
        self.classes.insert(key, f.clone());
        f
    }

    /// A layout block: its class and its template (or the class's `$_template` default).
    pub fn block(&mut self, b: &Block, depth: u8) -> Found {
        let class = b.class.clone().unwrap_or_else(|| DEFAULT_BLOCK.to_string());
        let mut f = self.class(&class, DI_DEPTH, false);
        let concrete = self.di.concrete(&class);
        let template = b.template.clone().or_else(|| self.default_template(&concrete));
        if let Some(t) = template {
            let hint = shop::class_module(&concrete);
            let sub = self.template(&t, hint.as_deref(), depth);
            f.merge(&sub);
        }
        f
    }

    /// The `$_template` default of `class` or of the nearest parent that sets one.
    fn default_template(&mut self, class: &str) -> Option<String> {
        if let Some(known) = self.known.default_templates.get(class) {
            return known.clone();
        }
        let template = self.find_default_template(class);
        self.known.default_templates.insert(class.to_string(), template.clone());
        template
    }

    fn find_default_template(&mut self, class: &str) -> Option<String> {
        let mut cur = Some(class.to_string());
        for _ in 0..8 {
            let c = cur.take()?;
            let php = self.php_file(&self.shop.class_file(&c)?)?;
            if let Some(t) = &php.info.template {
                let m = shop::class_module(&c).unwrap_or_default();
                return Some(if t.contains("::") { t.clone() } else { format!("{m}::{t}") });
            }
            cur.clone_from(&php.info.extends);
        }
        None
    }

    fn definition(&mut self, tag: &str, f: &mut Found) {
        let Some(def) = self.defs.by_name.get(tag).cloned() else { return };
        let source = format!("definition {tag}");
        let mut classes = Vec::new();
        def.walk(&mut |e| {
            for (k, v) in &e.attrs {
                if k == "class" {
                    classes.push(v.clone());
                } else if let Some(id) = self.id_of(v) {
                    f.add(id, &source);
                }
            }
            if let Some(id) = self.id_of(e.text()) {
                f.add(id, &source);
            }
        });
        for c in classes {
            let sub = self.class(&c, 0, true);
            f.merge(&sub);
        }
    }

    /// A UI component by name, merged across its files, with the components it inserts.
    pub fn ui_component(&mut self, name: &str) -> Found {
        if let Some(f) = self.components.get(name) {
            return f.clone();
        }
        self.components.insert(name.to_string(), Found::default());
        let mut f = Found::default();
        let files = self.ui_dirs.files(name);
        let docs: Vec<Element> = files.iter().filter_map(|p| self.cache.get(p).cloned()).collect();
        let source = format!("ui_component {name}");
        let mut tags = BTreeSet::new();
        let mut classes = BTreeSet::new();
        let mut inserts = Vec::new();
        let mut blocks = Vec::new();
        for doc in &docs {
            doc.walk(&mut |e| {
                tags.insert(e.name.clone());
                for (k, v) in &e.attrs {
                    match k.as_str() {
                        "name" => {}
                        "class" => {
                            classes.insert(v.clone());
                        }
                        "formElement" | "componentType" => {
                            tags.insert(v.clone());
                        }
                        _ => {
                            if let Some(id) = self.id_of(v) {
                                f.add(id, &source);
                            }
                        }
                    }
                }
                let t = e.text();
                if !t.is_empty() {
                    let item = if e.name == "item" { e.attr("name").unwrap_or("") } else { e.name.as_str() };
                    if matches!(item, "dataType" | "formElement" | "componentType") {
                        tags.insert(t.to_string());
                    }
                    if let Some(id) = self.id_of(t) {
                        f.add(id, &source);
                    } else if t.contains('\\') {
                        classes.insert(t.to_string());
                    }
                }
                if e.name == "insertListing" || e.name == "insertForm" {
                    inserts.extend(ui::inserted(e));
                }
                if e.name == "block" {
                    blocks.push(Block { class: e.attr("class").map(str::to_string), template: e.attr("template").map(str::to_string), removed: false });
                }
            });
        }
        if !docs.is_empty() {
            let sub = self.class(UI_RENDERER, DI_DEPTH, false);
            f.merge(&sub);
            let sub = self.class(UI_LAYOUT_POOL, DI_DEPTH - 1, false);
            f.merge(&sub);
        }
        for t in tags {
            self.definition(&t, &mut f);
        }
        for c in classes {
            if self.is_class(&c) {
                let sub = self.class(&c, 0, true);
                f.merge(&sub);
            }
        }
        for b in blocks {
            let sub = self.block(&b, 0);
            f.merge(&sub);
        }
        for i in inserts {
            if i != name {
                let sub = self.ui_component(&i);
                f.merge(&sub);
            }
        }
        self.components.insert(name.to_string(), f.clone());
        f
    }

    fn declared(&mut self, d: &Declared, source: &str) -> Found {
        let mut f = Found::default();
        for t in &d.tokens {
            if let Some(id) = self.id_of(t) {
                f.add(id, source);
            } else if t.contains("::") && t.ends_with(".phtml") {
                let sub = self.template(t, None, 0);
                f.merge(&sub);
            } else if self.is_class(t) {
                let sub = self.class(t, 0, false);
                f.merge(&sub);
            }
        }
        let blocks: Vec<Block> = d.blocks.values().filter(|b| !b.removed).cloned().collect();
        for b in &blocks {
            let sub = self.block(b, 0);
            f.merge(&sub);
        }
        for c in &d.ui_components {
            let sub = self.ui_component(c);
            f.merge(&sub);
        }
        let pb_on = f.ids.keys().any(|id| id.split('/').next().is_some_and(|m| m == "Magento_PageBuilder"));
        if pb_on {
            let pb = self.pb.all();
            for id in &pb.strings {
                if let Some(n) = self.id_of(id) {
                    f.add(n, "pagebuilder content_type");
                }
            }
            if self.graph.shapes {
                for v in &pb.stage {
                    if let Some(n) = self.id_of(v) {
                        f.add(n, "pagebuilder stage");
                    }
                }
            }
            for e in &pb.elements {
                self.definition(e, &mut f);
            }
            for c in &pb.classes {
                if self.is_class(c) {
                    let sub = self.class(c, 0, true);
                    f.merge(&sub);
                }
            }
        }
        f
    }

    /// The roots of one page handle with its `<update>` includes.
    pub fn handle(&mut self, handle: &str) -> HandleScan {
        let handles = layout::handle_closure(&self.layouts, &mut self.cache, handle);
        let files: Vec<PathBuf> = handles.iter().flat_map(|h| self.layouts.files(h).to_vec()).collect();
        let mut d = Declared::default();
        d.collect(&mut self.cache, &files);
        let found = self.declared(&d, &format!("layout {handle}"));
        HandleScan { handles, found }
    }

    /// The roots one configuration section adds to the form: its `frontend_model` blocks.
    pub fn sysconfig(&mut self, section: &str) -> Found {
        let classes = self.sysconfig.sections.get(section).cloned().unwrap_or_default();
        let mut f = Found::default();
        for c in classes {
            if !self.is_class(&c) {
                continue;
            }
            let sub = self.block(&Block { class: Some(c), template: None, removed: false }, 0);
            f.merge(&sub);
        }
        f
    }

    /// The section ids of the configuration form.
    pub fn sysconfig_sections(&self) -> Vec<String> {
        self.sysconfig.sections.keys().cloned().collect()
    }

    /// The roots every page of the area loads: `default`, the area's page layouts and the global
    /// `deps` of the merged config.
    pub fn core(&mut self) -> HandleScan {
        let mut scan = self.handle("default");
        for t in self.di.named_arguments("\\View\\Result\\Page", "template") {
            let sub = self.template(&t, None, 0);
            scan.found.merge(&sub);
        }
        let files: Vec<PathBuf> = self.page_layouts.handles().flat_map(|h| self.page_layouts.files(h).to_vec()).collect();
        let mut d = Declared::default();
        d.collect(&mut self.cache, &files);
        let pl = self.declared(&d, "page_layout");
        scan.found.merge(&pl);
        for dep in &self.graph.deps {
            scan.found.add(dep.clone(), "requirejs-config deps");
        }
        scan
    }

    /// The page handles of the area that get a bundle: not `default`, page layouts, AJAX, preview or email handles.
    pub fn page_handles(&self) -> Vec<String> {
        let page_layouts: BTreeSet<&String> = self.page_layouts.handles().collect();
        self.layouts
            .handles()
            .filter(|h| h.as_str() != "default" && !page_layouts.contains(h))
            .filter(|h| !h.contains("_load_block") && !h.contains("preview") && !h.starts_with("email") && !h.contains("_email_"))
            .cloned()
            .collect()
    }
}
