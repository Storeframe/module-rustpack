use super::*;

#[test]
fn single_anonymous_define() {
    let src = "define([\"jquery\",\"./x\",\"require\"],function(e){return 1});";
    let i = analyze(src);
    assert_eq!(i.deps, vec!["./x", "jquery"], "sorted, without duplicates");
    match i.shape {
        Shape::Anonymous { insert_at, strict } => {
            assert_eq!(&src[..insert_at], "define(");
            assert!(!strict);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn strict_directive_is_allowed() {
    let i = analyze("'use strict';define(['a'],function(){});");
    assert!(matches!(i.shape, Shape::Anonymous { strict: true, .. }));
}

#[test]
fn named_umd_other_and_broken() {
    assert_eq!(analyze("define('jquery',[],function(){});").shape, Shape::Named("jquery".into()));
    let umd = analyze("!function(e){\"function\"==typeof define&&define.amd?define([\"jquery\"],e):e(jQuery)}(function(e){});");
    assert!(matches!(umd.shape, Shape::Wrapped { helpers: false, insert_at: Some(_), name: None, strict: false }), "{:?}", umd.shape);
    assert_eq!(umd.deps, vec!["jquery"]);
    assert!(matches!(analyze("var a=1;define([],function(){});").shape, Shape::Wrapped { helpers: true, .. }), "a declaration that runs nothing");
    assert_eq!(analyze("var a=f();define([],function(){});").shape, Shape::Other);
    assert_eq!(analyze("define([],function(){});define([],function(){});").shape, Shape::Other);
    assert_eq!(analyze("define([").shape, Shape::Unparsable);
}

#[test]
fn commonjs_sugar_only_without_array() {
    let i = analyze("define(function(require){var a=require('mod/a'); /* require('no') */ return x.require('nope');});");
    assert_eq!(i.deps, vec!["mod/a"]);
    let j = analyze("define(['b'],function(require){require('c');});");
    assert_eq!(j.deps, vec!["b"]);
}

#[test]
fn bundle_check_counts_named_defines() {
    assert_eq!(bundle_defines("define('a',[],function(){});\n;\n(function(){\n'use strict';define('b',[],function(){});\n}());").unwrap(), vec!["a", "b"]);
    assert!(bundle_defines("define([],function(){});").is_err());
    assert!(bundle_defines("'use strict';define('a',[],function(){});").is_err());
    // top-level code next to the defines is allowed since 0.4.0 (UMD wrappers); every define is counted
    assert_eq!(bundle_defines("define('a',[],function(){}); var x=1;").unwrap(), vec!["a"]);
}

fn insert(src: &str) -> String {
    match analyze(src).shape {
        Shape::Wrapped { insert_at: Some(at), .. } | Shape::Anonymous { insert_at: at, .. } => format!("{}\"ID\",{}", &src[..at], &src[at..]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn umd_wrappers_get_the_id_where_r_js_puts_it() {
    // moment: the factory is an identifier
    assert_eq!(
        insert("(function(g,f){typeof exports==='object'?module.exports=f():typeof define==='function'&&define.amd?define(f):g.moment=f()}(this,function(){return 1}));"),
        "(function(g,f){typeof exports==='object'?module.exports=f():typeof define==='function'&&define.amd?define(\"ID\",f):g.moment=f()}(this,function(){return 1}));"
    );
    // jQuery: the named define sits in the factory the wrapper calls at once
    let jq = analyze(
        "(function(g,f){f(g)})(window,function(w){var jQuery={};if(typeof define==='function'&&define.amd){define('jquery',[],function(){return jQuery;});}return jQuery;});",
    );
    assert_eq!(jq.shape, Shape::Wrapped { helpers: false, insert_at: None, name: Some("jquery".into()), strict: false });
    // strict prologue
    assert!(matches!(analyze("'use strict';(function(f){define(['a'],f)})(function(){});").shape, Shape::Wrapped { strict: true, .. }));
}

#[test]
fn only_one_define_reached_at_once_is_accepted() {
    // two defines, a define in a callback for later, a member call, a computed name, an own define
    for src in [
        "(function(f){define(['a'],f);define(['b'],f)})(function(){});",
        "(function(){setTimeout(function(){define([],function(){})})})();",
        "(function(f){x.define(['a'],f)})(function(){});",
        "(function(n,f){define(n,['a'],f)})('x',function(){});",
        "(function(f){function define(){}define(['a'],f)})(function(){});",
        "(function(f){var o={define(a){return a}};define(['a'],f)})(function(){});",
        "define([],function(){define('x',[],function(){})});",
        "(function(f){var a=1,define=f;define(['a'],f)})(function(){});",
        "(function(f){var a=g(1,2),define;define(['a'],f)})(function(){});",
        "(function(f,define){define(['a'],f)})(function(){},window.define);",
        "(function(define){define(['a'],function(){})})(window.define);",
        "((define)=>{define(['a'],function(){})})(window.define);",
        "(define=>define(['a'],function(){}))(window.define);",
        "(function(f){try{}catch(define){}define(['a'],f)})(function(){});",
        "(function(f){for(let i=0,define=f;;){define(['a'],f)}})(function(){});",
        "(function(f,o){var {define}=o;define(['a'],f)})(function(){},window);",
        "(function(f,a){var [x,define]=a;define(['a'],f)})(function(){},[]);",
        "(function(f,o){const {a:[define]}=o;define(['a'],f)})(function(){},{a:[]});",
        "(function(f,{define}){define(['a'],f)})(function(){},window);",
    ] {
        assert!(!matches!(analyze(src).shape, Shape::Wrapped { .. } | Shape::Anonymous { .. }), "{src}: {:?}", analyze(src).shape);
    }
    assert_eq!(analyze("(function(f){if(typeof define==='function'&&define.amd&&define.amd.jQuery){define(['a'],f)}})(function(){});").deps, vec!["a"]);
    // the global define passed on in a call or a sequence is not a declaration
    for src in [
        "(function(f){g(1,define);define(['a'],f)})(function(){});",
        "(function(f){x=1,define(['a'],f)})(function(){});",
        "(function(f){var o={define};g([define]);define(['a'],f)})(function(){});",
    ] {
        assert!(matches!(analyze(src).shape, Shape::Wrapped { .. }), "{src}: {:?}", analyze(src).shape);
    }
}

#[test]
fn helper_declarations_before_one_define() {
    let src = "function _inheritsLoose(a,b){a.prototype=Object.create(b.prototype);}var _x=Object.assign||function(){},_y=[1,{a:'b'}],_z=typeof Symbol==='function';define(['a'],function(a){return _inheritsLoose;});";
    let i = analyze(src);
    assert!(matches!(i.shape, Shape::Wrapped { helpers: true, insert_at: Some(_), name: None, .. }), "{:?}", i.shape);
    assert_eq!(i.deps, vec!["a"]);
    assert!(matches!(analyze("function h(){}define('n',[],function(){});").shape, Shape::Wrapped { helpers: true, name: Some(_), .. }));
    // a call, an assignment, a non-declaration statement, or nothing after the define
    for bad in [
        "var s=init();define([],function(){});",
        "var s=a.b=1;define([],function(){});",
        "x();define([],function(){});",
        "function h(){}define([],function(){});h();",
        "var {a}=o;define([],function(){});",
    ] {
        assert!(!matches!(analyze(bad).shape, Shape::Wrapped { .. }), "{bad}");
    }
}

#[test]
fn defaults_children_and_template_strings() {
    let i = analyze(
        "define([],function(){return {defaults:{template:'ui/grid/listing',dndConfig:{component:'Magento_Ui/js/grid/dnd'},'component':\"a/b\",x:{component:'${ $.p }'},y:'no space/ok?',s:'Vendor_X/js/a.js'}};});",
    );
    assert_eq!(i.children, vec!["Magento_Ui/js/grid/dnd", "a/b"]);
    assert!(i.strings.contains(&"ui/grid/listing".to_string()) && i.strings.contains(&"Magento_Ui/js/grid/dnd".to_string()));
    assert!(!i.strings.iter().any(|s| s.ends_with(".js") || s.contains(' ')));
}

#[test]
fn bundle_check_uses_every_define_call() {
    assert_eq!(bundle_defines("define('a',[],1);(function(){define(\"b\",f)}).call(this);!function(f){define.amd&&define('c',f)}(1);").unwrap(), vec!["a", "b", "c"]);
    assert!(bundle_defines("(function(f){define(['x'],f)})(1);").is_err(), "an anonymous define inside a wrapper");
    assert!(bundle_defines("define(name,[],1);").is_err());
    assert!(bundle_defines("var x='define(\"z\",1)';define('a',[],1);").unwrap() == vec!["a"], "strings are not calls");
}

#[test]
fn the_remembered_analysis_is_the_analysis() {
    for src in ["define(['a','b'],function(){});", "'use strict';define(function(){return 1});", "window.x=1;", "define('n',[],function(){});", "(("] {
        let (a, b, c) = (analyze(src), analyzed(src), analyzed(src));
        assert_eq!((&a.shape, &a.deps, a.strict, &a.children, &a.strings), (&b.shape, &b.deps, b.strict, &b.children, &b.strings), "{src}");
        assert!(std::sync::Arc::ptr_eq(&b, &c), "{src}: parsed once");
    }
}

#[test]
fn a_backslash_before_a_character_of_several_bytes_is_kept_whole() {
    // an escaped character of two, three and four bytes inside a string, and one at the very end
    let src = "var a='x\\é', b=\"\\€\", c=`\\𝄞`; // gone\nrequire('Mod/js/dep');";
    assert_eq!(strip_comments(src), "var a='x\\é', b=\"\\€\", c=`\\𝄞`; \nrequire('Mod/js/dep');");
    assert_eq!(cjs_requires(src), vec!["Mod/js/dep"]);
    assert_eq!(strip_comments("'\\é"), "'\\é");
}
