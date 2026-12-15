//! The elements of an XML file as a tree, which the exports are small enough to hold whole.

use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

/// An element: its name, attributes, text and the elements inside it, in order.
#[derive(Debug, Default)]
pub(super) struct Node {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    /// The first element inside named `name`, in any case.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name.eq_ignore_ascii_case(name))
    }

    /// The text of the element at `path`, `a/b` for `b` inside `a`, unless it is blank.
    pub fn text_at(&self, path: &str) -> Option<&str> {
        let mut node = self;
        for name in path.split('/') {
            node = node.child(name)?;
        }
        Some(node.text.trim()).filter(|text| !text.is_empty())
    }
}

/// The root element of `text`.
pub(super) fn parse(text: &str) -> Result<Node, String> {
    let bad = |err: &dyn std::fmt::Display| format!("It is not XML that can be read: {err}");
    let mut reader = Reader::from_str(text);
    // The open elements, the root first.
    let mut open: Vec<Node> = Vec::new();
    loop {
        let event = reader.read_event().map_err(|err| bad(&err))?;
        match event {
            Event::Start(start) => open.push(element(&start).map_err(|err| bad(&err))?),
            Event::Empty(start) => {
                let node = element(&start).map_err(|err| bad(&err))?;
                match open.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Ok(node),
                }
            },
            Event::End(_) => {
                let node = open.pop().ok_or_else(|| bad(&"an element ends that never began"))?;
                match open.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Ok(node),
                }
            },
            Event::Text(text) => {
                if let Some(node) = open.last_mut() {
                    node.text.push_str(&text.xml10_content().map_err(|err| bad(&err))?);
                }
            },
            Event::CData(data) => {
                if let Some(node) = open.last_mut() {
                    node.text.push_str(&data.decode().map_err(|err| bad(&err))?);
                }
            },
            Event::GeneralRef(reference) => {
                let Some(node) = open.last_mut() else { continue };
                if let Some(c) = reference.resolve_char_ref().map_err(|err| bad(&err))? {
                    node.text.push(c);
                } else {
                    let name = reference.decode().map_err(|err| bad(&err))?;
                    match resolve_predefined_entity(&name) {
                        Some(plain) => node.text.push_str(plain),
                        None => return Err(bad(&format!("&{name}; is not an entity XML knows"))),
                    }
                }
            },
            Event::Eof => return Err(bad(&"it ends before its last element does")),
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => (),
        }
    }
}

fn element(start: &BytesStart<'_>) -> Result<Node, quick_xml::Error> {
    let name = String::from_utf8_lossy(start.local_name().as_ref()).into_owned();
    let mut attributes = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute?;
        let key = String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned();
        let value = attribute.normalized_value(XmlVersion::Implicit1_0)?.into_owned();
        attributes.push((key, value));
    }
    Ok(Node { name, attributes, ..Node::default() })
}
