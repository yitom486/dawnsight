//! The substrate for html5ever. Indices are stable for the lifetime of one asset.
//! Detached nodes stay in the arena until the document is dropped.
use html5ever::serialize::{Serialize, Serializer, TraversalScope};
use html5ever::tendril::StrTendril;
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::{Attribute, QualName};
use std::borrow::Cow;
use std::cell::{Ref, RefCell};
use std::io;

type Id = usize;
const ROOT: Id = 0;

pub(crate) enum Kind {
    Document,
    Element(QualName, Vec<Attribute>),
    Text(StrTendril),
    Comment(StrTendril),
    Doctype(StrTendril),
    Instruction(StrTendril, StrTendril),
}

pub(crate) struct Node {
    pub kind: Kind,
    parent: Option<Id>,
    pub children: Vec<Id>,
    template: Option<Id>,
    mathml_point: bool,
}

impl Node {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            parent: None,
            children: Vec::new(),
            template: None,
            mathml_point: false,
        }
    }

    pub fn tag(&self) -> Option<&str> {
        match &self.kind {
            Kind::Element(name, _) => Some(&name.local),
            _ => None,
        }
    }
}

pub struct Tree(pub(crate) RefCell<Vec<Node>>);

impl Tree {
    pub(crate) fn empty() -> Self {
        Self(RefCell::new(vec![Node::new(Kind::Document)]))
    }

    pub(crate) fn allocate(&self, kind: Kind) -> Id {
        let mut nodes = self.0.borrow_mut();
        let id = nodes.len();
        nodes.push(Node::new(kind));
        id
    }

    fn detach(&self, id: Id) {
        let mut nodes = self.0.borrow_mut();
        if let Some(parent) = nodes[id].parent.take() {
            nodes[parent].children.retain(|&child| child != id);
        }
    }

    // A reference sibling is resolved after detaching, including when the
    // parser moves a child within the same parent during foster parenting.
    fn insert(&self, parent: Id, before: Option<Id>, item: NodeOrText<Id>) {
        let child = match item {
            NodeOrText::AppendNode(id) => {
                if Some(id) == before {
                    return;
                }
                self.detach(id);
                id
            }
            NodeOrText::AppendText(text) => {
                let mut nodes = self.0.borrow_mut();
                let siblings = &nodes[parent].children;
                let end = before
                    .and_then(|id| siblings.iter().position(|&i| i == id))
                    .unwrap_or(siblings.len());
                if let Some(&previous) = siblings[..end].last() {
                    if let Kind::Text(value) = &mut nodes[previous].kind {
                        value.push_tendril(&text);
                        return;
                    }
                }
                drop(nodes);
                self.allocate(Kind::Text(text))
            }
        };
        let mut nodes = self.0.borrow_mut();
        let siblings = &mut nodes[parent].children;
        if let Some(index) = before.and_then(|id| siblings.iter().position(|&i| i == id)) {
            siblings.insert(index, child);
        } else {
            siblings.push(child);
        }
        nodes[child].parent = Some(parent);
    }

    pub(crate) fn attach(&self, parent: Id, child: Id, prepend: bool) {
        let before = {
            let nodes = self.0.borrow();
            let mut ancestor = Some(parent);
            while let Some(id) = ancestor {
                assert_ne!(id, child, "cyclic HTML asset mutation");
                ancestor = nodes[id].parent;
            }
            if prepend {
                nodes[parent].children.first().copied()
            } else {
                None
            }
        };
        self.insert(parent, before, NodeOrText::AppendNode(child));
    }

    pub(crate) fn set_text(&self, id: Id, text: &str) {
        let mut nodes = self.0.borrow_mut();
        for child in std::mem::take(&mut nodes[id].children) {
            nodes[child].parent = None;
        }
        drop(nodes);
        if !text.is_empty() {
            self.insert(id, None, NodeOrText::AppendText(text.into()));
        }
    }

    // Skip detached and inert template contents for document queries.
    pub(crate) fn descendants(&self, root: Id) -> impl Iterator<Item = Id> + '_ {
        let mut stack: Vec<_> = self.0.borrow()[root]
            .children
            .iter()
            .rev()
            .copied()
            .collect();
        std::iter::from_fn(move || {
            let id = stack.pop()?;
            stack.extend(self.0.borrow()[id].children.iter().rev().copied());
            Some(id)
        })
    }
}

