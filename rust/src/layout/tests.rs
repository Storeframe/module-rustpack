use super::*;

fn write(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

#[test]
fn update_handles_resolve_recursively_once() {
    let d = std::env::temp_dir().join(format!("rustpack-layout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let l = d.join("view/adminhtml/layout");
    write(&l, "page_edit.xml", r#"<page><update handle="page_new"/><update handle="styles"/></page>"#);
    write(&l, "page_new.xml", r#"<page><update handle="page_form"/><update handle="styles"/></page>"#);
    write(&l, "page_form.xml", r#"<page><body><referenceContainer name="content"><uiComponent name="x_form"/></referenceContainer></body></page>"#);
    write(&l, "styles.xml", r"<page/>");
    let mut idx = LayoutIndex::default();
    for h in ["page_edit", "page_new", "page_form", "styles"] {
        idx.files.insert(h.into(), vec![l.join(format!("{h}.xml"))]);
    }
    let mut cache = XmlCache::default();
    let c = handle_closure(&idx, &mut cache, "page_edit");
    assert_eq!(c, vec!["page_edit", "page_new", "page_form", "styles"]);
    let files: Vec<PathBuf> = c.iter().flat_map(|h| idx.files(h).to_vec()).collect();
    let mut decl = Declared::default();
    decl.collect(&mut cache, &files);
    assert!(decl.ui_components.contains("x_form"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn later_files_set_templates_and_remove_blocks() {
    let d = std::env::temp_dir().join(format!("rustpack-layout2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    write(&d, "a.xml", r#"<page><body><block class="V\M\Block\A" name="a" template="V_M::a.phtml"/><block name="b" template="V_M::b.phtml"/></body></page>"#);
    write(
        &d,
        "b.xml",
        r#"<page><body><referenceBlock name="a"><action method="setTemplate"><argument name="t" xsi:type="string">V_M::a2.phtml</argument></action></referenceBlock><referenceBlock name="b" remove="true"/></body></page>"#,
    );
    let mut cache = XmlCache::default();
    let mut decl = Declared::default();
    decl.collect(&mut cache, &[d.join("a.xml"), d.join("b.xml")]);
    assert_eq!(decl.blocks["a"].template.as_deref(), Some("V_M::a2.phtml"));
    assert_eq!(decl.blocks["a"].class.as_deref(), Some("V\\M\\Block\\A"));
    assert!(decl.blocks["b"].removed);
    let _ = std::fs::remove_dir_all(d);
}
