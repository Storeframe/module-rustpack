use super::*;

#[test]
fn quoted_tokens_skip_prose_and_find_json_keys() {
    let t = r#"<p>Don't panic</p><script type="text/x-magento-init">{"*": {"Magento_Ui/js/core/app": <?= $x ?>}}</script> data-mage-init='{"collapsible":{}}' &quot;mage/x&quot;"#;
    let toks = quoted_tokens(t);
    assert!(toks.contains(&"Magento_Ui/js/core/app"));
    assert!(toks.contains(&"collapsible"));
    assert!(toks.contains(&"mage/x"));
    assert!(toks.contains(&"text/x-magento-init"));
    assert!(!toks.iter().any(|t| t.contains("panic")));
}

#[test]
fn php_class_declarations() {
    let src = "<?php\nnamespace Magento\\Sales\\Block;\nuse Magento\\Backend\\Block\\Template as Base;\nclass Info extends Base\n{\n    protected $_template = 'Magento_Sales::order/info.phtml';\n}\n";
    let c = PhpClass::parse(src);
    assert_eq!(c.namespace, "Magento\\Sales\\Block");
    assert_eq!(c.extends.as_deref(), Some("Magento\\Backend\\Block\\Template"));
    assert_eq!(c.template.as_deref(), Some("Magento_Sales::order/info.phtml"));
    assert_eq!(c.resolve("Other"), "Magento\\Sales\\Block\\Other");
}

#[test]
fn class_refs() {
    let src = "<?php\nnamespace A\\B;\nuse X\\Y\\Z;\n$a = Z::class; $b = 'Foo\\\\Bar'; $c = \"Q\\R\";";
    let refs = php_class_refs(src);
    assert!(refs.contains(&"X\\Y\\Z".to_string()));
    assert!(refs.contains(&"Foo\\Bar".to_string()));
    assert!(refs.contains(&"Q\\R".to_string()));
}

#[test]
fn config_php_and_registration() {
    let cfg = "<?php\nreturn [\n    'modules' => [\n        'Magento_Store' => 1,\n        'Magento_Off' => 0,\n        'Vendor_X' => 1,\n    ],\n    'scopes' => []];";
    assert_eq!(enabled_modules(cfg), vec!["Magento_Store", "Vendor_X"]);
    let reg = "<?php\nuse Magento\\Framework\\Component\\ComponentRegistrar;\nComponentRegistrar::register(ComponentRegistrar::MODULE, 'Vendor_X', __DIR__ . '/src');";
    assert_eq!(registrations(reg), vec![Registration { kind: "MODULE".into(), name: "Vendor_X".into(), subdir: Some("src".into()) }]);
}

#[test]
fn composer_files() {
    let psr4 = "    'Magento\\\\Framework\\\\' => array($baseDir . '/lib/internal/Magento/Framework', $vendorDir . '/mage-os/framework'),";
    let p = composer_psr4(psr4);
    assert_eq!(p[0].0, "Magento\\Framework\\");
    assert_eq!(p[0].1, vec!["lib/internal/Magento/Framework", "vendor/mage-os/framework"]);
    let files = "    'abc' => $vendorDir . '/mage-os/module-catalog/registration.php',";
    assert_eq!(composer_registration_files(files), vec!["vendor/mage-os/module-catalog/registration.php"]);
}

#[test]
fn php_strings_join_concatenations_and_find_constants() {
    let src = "<?php // 'commented'\n$a = ['component' => 'Magento_X/js/' .\n    'components/y', 'b' => \"q\\\"r\", 'n' => 1.5];\n$c = Wysiwyg::NAME . 'tail'; $d = static::CODE; $e = self::method();";
    let (s, c) = php_strings(src);
    assert!(s.contains(&"Magento_X/js/components/y".to_string()));
    assert!(s.contains(&"q\"r".to_string()));
    assert!(!s.iter().any(|x| x.contains("commented")));
    assert!(c.contains(&("Wysiwyg".to_string(), "NAME".to_string())));
    assert!(c.contains(&("static".to_string(), "CODE".to_string())));
    assert_eq!(php_const("class W { const NAME = 'wysiwyg'; public const B = \"b\";", "NAME").as_deref(), Some("wysiwyg"));
    assert_eq!(php_const("const X = self::Y;", "X"), None);
}

#[test]
fn constructor_parameter_types() {
    let src = "<?php\nnamespace A;\nuse B\\Mapper as M;\nclass C {\n public function __construct(\n  M $m,\n  ?\\D\\E $e = null,\n  array $data = [],\n  private readonly F $f\n ) {}\n}";
    assert_eq!(constructor_types(src), vec!["B\\Mapper", "D\\E", "A\\F"]);
}