impl TreeSink for Tree {
    type Handle = Id;
    type Output = Tree;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Tree {
        self
    }
    // html5ever performs HTML5 error recovery. Queries never evaluate CSS or JS.
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn get_document(&self) -> Id {
        ROOT
    }
    fn same_node(&self, a: &Id, b: &Id) -> bool {
        a == b
    }

    fn elem_name(&self, id: &Id) -> Ref<'_, QualName> {
        Ref::map(self.0.borrow(), |nodes| match &nodes[*id].kind {
            Kind::Element(name, _) => name,
            _ => unreachable!("html5ever requested a non-element name"),
        })
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Id {
        let id = self.allocate(Kind::Element(name, attrs));
        let template = flags.template.then(|| self.allocate(Kind::Document));
        let mut nodes = self.0.borrow_mut();
        nodes[id].template = template;
        nodes[id].mathml_point = flags.mathml_annotation_xml_integration_point;
        id
    }
    fn create_comment(&self, value: StrTendril) -> Id {
        self.allocate(Kind::Comment(value))
    }
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Id {
        self.allocate(Kind::Instruction(target, data))
    }
    fn append_doctype_to_document(&self, name: StrTendril, _: StrTendril, _: StrTendril) {
        self.attach(ROOT, self.allocate(Kind::Doctype(name)), false);
    }
    fn append(&self, parent: &Id, child: NodeOrText<Id>) {
        self.insert(*parent, None, child);
    }
    fn append_before_sibling(&self, sibling: &Id, child: NodeOrText<Id>) {
        let parent = self.0.borrow()[*sibling].parent;
        if let Some(parent) = parent {
            self.insert(parent, Some(*sibling), child);
        }
    }
    fn append_based_on_parent_node(&self, element: &Id, previous: &Id, child: NodeOrText<Id>) {
        if self.0.borrow()[*element].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }
    fn remove_from_parent(&self, child: &Id) {
        self.detach(*child);
    }
    fn reparent_children(&self, old: &Id, new: &Id) {
        let mut nodes = self.0.borrow_mut();
        let moved = std::mem::take(&mut nodes[*old].children);
        for &child in &moved {
            nodes[child].parent = Some(*new);
        }
        nodes[*new].children.extend(moved);
    }
    fn add_attrs_if_missing(&self, id: &Id, extra: Vec<Attribute>) {
        if let Kind::Element(_, attrs) = &mut self.0.borrow_mut()[*id].kind {
            for attr in extra {
                if !attrs.iter().any(|a| a.name == attr.name) {
                    attrs.push(attr);
                }
            }
        }
    }
    fn get_template_contents(&self, id: &Id) -> Id {
        match self.0.borrow()[*id].template {
            Some(fragment) => fragment,
            None => unreachable!("html5ever requested a non-template fragment"),
        }
    }
    fn is_mathml_annotation_xml_integration_point(&self, id: &Id) -> bool {
        self.0.borrow()[*id].mathml_point
    }
}

impl Serialize for Tree {
    fn serialize<S: Serializer>(&self, out: &mut S, _: TraversalScope) -> io::Result<()> {
        let nodes = self.0.borrow();
        let mut stack = vec![(ROOT, false)];
        while let Some((id, closing)) = stack.pop() {
            let node = &nodes[id];
            match &node.kind {
                Kind::Document => {}
                Kind::Doctype(name) => out.write_doctype(name)?,
                Kind::Instruction(target, data) => {
                    out.write_processing_instruction(target, data)?
                }
                Kind::Comment(text) => out.write_comment(text)?,
                Kind::Text(text) => out.write_text(text)?,
                Kind::Element(name, attrs) => {
                    if closing {
                        out.end_elem(name.clone())?;
                        continue;
                    }
                    out.start_elem(
                        name.clone(),
                        attrs.iter().map(|a| (&a.name, a.value.as_ref())),
                    )?;
                    stack.push((id, true));
                }
            }
            let content = node.template.unwrap_or(id);
            stack.extend(
                nodes[content]
                    .children
                    .iter()
                    .rev()
                    .map(|&child| (child, false)),
            );
        }
        Ok(())
    }
}
