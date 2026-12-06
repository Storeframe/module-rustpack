use super::*;
use std::path::Path;

fn write(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn shop(d: &Path) -> Shop {
    write(d, "app/etc/config.php", "<?php\nreturn [\n    'modules' => [\n        'V_A' => 1,\n        'V_B' => 1,\n        'V_Off' => 0,\n    ],\n];\n");
    for m in ["A", "B", "Off"] {
        write(
            d,
            &format!("app/code/V/{m}/registration.php"),
            &format!("<?php\nuse Magento\\Framework\\Component\\ComponentRegistrar;\nComponentRegistrar::register(ComponentRegistrar::MODULE, 'V_{m}', __DIR__);\n"),
        );
    }
    Shop::load(d).unwrap()
}

#[test]
fn frontend_models_per_section_with_includes() {
    let d = std::env::temp_dir().join(format!("rustpack-sysconfig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    write(
        &d,
        "app/code/V/A/etc/adminhtml/system.xml",
        r#"<config><system><tab id="t"/>
<section id="catalog"><frontend_model>V\A\Block\Section</frontend_model>
  <group id="g"><frontend_model>\V\A\Block\Group</frontend_model>
    <field id="f"><frontend_model>V\A\Block\Field</frontend_model><source_model>V\A\Model\Source</source_model></field>
    <group id="inner"><field id="x"><frontend_model>V\A\Block\Inner</frontend_model></field></group>
  </group>
  <include path="V_A::system/inc.xml"/>
  <include path="V_A::../../escape.xml"/>
</section>
<section id="bad id"><group id="g"><field id="f"><frontend_model>V\A\Block\Bad</frontend_model></field></group></section>
</system></config>"#,
    );
    write(
        &d,
        "app/code/V/A/etc/adminhtml/system/inc.xml",
        r#"<include><group id="i"><field id="f"><frontend_model>V\A\Block\Included</frontend_model></field></group><include path="V_A::system/inc2.xml"/></include>"#,
    );
    write(&d, "app/code/V/A/etc/adminhtml/system/inc2.xml", r#"<include><group id="j"><frontend_model>V\A\Block\Nested</frontend_model></group></include>"#);
    write(&d, "app/code/V/A/escape.xml", r#"<include><group id="e"><frontend_model>V\A\Block\Escaped</frontend_model></group></include>"#);
    write(
        &d,
        "app/code/V/B/etc/adminhtml/system.xml",
        r#"<config><system><section id="catalog"><group id="b"><field id="f"><frontend_model>V\B\Block\Other</frontend_model></field></group></section><section id="sales"><group id="s"><field id="f"><frontend_model>V\B\Block\Sales</frontend_model></field></group></section></system></config>"#,
    );
    write(
        &d,
        "app/code/V/Off/etc/adminhtml/system.xml",
        r#"<config><system><section id="catalog"><group id="o"><frontend_model>V\Off\Block\Disabled</frontend_model></group></section></system></config>"#,
    );
    let shop = shop(&d);
    let mut cache = XmlCache::default();
    let s = SystemConfig::load(&shop, &mut cache);
    let catalog: Vec<&str> = s.sections["catalog"].iter().map(String::as_str).collect();
    assert_eq!(
        catalog,
        ["V\\A\\Block\\Field", "V\\A\\Block\\Group", "V\\A\\Block\\Included", "V\\A\\Block\\Inner", "V\\A\\Block\\Nested", "V\\A\\Block\\Section", "V\\B\\Block\\Other"]
    );
    assert_eq!(s.sections["sales"].len(), 1);
    assert_eq!(s.sections.len(), 2, "an id Magento cannot route is skipped: {:?}", s.sections.keys());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn section_ids() {
    for ok in ["catalog", "payment", "system", "acme_tool2"] {
        assert!(plain_section(ok), "{ok}");
    }
    for bad in ["", "a b", "../x", "a/b", "a.b", &"x".repeat(65)] {
        assert!(!plain_section(bad), "{bad}");
    }
}
