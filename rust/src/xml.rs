//! A small element tree over quick-xml: Magento's layout, UI component, DI and Page Builder files
//! are small, so reading them whole keeps every reader simple.

use quick_xml::XmlVersion;
use quick_xml::events::Event;

/// One XML element with its attributes, children and direct text.
#[derive(Debug, Default, Clone)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    /// The value of attribute `key`, if present.
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// The trimmed direct text.
    pub fn text(&self) -> &str {
        self.text.trim()
    }

    /// Direct children named `name`.
    pub fn children_named<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s Element> + 's {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Calls `f` on this element and every descendant, depth first.
    pub fn walk<'s>(&'s self, f: &mut impl FnMut(&'s Element)) {
        f(self);
        for c in &self.children {
            c.walk(f);
        }
    }
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

/// Parses a whole document and returns its root element.
pub fn parse(src: &str) -> Result<Element, String> {
    let mut reader = quick_xml::Reader::from_str(src);
    let mut stack: Vec<Element> = vec![Element::default()];
    loop {
        let ev = reader.read_event().map_err(|e| format!("at {}: {e}", reader.buffer_position()))?;
        let is_empty = matches!(ev, Event::Empty(_));
        match ev {
            Event::Start(s) | Event::Empty(s) => {
                let mut el = Element { name: s.name().as_ref().to_string(), ..Element::default() };
                for a in s.attributes() {
                    let a = a.map_err(|e| e.to_string())?;
                    let k = a.key.as_ref().to_string();
                    let v = a.normalized_value(XmlVersion::Implicit1_0).map_err(|e| e.to_string())?.into_owned();
                    el.attrs.push((k, v));
                }
                if is_empty {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(el);
                    }
                } else {
                    stack.push(el);
                }
            }
            Event::End(_) => {
                if stack.len() < 2 {
                    return Err("unbalanced end tag".into());
                }
                if let Some(el) = stack.pop()
                    && let Some(parent) = stack.last_mut()
                {
                    parent.children.push(el);
                }
            }
            Event::Text(t) => {
                if let Some(cur) = stack.last_mut() {
                    cur.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(cur) = stack.last_mut() {
                    cur.text.push_str(&t);
                }
            }
            Event::GeneralRef(r) => {
                if let Some(cur) = stack.last_mut() {
                    let c = if r.is_char_ref() { r.resolve_char_ref().ok().flatten() } else { entity(&r) };
                    if let Some(c) = c {
                        cur.text.push(c);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut doc = stack.pop().ok_or("empty document")?;
    if !stack.is_empty() {
        return Err("unclosed element".into());
    }
    doc.children.pop().ok_or_else(|| "no root element".into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
