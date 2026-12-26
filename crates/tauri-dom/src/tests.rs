use super::*;

#[test]
fn preserves_doctype_entities_comments_svg_and_inert_templates() {
    let input = r#"<!DOCTYPE html><html><head><title>A &amp; B</title></head><body><!--x--><svg viewBox="0 0 8 8"><path d="M0 0"></path></svg><template><script>inert()</script></template></body></html>"#;
    let doc = Document::from(input);
    assert_eq!(doc.html(), input);
    assert!(doc.select("script:not(:empty)").nodes().is_empty());
}

#[test]
fn preserves_raw_script_text_and_document_order() {
    let doc = Document::from(
        "<script>if (a < b && c) console.log('&amp;')\r\n</script>\
        <script></script><script> </script><script>第三个</script>",
    );
    let scripts = doc
        .select("script:not(:empty)")
        .iter()
        .map(|n| n.text())
        .collect::<Vec<_>>();
    assert_eq!(
        scripts,
        ["if (a < b && c) console.log('&amp;')\n", " ", "第三个"]
    );
    assert!(doc.html().contains("if (a < b && c) console.log('&amp;')"));
}

#[test]
fn external_scripts_can_be_inlined_without_touching_other_elements() {
    let doc = Document::from(
        r#"<script src="/local.js"></script><script src="https://example.org/a.js"></script><img src="http://example.org/logo">"#,
    );
    assert_eq!(doc.select("script[src^='http']").nodes().len(), 1);
    let scripts = doc.select("script[src]");
    assert_eq!(scripts.nodes().len(), 2);
    let first = scripts.nodes()[0];
    first.set_text("old");
    first.set_text("run(1 < 2);");
    first.remove_attr("src");
    assert_eq!(doc.select("script[src]").nodes().len(), 1);
    assert!(doc.html().contains("<script>run(1 < 2);</script>"));
}

#[test]
fn html5_parser_repairs_table_order_and_misnested_formatting() {
    let doc = Document::from("<table>before<tr><td>cell</table><b><i>x</b>y</i>");
    assert!(doc.html().contains(
        "before<table><tbody><tr><td>cell</td></tr></tbody></table><b><i>x</i></b><i>y</i>"
    ));
}

#[test]
fn deeply_nested_assets_use_iterative_traversal_and_serialization() {
    let input = format!(
        "{}<script>log()</script>{}",
        "<div>".repeat(4096),
        "</div>".repeat(4096)
    );
    let doc = Document::from(input.as_str());
    assert_eq!(doc.select("script:not(:empty)").nodes()[0].text(), "log()");
    assert!(doc.html().contains(&input));
}

#[test]
#[should_panic(expected = "unsupported Tauri asset selector")]
fn new_queries_cannot_silently_skip_csp_processing() {
    Document::from("<html></html>").select("script[unrecognized]");
}
