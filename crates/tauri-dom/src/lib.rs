//! Private Cargo patch for Tauri's embedded HTML assets. Keep Tauri's HTML5
//! parser and serializer. Implement only its fixed queries, never arbitrary CSS.
//! New queries must fail the build rather than silently omitting a CSP rule.
#![forbid(unsafe_code)]

mod tree;

use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{ns, parse_document, serialize, Attribute, ParseOpts, QualName};
use tree::Kind;
pub use tree::Tree;

pub struct Document {
    pub tree: Tree,
}

impl<T: Into<StrTendril>> From<T> for Document {
    fn from(html: T) -> Self {
        let options = ParseOpts {
            tree_builder: TreeBuilderOpts {
                scripting_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        Self {
            tree: parse_document(Tree::empty(), options).one(html),
        }
    }
}

#[derive(Clone, Copy)]
pub struct NodeRef<'a> {
    tree: &'a Tree,
    id: usize,
}

impl Tree {
    pub fn new_element(&self, tag: &str) -> NodeRef<'_> {
        let name = QualName::new(None, ns!(html), tag.into());
        let id = self.allocate(Kind::Element(name, Vec::new()));
        NodeRef { tree: self, id }
    }
}

impl NodeRef<'_> {
    fn tag_is(&self, name: &str) -> bool {
        self.tree.0.borrow()[self.id].tag() == Some(name)
    }
    pub fn attr(&self, name: &str) -> Option<StrTendril> {
        let nodes = self.tree.0.borrow();
        let Kind::Element(_, attrs) = &nodes[self.id].kind else {
            return None;
        };
        attrs
            .iter()
            .find(|a| a.name.ns == ns!() && a.name.local.as_ref() == name)
            .map(|a| a.value.clone())
    }
    pub fn set_attr(&self, name: &str, value: &str) {
        if let Kind::Element(_, attrs) = &mut self.tree.0.borrow_mut()[self.id].kind {
            let name = QualName::new(None, ns!(), name.into());
            if let Some(attr) = attrs.iter_mut().find(|a| a.name == name) {
                attr.value = value.into();
            } else {
                attrs.push(Attribute {
                    name,
                    value: value.into(),
                });
            }
        }
    }
    pub fn remove_attr(&self, name: &str) {
        if let Kind::Element(_, attrs) = &mut self.tree.0.borrow_mut()[self.id].kind {
            attrs.retain(|a| a.name.ns != ns!() || a.name.local.as_ref() != name);
        }
    }
    pub fn text(&self) -> String {
        let nodes = self.tree.0.borrow();
        let mut text = String::new();
        for id in self.tree.descendants(self.id) {
            if let Kind::Text(value) = &nodes[id].kind {
                text.push_str(value);
            }
        }
        text
    }
    pub fn set_text(&self, text: &str) {
        self.tree.set_text(self.id, text);
    }
    pub fn append_child(&self, node: &Self) {
        self.attach(node, false);
    }
    pub fn prepend_child(&self, node: &Self) {
        self.attach(node, true);
    }
    fn attach(&self, node: &Self, first: bool) {
        assert!(
            std::ptr::eq(self.tree, node.tree),
            "cross-document HTML mutation"
        );
        self.tree.attach(self.id, node.id, first);
    }
}

pub struct Selection<'a>(Vec<NodeRef<'a>>);

impl<'a> Selection<'a> {
    pub fn nodes(&self) -> &[NodeRef<'a>] {
        &self.0
    }
    pub fn iter(&self) -> impl Iterator<Item = NodeRef<'a>> + '_ {
        self.0.iter().copied()
    }
}

impl Document {
    fn elements(&self) -> impl Iterator<Item = NodeRef<'_>> {
        self.tree
            .descendants(0)
            .map(|id| NodeRef {
                tree: &self.tree,
                id,
            })
            .filter(|n| self.tree.0.borrow()[n.id].tag().is_some())
    }
    pub fn html_root(&self) -> NodeRef<'_> {
        match self.elements().find(|node| node.tag_is("html")) {
            Some(root) => root,
            None => unreachable!("html5ever always inserts the document element"),
        }
    }
    pub fn head(&self) -> Option<NodeRef<'_>> {
        self.elements().find(|n| n.tag_is("head"))
    }
    pub fn select(&self, selector: &str) -> Selection<'_> {
        let matches: fn(&NodeRef<'_>) -> bool = match selector {
            "script[src^='http']" => {
                |n| n.tag_is("script") && n.attr("src").is_some_and(|src| src.starts_with("http"))
            }
            "script[src]" => |n| n.tag_is("script") && n.attr("src").is_some(),
            "script:not(:empty)" => |n| n.tag_is("script") && !n.text().is_empty(),
            "style" => |n| n.tag_is("style"),
            _ => panic!(
                "unsupported Tauri asset selector {selector:?}, review the locked code generator"
            ),
        };
        Selection(self.elements().filter(matches).collect())
    }
    pub fn html(&self) -> String {
        // Vec writes cannot fail, and html5ever emits UTF-8. Do not let a
        // serializer invariant failure turn an asset into an empty document.
        let mut bytes = Vec::new();
        if let Err(error) = serialize(&mut bytes, &self.tree, Default::default()) {
            panic!("cannot serialize Tauri HTML asset: {error}");
        }
        match String::from_utf8(bytes) {
            Ok(html) => html,
            Err(_) => unreachable!("html5ever emitted non-UTF8 markup"),
        }
    }
}

#[cfg(test)]
mod tests;
